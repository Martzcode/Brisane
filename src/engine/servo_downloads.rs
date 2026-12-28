//! Files sent by the pages. Most come from the network: Servo hands them over instead of trying to
//! display them. The others are made by the pages themselves.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::{self, Read};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use net::downloads::{Download, DownloadHandler, set_download_handler};
use servo::{
    JSValue, LoadStatus, RenderingContext, Servo, WebView, WebViewBuilder, WebViewDelegate,
    WebViewId,
};
use url::Url;

use super::servo_fetch::ENCODE;
use super::{Content, EngineRequest};
use crate::downloads;

const TIMEOUT: Duration = Duration::from_secs(60);
/// Size of the pieces read from a page.
const CHUNK_SIZE: u64 = 4 * 1024 * 1024;
/// Not a real scheme: the address a page goes to when it has a file to save.
const PAGE_SCHEME: &str = "brisane-download";

/// Runs first in every page. Servo ignores the `download` attribute of the links, and the program
/// has no access to the files a page makes. The page can break this, but not gain anything: at
/// worst, its own files are not saved.
const PAGE_SCRIPT: &str = r#"(() => {
    const { createObjectURL, revokeObjectURL } = URL;
    const blobs = new Map();
    URL.createObjectURL = object => {
        const url = createObjectURL.call(URL, object);
        if (object instanceof Blob) blobs.set(url, object);
        return url;
    };
    // Pages often do this right after opening the link.
    URL.revokeObjectURL = url => {
        revokeObjectURL.call(URL, url);
        setTimeout(() => blobs.delete(url), 10000);
    };
    // Missing from Servo as well.
    if (!("download" in HTMLAnchorElement.prototype)) {
        Object.defineProperty(HTMLAnchorElement.prototype, "download", {
            get() { return this.getAttribute("download") || ""; },
            set(name) { this.setAttribute("download", name); },
            enumerable: true,
            configurable: true,
        });
    }
    // A new address replaces one that was not handled yet: files saved together share the same.
    let waiting = new URLSearchParams();
    let isSending = false;
    const send = () => {
        const details = waiting.toString();
        isSending = details !== "";
        if (!isSending) return;
        waiting = new URLSearchParams();
        setTimeout(send, 200);
        location.href = "brisane-download:?" + details;
    };
    const save = anchor => {
        if (!anchor.hasAttribute("download") || !anchor.href) return false;
        const { protocol, origin } = new URL(anchor.href);
        const isKnown = protocol === "data:" || blobs.has(anchor.href)
            || (origin === location.origin && protocol.startsWith("http"));
        if (!isKnown) return false;
        waiting.append("name", anchor.download);
        waiting.append("url", anchor.href);
        if (!isSending) send();
        return true;
    };
    addEventListener("click", event => {
        if (event.defaultPrevented) return;
        const anchor = event.composedPath().find(node => node instanceof HTMLAnchorElement);
        if (anchor && save(anchor)) event.preventDefault();
    });
    // The clicks on a link outside of the page do not get to the function above.
    for (const method of ["click", "dispatchEvent"]) {
        const original = HTMLAnchorElement.prototype[method];
        const value = function (event) {
            const isClick = method === "click" || (event && event.type === "click");
            if (isClick && !this.isConnected && save(this)) return true;
            return original.apply(this, arguments);
        };
        const attributes = { value, writable: true, configurable: true };
        Object.defineProperty(HTMLAnchorElement.prototype, method, attributes);
    }
    // Servo keeps displaying the previous files until an attribute changes.
    addEventListener("input", event => {
        const field = event.composedPath()[0];
        if (field instanceof HTMLInputElement && field.type === "file") {
            field.toggleAttribute("data-refresh");
            field.toggleAttribute("data-refresh");
        }
    }, true);
    const files = {
        reply: null,
        read(url, start, end) {
            files.reply = null;
            const blob = blobs.get(url);
            if (!blob) throw "unknown";
            blob.slice(start, end).arrayBuffer().then(
                buffer => files.reply = blob.size + "\n" + encode(new Uint8Array(buffer)),
                () => files.reply = "failed");
        },
        take() {
            const reply = files.reply;
            files.reply = null;
            return reply;
        },
    };
    Object.defineProperty(window, "__brisaneFiles", { value: files });
    ENCODE
})();"#;

pub(super) fn page_script() -> String {
    PAGE_SCRIPT.replace("ENCODE", ENCODE)
}

/// Files received from the network, shared with its threads.
#[derive(Default)]
pub(super) struct Incoming {
    /// Everything sent to these webviews is a file.
    hidden: Mutex<HashSet<WebViewId>>,
    received: Mutex<Vec<Download>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Incoming {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let incoming = Arc::new(Self::default());
        set_download_handler(Box::new(Handler {
            incoming: incoming.clone(),
            wake,
        }));
        incoming
    }

    pub fn take(&self) -> Vec<Download> {
        std::mem::take(&mut lock(&self.received))
    }
}

struct Handler<W> {
    incoming: Arc<Incoming>,
    wake: W,
}

impl<W: Fn() + Send + Sync> DownloadHandler for Handler<W> {
    fn takes(&self, webview: Option<WebViewId>, is_file: bool) -> bool {
        webview.is_some_and(|id| is_file || lock(&self.incoming.hidden).contains(&id))
    }

    fn start(&self, download: Download) {
        lock(&self.incoming.received).push(download);
        (self.wake)();
    }
}

/// Never displays anything: whatever the server sends is saved.
struct HiddenDelegate;

impl WebViewDelegate for HiddenDelegate {}

/// A file asked for by the user or by a page, until the server answers.
pub(super) struct Asked {
    url: Url,
    /// Given by the page, rather than by the server.
    name: Option<String>,
    /// Title of the page, when this is what is being saved.
    title: Option<String>,
    webview: WebView,
    is_loading: bool,
    incoming: Arc<Incoming>,
    started: Instant,
}

impl Asked {
    pub fn new(
        servo: &Servo,
        rendering_context: Rc<dyn RenderingContext>,
        incoming: &Arc<Incoming>,
        url: Url,
        name: Option<String>,
        title: Option<String>,
    ) -> Self {
        let webview = WebViewBuilder::new(servo, rendering_context)
            .delegate(Rc::new(HiddenDelegate))
            .build();
        lock(&incoming.hidden).insert(webview.id());
        webview.hide();
        webview.set_focused(false);
        Self {
            url,
            name,
            title,
            webview,
            is_loading: false,
            incoming: incoming.clone(),
            started: Instant::now(),
        }
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    /// To be called regularly. Returns whether there is still something to wait for.
    pub fn poll(&mut self) -> bool {
        let is_complete = self.webview.load_status() == LoadStatus::Complete;
        // Servo loses a load requested before the initial blank page is ready.
        if !self.is_loading && is_complete {
            self.webview.load(self.url.clone());
            self.is_loading = true;
        }
        let url = self.webview.url();
        // Only an error message gets displayed.
        let has_failed = is_complete && url.is_some_and(|url| url.scheme() != "about");
        !has_failed && self.started.elapsed() < TIMEOUT
    }

    pub fn is_for(&self, download: &Download) -> bool {
        download.webview == Some(self.webview.id())
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        lock(&self.incoming.hidden).remove(&self.webview.id());
    }
}

pub(super) fn could_not_save(url: &Url, reason: &str) -> EngineRequest {
    // Addresses can hold a whole file.
    let address: String = url.as_str().chars().take(200).collect();
    EngineRequest::Report(format!("Could not save {address}: {reason}"))
}

/// What to do with a file that started to arrive.
pub(super) fn to_request(download: Download, asked: Option<&Asked>) -> EngineRequest {
    if !(200..=299).contains(&download.status) {
        let reason = format!("the server answered with error {}", download.status);
        return could_not_save(&download.url, &reason);
    }
    let is_page = download.content_type.starts_with("text/html");
    let title = asked
        .and_then(|asked| asked.title.as_ref())
        .filter(|title| is_page && !title.trim().is_empty())
        .map(|title| format!("{title}.html"));
    let name = title
        .or_else(|| downloads::name_from_disposition(&download.disposition))
        .or_else(|| asked.and_then(|asked| asked.name.clone()))
        .unwrap_or_else(|| downloads::name_from_url(&download.url, &download.content_type));
    EngineRequest::Save {
        name,
        size: download.length,
        content: Content(Box::new(download.body)),
    }
}

/// What a page asks to save.
pub(super) struct PageFile {
    pub name: Option<String>,
    pub url: Url,
}

impl PageFile {
    /// Files listed by the script of the page, or `None` if this is a normal address.
    pub fn from_address(address: &Url) -> Option<Vec<Self>> {
        if address.scheme() != PAGE_SCHEME {
            return None;
        }
        let mut files = Vec::new();
        let mut name = None;
        for (key, value) in address.query_pairs() {
            if key == "name" {
                name = Some(value.into_owned()).filter(|name| !name.trim().is_empty());
            } else if key == "url"
                && let Ok(url) = Url::parse(&value)
            {
                let name = name.take();
                files.push(Self { name, url });
            }
        }
        Some(files)
    }
}

/// Content sent piece by piece by the thread of the engine.
struct Pieces {
    receiver: Receiver<io::Result<Vec<u8>>>,
    piece: io::Cursor<Vec<u8>>,
}

impl Read for Pieces {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = self.piece.read(buffer)?;
            if read > 0 {
                return Ok(read);
            }
            match self.receiver.recv_timeout(Duration::from_millis(200)) {
                // An empty piece marks the end.
                Ok(Ok(piece)) if piece.is_empty() => return Ok(0),
                Ok(piece) => self.piece = io::Cursor::new(piece?),
                Err(RecvTimeoutError::Timeout) => return Err(io::ErrorKind::WouldBlock.into()),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
        }
    }
}

/// Reads a file made by a page, from this page.
pub(super) struct PageRead {
    webview: WebView,
    file: PageFile,
    offset: u64,
    /// Missing until the first piece is there.
    sender: Option<Sender<io::Result<Vec<u8>>>>,
    /// Whether the page is preparing a piece.
    is_reading: bool,
    last_piece: Instant,
    reply: Rc<RefCell<Option<Result<String, ()>>>>,
}

pub(super) enum Progress {
    Waiting,
    /// The file can be saved. Set if there is nothing left to read already.
    Started(EngineRequest, bool),
    Over,
    Failed,
}

impl PageRead {
    pub fn new(webview: WebView, file: PageFile) -> Self {
        Self {
            webview,
            file,
            offset: 0,
            sender: None,
            is_reading: false,
            last_piece: Instant::now(),
            reply: Rc::default(),
        }
    }

    pub fn url(&self) -> &Url {
        &self.file.url
    }

    fn evaluate(&mut self, script: String) {
        let slot = self.reply.clone();
        self.webview.evaluate_javascript(script, move |result| {
            let reply = match result {
                Ok(JSValue::String(text)) => Ok(text),
                Ok(_) => Ok(String::new()),
                Err(_) => Err(()),
            };
            slot.replace(Some(reply));
        });
    }

    /// To be called regularly until it is over.
    pub fn poll(&mut self) -> Progress {
        if self.last_piece.elapsed() > TIMEOUT {
            return self.fail();
        }
        if !self.is_reading {
            self.is_reading = true;
            let (start, end) = (self.offset, self.offset + CHUNK_SIZE);
            // The address was parsed: it has no quote left to get out of the string.
            let url = self.file.url.as_str().replace(['"', '\\'], "");
            self.evaluate(format!(
                "__brisaneFiles.read(\"{url}\", {start}, {end}); null"
            ));
            return Progress::Waiting;
        }
        let Some(reply) = self.reply.take() else {
            return Progress::Waiting;
        };
        match reply.map(|text| (text.is_empty(), parse_piece(&text))) {
            Ok((true, _)) => {
                // The first answer only tells that the page started to read.
                self.evaluate("__brisaneFiles.take()".to_owned());
                Progress::Waiting
            }
            Ok((false, Some((size, piece)))) => self.add(size, piece),
            _ => self.fail(),
        }
    }

    fn add(&mut self, size: u64, piece: Vec<u8>) -> Progress {
        self.is_reading = false;
        self.last_piece = Instant::now();
        self.offset += piece.len() as u64;
        let is_over = self.offset >= size;
        if piece.is_empty() && !is_over {
            return self.fail();
        }
        let mut started = None;
        let sender = self.sender.get_or_insert_with(|| {
            let (sender, receiver) = channel();
            started = Some(receiver);
            sender
        });
        let mut sent = piece.is_empty() || sender.send(Ok(piece)).is_ok();
        if is_over {
            sent &= sender.send(Ok(Vec::new())).is_ok();
        }
        if let Some(receiver) = started {
            let name = self.file.name.take();
            let request = EngineRequest::Save {
                name: name.unwrap_or_else(|| "download".to_owned()),
                size: Some(size),
                content: Content(Box::new(Pieces {
                    receiver,
                    piece: io::Cursor::default(),
                })),
            };
            return Progress::Started(request, is_over);
        }
        // Nobody reads it anymore once cancelled.
        if is_over || !sent {
            Progress::Over
        } else {
            Progress::Waiting
        }
    }

    fn fail(&self) -> Progress {
        // The one saving it reports the failure if it already has a part of it.
        match &self.sender {
            Some(sender) => {
                let _ = sender.send(Err(io::ErrorKind::UnexpectedEof.into()));
                Progress::Over
            }
            None => Progress::Failed,
        }
    }
}

fn parse_piece(reply: &str) -> Option<(u64, Vec<u8>)> {
    let (size, content) = reply.split_once('\n')?;
    Some((size.parse().ok()?, downloads::decode_base64(content)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_listed_in_an_address() {
        let files = |address| PageFile::from_address(&Url::parse(address).expect("address"));
        let address = "brisane-download:?name=a%26b&url=data%3A%2Cx&name=&url=blob%3Ay&url=bad";
        let listed: Vec<_> = files(address)
            .expect("files")
            .into_iter()
            .map(|file| (file.name, file.url.to_string()))
            .collect();
        let expected = [(Some("a&b".to_owned()), "data:,x"), (None, "blob:y")];
        assert_eq!(listed, expected.map(|(name, url)| (name, url.to_owned())));
        assert!(files("https://example.com/?name=a&url=data:,x").is_none());
    }

    #[test]
    fn pieces_come_with_the_size_of_the_file() {
        assert_eq!(parse_piece("5\nYWI="), Some((5, b"ab".to_vec())));
        for reply in ["failed", "x\nYWI=", "5\n$$"] {
            assert_eq!(parse_piece(reply), None);
        }
    }
}
