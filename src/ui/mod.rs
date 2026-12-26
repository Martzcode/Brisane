//! User interface abstraction.
//!
//! The application core only depends on the [`BrowserUi`] trait defined here. No type from a
//! concrete UI toolkit (egui or any other) may appear in this module, so that the toolkit can
//! be replaced by writing a new adapter.

mod egui_adapter;
mod egui_context_menu;
mod egui_dialog;
mod egui_input;
mod egui_select;
mod egui_tabs;

pub use egui_adapter::EguiUi;

use std::fmt;

use crate::engine::WebEngine;

#[derive(Debug, PartialEq, Eq)]
pub struct UiError(pub String);

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ui error: {}", self.0)
    }
}

impl std::error::Error for UiError {}

/// A user interface that displays a [`WebEngine`] and lets the user drive it.
pub trait BrowserUi {
    /// Opens the interface and runs it until the user closes it.
    ///
    /// Must be called from the main thread. The engine is used from that same thread only.
    fn run(self: Box<Self>, engine: Box<dyn WebEngine>) -> Result<(), UiError>;
}

/// Turns what the user typed in the address bar into a URL string.
///
/// Input without an explicit `scheme://` is assumed to be a secure web address. The result is
/// not trusted: the engine still validates it before loading.
pub fn normalize_address(input: &str) -> String {
    let input = input.trim();
    if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::validate_url;

    #[test]
    fn adds_https_when_scheme_is_missing() {
        assert_eq!(normalize_address("example.com"), "https://example.com");
        assert_eq!(
            normalize_address("  example.com/a  "),
            "https://example.com/a"
        );
        assert_eq!(
            normalize_address("localhost:8080"),
            "https://localhost:8080"
        );
    }

    #[test]
    fn keeps_explicit_scheme() {
        assert_eq!(
            normalize_address("http://example.com"),
            "http://example.com"
        );
    }

    #[test]
    fn dangerous_input_is_still_rejected_by_the_engine_validation() {
        for input in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
        ] {
            assert!(validate_url(&normalize_address(input)).is_err(), "{input}");
        }
    }
}
