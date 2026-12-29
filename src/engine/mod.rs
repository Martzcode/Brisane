//! Web engine abstraction.
//!
//! The application core only depends on the [`WebEngine`] trait defined here. No type from
//! a concrete engine (Servo or any other) may appear in this module, so that the engine can
//! be replaced by writing a new adapter.

mod context_menu;
mod cookies;
mod cursor;
mod dialog;
mod files;
mod find;
mod http_cache;
mod input;
mod select;
mod servo_adapter;
mod servo_downloads;
mod servo_fetch;
mod servo_find;

pub use context_menu::{ContextAction, ContextMenu, ContextMenuItem, ContextTarget};
pub use cursor::Cursor;
pub use dialog::{Dialog, DialogAnswer, DialogKind};
pub use files::{Content, FileRequest};
pub use find::{FindResult, FindStep};
pub use input::{InputEvent, Key, Modifiers, MouseButton, Point};
pub use select::{SelectItem, SelectMenu, SelectOption};
pub use servo_adapter::{ServoEngine, ServoOptions, run_content_process_if_asked};

use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

/// How far the connection to the current page can be trusted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Security {
    /// Nothing went through the network: blank page, or server on this machine.
    #[default]
    Local,
    Encrypted,
    /// Anyone on the network can read or change the page.
    NotEncrypted,
    /// The identity of the site could not be verified, even if the user chose to continue.
    InvalidCertificate,
}

/// Navigation state of the current page, as reported by the engine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageState {
    pub url: Option<String>,
    pub title: Option<String>,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub security: Security,
    /// The page is gone because of an error. Reloading starts it again.
    pub crashed: bool,
}

/// Identifies a tab for as long as the engine runs. Ids are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    pub url: Option<String>,
    pub title: Option<String>,
    pub loading: bool,
}

/// Something the engine cannot do by itself.
#[derive(Debug)]
pub enum EngineRequest {
    OpenWindow {
        url: String,
        private: bool,
    },
    /// Save a file. The name is only a suggestion, and comes from the web.
    Save {
        name: String,
        /// When it is known in advance.
        size: Option<u64>,
        content: Content,
    },
    CopyImage(Frame),
    /// Open a tab with the results of a search.
    Search(String),
    /// Tell the user that something they asked for failed.
    Report(String),
}

/// Called by the engine, from any thread, when it has something to process.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// A rendered image of the page, in RGBA8 format (4 bytes per pixel, row-major).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EngineError {
    /// The URL is malformed or uses a scheme that is not allowed.
    InvalidUrl(String),
    /// The underlying engine failed.
    Backend(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(reason) => write!(f, "invalid URL: {reason}"),
            Self::Backend(reason) => write!(f, "engine error: {reason}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// A web engine able to load pages and render them to images.
///
/// Pages live in tabs. There is always at least one, and every method that does not take a
/// [`TabId`] applies to the active tab. The engine may add, remove or switch tabs by itself during
/// [`WebEngine::poll`], for example when the user clicks a link that opens a new tab.
///
/// All methods must be called from the thread that created the engine.
pub trait WebEngine {
    /// Tabs in display order.
    fn tabs(&self) -> Vec<Tab>;
    fn active_tab(&self) -> TabId;
    /// Opens a blank tab and makes it active.
    fn open_tab(&mut self);
    /// Does nothing if the tab does not exist anymore.
    fn select_tab(&mut self, id: TabId);
    /// Closes a tab. Closing the last one replaces it with a blank tab.
    fn close_tab(&mut self, id: TabId);
    /// Starts loading `url`. Only `http` and `https` URLs are accepted.
    fn load_url(&mut self, url: &str) -> Result<(), EngineError>;
    fn reload(&mut self);
    fn go_back(&mut self);
    fn go_forward(&mut self);
    /// Resizes the page viewport, in physical pixels.
    fn resize(&mut self, width: u32, height: u32);
    /// Sets how many physical pixels make up one logical pixel (2.0 on most HiDPI screens).
    /// Values that are not finite and positive are ignored.
    fn set_scale_factor(&mut self, scale: f32);
    /// Zoom of the active tab: 1.0 is the normal size.
    fn zoom(&self) -> f32;
    fn set_zoom(&mut self, zoom: f32);
    /// Zoom of every tab, including the ones to come.
    fn set_default_zoom(&mut self, zoom: f32);
    /// Tells pages whether the user prefers dark colors. Not all of them have some.
    fn set_dark(&mut self, dark: bool);
    /// Forgets every downloaded file, in memory and on disk.
    fn clear_cache(&mut self);
    /// Whether cookies can be kept after closing the window.
    fn can_keep_cookies(&self) -> bool;
    /// Saves the cookies for the next start, or removes the saved ones. The current ones stay in
    /// both cases. To be called regularly, and before the end.
    fn keep_cookies(&mut self, keep: bool) -> Result<(), EngineError>;
    /// Forgets the cookies of every site, including the saved ones.
    fn clear_cookies(&mut self) -> Result<(), EngineError>;
    /// Tells the page whether it receives keyboard input.
    fn set_focused(&mut self, focused: bool);
    /// Forwards a user input to the page.
    fn send_input(&mut self, event: InputEvent);
    /// Lets the engine process pending events. Must be called whenever the waker is.
    fn poll(&mut self);
    /// Same as [`WebEngine::poll`], but keeps processing events as they arrive until `deadline` or
    /// until there is something new to display. Loading a page takes many round trips with the
    /// engine: answering right away rather than once per frame makes it noticeably faster.
    fn poll_until(&mut self, deadline: Instant);
    fn set_waker(&mut self, waker: Waker);
    fn state(&self) -> PageState;
    /// The cursor the page wants while the pointer is over it.
    fn cursor(&self) -> Cursor;
    /// The drop-down list the page wants displayed, if any. The same `Rc` is returned for as
    /// long as the list stays open.
    fn select_menu(&self) -> Option<Rc<SelectMenu>>;
    /// Closes the drop-down list with the ids of the chosen options, or `None` to leave the
    /// selection as it was.
    fn close_select_menu(&mut self, chosen: Option<Vec<usize>>);
    /// The menu opened by a right click on the page, if any. The same `Rc` is returned for as long
    /// as it stays open.
    fn context_menu(&self) -> Option<Rc<ContextMenu>>;
    /// Closes the menu and runs the chosen action, if any.
    fn close_context_menu(&mut self, chosen: Option<ContextAction>);
    /// Runs an action about the whole page, as if chosen in the menu. The others are ignored.
    fn run_page_action(&mut self, action: ContextAction);
    /// Oldest request that was not handled yet. To be called after polling, until there is none.
    fn take_request(&mut self) -> Option<EngineRequest>;
    /// The message box opened by the page, if any. The same `Rc` is returned for as long as it
    /// stays open. The page is suspended until [`WebEngine::answer_dialog`] is called.
    fn dialog(&self) -> Option<Rc<Dialog>>;
    /// Closes the message box. With `block_next`, the page cannot open any other until the next
    /// one is loaded.
    fn answer_dialog(&mut self, answer: DialogAnswer, block_next: bool);
    /// Files the page asks for, if any. The same `Rc` is returned for as long as it waits for them.
    fn file_request(&self) -> Option<Rc<FileRequest>>;
    /// Gives these files to the page, or none if the user changed their mind. The page can only
    /// read the files it is given.
    fn answer_file_request(&mut self, files: Option<Vec<PathBuf>>);
    /// Whether the page wants the whole screen, for a video for example. Only granted right after
    /// an action of the user, and to the active tab.
    fn is_fullscreen(&self) -> bool;
    /// Takes the whole screen back from the page. Works at once, even if the page is stuck.
    fn exit_fullscreen(&mut self);
    /// Searches the active tab, and shows what is found. The page only sees what gets
    /// selected.
    fn find(&mut self, text: &str, step: FindStep);
    /// Result of the last search, or `None` while it is going on.
    fn find_result(&self) -> Option<FindResult>;
    /// Forgets the search. What was found stays selected.
    fn stop_finding(&mut self);
    /// Asks the engine to render the current page. The result is delivered by a later
    /// [`WebEngine::poll`] and retrieved with [`WebEngine::take_frame`].
    fn request_frame(&mut self);
    /// Returns the most recently rendered frame, if any, and forgets it.
    fn take_frame(&mut self) -> Option<Frame>;
}

/// Checks that `url` is an absolute `http` or `https` URL.
///
/// Other schemes (`file`, `javascript`, `data`, ...) are rejected: the browser core never
/// asks an engine to load them.
pub fn validate_url(url: &str) -> Result<url::Url, EngineError> {
    let parsed = url::Url::parse(url.trim()).map_err(|e| EngineError::InvalidUrl(e.to_string()))?;
    match parsed.scheme() {
        "http" | "https" if parsed.host().is_some() => Ok(parsed),
        "http" | "https" => Err(EngineError::InvalidUrl("missing host".into())),
        other => Err(EngineError::InvalidUrl(format!(
            "scheme `{other}` is not allowed"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_and_https() {
        assert!(validate_url("https://example.com/path?q=1").is_ok());
        assert!(validate_url("  http://example.com  ").is_ok());
    }

    #[test]
    fn rejects_other_schemes() {
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
            "ftp://example.com",
        ] {
            assert!(
                matches!(validate_url(url), Err(EngineError::InvalidUrl(_))),
                "{url}"
            );
        }
    }

    #[test]
    fn rejects_malformed_urls() {
        for url in ["", "example.com", "https://", "http://:80"] {
            assert!(validate_url(url).is_err(), "{url}");
        }
    }
}
