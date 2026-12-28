/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Not part of the original crate: hands files over to the program instead of the page.
//!
//! The page gets an empty `204 No Content` response, which leaves it as it is.

use std::io::{self, Read};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::{Stream, TryStreamExt};
use http::header::{self, HeaderValue};
use http::{HeaderMap, StatusCode};
use hyper::body::Bytes;
use net_traits::http_status::HttpStatus;
use net_traits::mime_classifier::{MediaType, MimeClassifier};
use net_traits::request::{Destination, Request};
use net_traits::response::{Response, ResponseBody};
use net_traits::ResourceFetchTiming;
use servo_base::id::WebViewId;
use servo_url::ServoUrl;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::mpsc::{Receiver, channel};
use url::Url;

use crate::async_runtime::spawn_task;

/// Pieces waiting to be read. The server has to wait for the reader when there are more.
const PENDING_CHUNKS: usize = 256;
const READ_TIMEOUT: Duration = Duration::from_millis(200);
const READ_INTERVAL: Duration = Duration::from_millis(5);

pub struct Download {
    pub webview: Option<WebViewId>,
    /// After redirections.
    pub url: Url,
    pub status: u16,
    pub content_type: String,
    pub disposition: Vec<u8>,
    /// Unknown when the server does not tell, or compresses the content.
    pub length: Option<u64>,
    pub body: Body,
}

/// Called from the threads of the network.
pub trait DownloadHandler: Send + Sync {
    /// Whether a page meant for this webview goes to the program. `is_file` is set when it cannot
    /// be displayed, or when the server asked not to. Has no effect: may be called several times.
    fn takes(&self, webview: Option<WebViewId>, is_file: bool) -> bool;
    fn start(&self, download: Download);
}

static HANDLER: OnceLock<Box<dyn DownloadHandler>> = OnceLock::new();

/// Only the first handler is kept.
pub fn set_download_handler(handler: Box<dyn DownloadHandler>) {
    let _ = HANDLER.set(handler);
}

/// Content of the file. Fails with [`io::ErrorKind::WouldBlock`] when nothing arrives for a while:
/// reading can then go on. Dropping it interrupts the download.
pub struct Body {
    receiver: Receiver<io::Result<Bytes>>,
    chunk: Bytes,
    done: bool,
}

impl Read for Body {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let start = Instant::now();
        while self.chunk.is_empty() && !self.done {
            match self.receiver.try_recv() {
                // An empty piece marks the end.
                Ok(Ok(chunk)) => {
                    self.done = chunk.is_empty();
                    self.chunk = chunk;
                },
                Ok(Err(error)) => return Err(io::Error::other(error)),
                Err(TryRecvError::Empty) if start.elapsed() < READ_TIMEOUT => {
                    std::thread::sleep(READ_INTERVAL);
                },
                Err(TryRecvError::Empty) => return Err(io::ErrorKind::WouldBlock.into()),
                Err(TryRecvError::Disconnected) => {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                },
            }
        }
        let size = buffer.len().min(self.chunk.len());
        buffer[..size].copy_from_slice(&self.chunk.split_to(size));
        Ok(size)
    }
}

/// Whether this response goes to the program instead of the page.
pub(crate) fn is_diverted(request: &Request, status: &HttpStatus, headers: &HeaderMap) -> bool {
    let Some(handler) = HANDLER.get() else {
        return false;
    };
    let is_page = matches!(
        request.destination,
        Destination::Document | Destination::IFrame | Destination::Frame
    );
    let has_content = !matches!(status.raw_code(), 100..=199 | 204 | 205 | 300..=399);
    let is_file = status.raw_code() == 200 && is_file(headers);
    is_page && has_content && handler.takes(request.target_webview_id, is_file)
}

fn is_file(headers: &HeaderMap) -> bool {
    let disposition = headers
        .get(header::CONTENT_DISPOSITION)
        .map(HeaderValue::as_bytes)
        .unwrap_or_default();
    let kind = disposition.split(|byte| *byte == b';').next();
    if kind.is_some_and(|kind| kind.trim_ascii().eq_ignore_ascii_case(b"attachment")) {
        return true;
    }
    // The type is guessed later from the content when the server does not give any.
    let Some(content_type) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<mime::Mime>().ok())
    else {
        return false;
    };
    if content_type.type_() == mime::STAR ||
        content_type.type_() == "unknown" ||
        content_type.type_() == "multipart" ||
        content_type.essence_str() == "application/unknown"
    {
        return false;
    }
    matches!(
        MimeClassifier::get_media_type(&content_type),
        None | Some(MediaType::Font)
    )
}

pub(crate) fn start(
    request: &Request,
    url: &ServoUrl,
    response: &Response,
    length: Option<u64>,
    mut content: impl Stream<Item = io::Result<Bytes>> + Send + Unpin + 'static,
) {
    let Some(handler) = HANDLER.get() else {
        return;
    };
    let (sender, receiver) = channel(PENDING_CHUNKS);
    let header = |name| {
        let value: Option<&HeaderValue> = response.headers.get(name);
        value.map(HeaderValue::as_bytes).unwrap_or_default()
    };
    handler.start(Download {
        webview: request.target_webview_id,
        url: url.clone().into_url(),
        status: response.status.raw_code(),
        content_type: String::from_utf8_lossy(header(header::CONTENT_TYPE)).into_owned(),
        disposition: header(header::CONTENT_DISPOSITION).to_owned(),
        length,
        body: Body {
            receiver,
            chunk: Bytes::new(),
            done: false,
        },
    });
    spawn_task(async move {
        loop {
            let item = match content.try_next().await {
                Ok(Some(chunk)) if chunk.is_empty() => continue,
                Ok(chunk) => Ok(chunk.unwrap_or_default()),
                Err(error) => Err(error),
            };
            let is_last = item.as_ref().map_or(true, Bytes::is_empty);
            // Fails when the program is not interested anymore.
            if sender.send(item).await.is_err() || is_last {
                return;
            }
        }
    });
}

/// What the page gets.
pub(crate) fn empty_response(url: ServoUrl, timing: ResourceFetchTiming) -> Response {
    let mut response = Response::new(url, timing);
    response.status = HttpStatus::new(StatusCode::NO_CONTENT, Vec::new());
    response
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    *response.body.lock() = ResponseBody::Done(Vec::new());
    response
}
