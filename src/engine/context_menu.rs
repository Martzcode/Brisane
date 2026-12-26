//! Menu opened by a right click on the page. Its content depends on what is under the pointer.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextMenuItem {
    Action {
        /// Identifies the action when reporting the choice of the user.
        id: usize,
        label: String,
        enabled: bool,
    },
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextMenu {
    /// Where to open the menu in the page viewport, in physical pixels.
    pub x: i32,
    pub y: i32,
    pub items: Vec<ContextMenuItem>,
}
