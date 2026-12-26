//! Message boxes opened by scripts: `alert()`, `confirm()` and `prompt()`.
//!
//! The page is suspended until the user answers. All the text comes from the page: it is untrusted
//! and must not be mistaken for a message of the browser.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt { default: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    /// Site to display as the author of the message.
    pub site: String,
    pub message: String,
    pub kind: DialogKind,
    /// The page already opened one since it was loaded: offer to block the next ones.
    pub repeated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogAnswer {
    Cancelled,
    /// With the text typed by the user, empty unless it is a prompt.
    Accepted(String),
}
