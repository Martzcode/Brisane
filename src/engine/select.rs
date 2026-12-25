//! Drop-down list of a `<select>` element, to be displayed by the user interface.
//!
//! Labels come from the page: they are untrusted and must only be shown as plain text.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    /// Identifies the option when reporting the choice of the user.
    pub id: usize,
    pub label: String,
    pub disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectItem {
    Option(SelectOption),
    Group {
        label: String,
        options: Vec<SelectOption>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectMenu {
    /// Area of the element in the page viewport, in physical pixels.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub items: Vec<SelectItem>,
    /// Ids of the options currently selected.
    pub selected: Vec<usize>,
    /// Whether several options can be selected at once.
    pub multiple: bool,
}
