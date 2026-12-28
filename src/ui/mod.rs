//! User interface abstraction.
//!
//! The application core only depends on the [`BrowserUi`] trait defined here. No type from a
//! concrete UI toolkit (egui or any other) may appear in this module, so that the toolkit can
//! be replaced by writing a new adapter.

mod egui_adapter;
mod egui_context_menu;
mod egui_dialog;
mod egui_downloads;
mod egui_find;
mod egui_input;
mod egui_library;
mod egui_pages;
mod egui_select;
mod egui_settings;
mod egui_tabs;
mod file_dialog;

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
