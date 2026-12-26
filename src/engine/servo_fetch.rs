//! Downloads through Servo, so that they use its cookies, its cache and its security checks.
//!
//! A hidden page is opened at the address of the file, but gets an empty document instead of the
//! actual content: nothing from the site runs. Being on the same site, this document is allowed to
//! read the file.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use servo::{
    JSValue, LoadStatus, RenderingContext, Servo, WebResourceLoad, WebResourceResponse, WebView,
    WebViewBuilder, WebViewDelegate,
};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Replies with the type of the file, then its content in base 64.
const READ_FILE: &str = r#"
window.reply = null;
(async () => {
    const response = await fetch(location.href);
    if (!response.ok) throw response.status;
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (bytes.length > 64 * 1024 * 1024) throw "too large";
    window.reply = [response.headers.get("content-type") || "", 0, 0, encode(bytes)].join("\n");
})().catch(() => window.reply = "failed");
"#;
/// Replies with the size of the picture, then its pixels in base 64.
const READ_PIXELS: &str = r#"
window.reply = null;
const image = new Image();
image.onerror = () => window.reply = "failed";
image.onload = () => {
    try {
        const canvas = document.createElement("canvas");
        const [width, height] = [image.naturalWidth, image.naturalHeight];
        if (!width || !height || width * height > 16e6) throw "size";
        canvas.width = width;
        canvas.height = height;
        const context = canvas.getContext("2d");
        context.drawImage(image, 0, 0);
        const pixels = context.getImageData(0, 0, width, height).data;
        if (!pixels.some(value => value)) throw "empty";
        window.reply = ["", width, height, encode(pixels)].join("\n");
    } catch {
        window.reply = "failed";
    }
};
image.src = location.href;
"#;
const ENCODE: &str = r#"
function encode(bytes) {
    let text = "";
    for (let i = 0; i < bytes.length; i += 32768)
        text += String.fromCharCode.apply(null, bytes.subarray(i, i + 32768));
    return btoa(text);
}
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FetchKind {
    File,
    Pixels,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Fetched {
    pub content_type: String,
    pub width: u32,
    pub height: u32,
    pub content: Vec<u8>,
}

/// Serves the empty document. Everything else a page can ask for is refused by default.
struct FetchDelegate;

impl WebViewDelegate for FetchDelegate {
    fn load_web_resource(&self, _webview: WebView, load: WebResourceLoad) {
        if load.request().is_for_main_frame {
            respond(load, "text/html", b"<!DOCTYPE html>".to_vec());
        }
    }
}

/// Answers a request in place of the network.
pub(super) fn respond(load: WebResourceLoad, content_type: &str, body: Vec<u8>) {
    let mut response = WebResourceResponse::new(load.request().url.clone().into_url());
    if let Ok(content_type) = content_type.parse() {
        response.headers.insert("content-type", content_type);
    }
    let mut load = load.intercept(response);
    load.send_body_data(body);
    load.finish();
}

pub(super) struct Fetch {
    url: Url,
    kind: FetchKind,
    webview: WebView,
    started: Instant,
    /// When the reply was last asked for, once the script is running.
    asked: Option<Instant>,
    reply: Rc<RefCell<Option<String>>>,
}

impl Fetch {
    pub fn new(
        servo: &Servo,
        rendering_context: Rc<dyn RenderingContext>,
        url: Url,
        kind: FetchKind,
    ) -> Self {
        let webview = WebViewBuilder::new(servo, rendering_context)
            .delegate(Rc::new(FetchDelegate))
            .url(url.clone())
            .build();
        webview.hide();
        webview.set_focused(false);
        Self {
            url,
            kind,
            webview,
            started: Instant::now(),
            asked: None,
            reply: Rc::default(),
        }
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    /// To be called regularly, until it returns the file or `None` if it could not be read.
    pub fn poll(&mut self) -> Option<Option<Fetched>> {
        if self.started.elapsed() > TIMEOUT {
            return Some(None);
        }
        let Some(asked) = self.asked else {
            let is_ready = self.webview.load_status() == LoadStatus::Complete
                && self.webview.url().as_ref() == Some(&self.url);
            if is_ready {
                let script = match self.kind {
                    FetchKind::File => READ_FILE,
                    FetchKind::Pixels => READ_PIXELS,
                };
                self.webview
                    .evaluate_javascript(format!("{ENCODE}{script}0"), |_| {});
                self.asked = Some(Instant::now());
            }
            return None;
        };
        if let Some(reply) = self.reply.take() {
            return Some(parse_reply(&reply));
        }
        if asked.elapsed() > POLL_INTERVAL {
            self.asked = Some(Instant::now());
            let slot = self.reply.clone();
            self.webview
                .evaluate_javascript("window.reply", move |result| {
                    if let Ok(JSValue::String(reply)) = result {
                        slot.replace(Some(reply));
                    }
                });
        }
        None
    }
}

fn parse_reply(reply: &str) -> Option<Fetched> {
    let mut lines = reply.splitn(4, '\n');
    let content_type = lines.next()?.to_owned();
    let width = lines.next()?.parse().ok()?;
    let height = lines.next()?.parse().ok()?;
    let content = decode_base64(lines.next()?)?;
    Some(Fetched {
        content_type,
        width,
        height,
        content,
    })
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=').as_bytes();
    let mut decoded = Vec::with_capacity(text.len() / 4 * 3 + 2);
    let (mut buffer, mut bits) = (0u32, 0);
    for &c in text {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            decoded.push((buffer >> bits) as u8);
        }
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_decoded() {
        let fetched = parse_reply("image/png\n2\n3\nAP8QYQ==").expect("reply");
        assert_eq!(fetched.content_type, "image/png");
        assert_eq!((fetched.width, fetched.height), (2, 3));
        assert_eq!(fetched.content, [0, 255, 16, 97]);
        assert_eq!(parse_reply("failed"), None);
        assert_eq!(parse_reply("\n0\n0\n$$"), None);
        assert_eq!(decode_base64(""), Some(vec![]));
    }
}
