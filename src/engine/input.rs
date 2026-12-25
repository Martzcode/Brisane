//! User input sent to the page, independent from both the engine and the UI toolkit.

/// Position inside the page viewport, in physical pixels from its top-left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The Command key on macOS.
    pub meta: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A key that produces text. Holds the text itself, layout already applied.
    Character(String),
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Escape,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// Function keys, `Function(1)` being F1.
    Function(u8),
    Shift,
    Control,
    Alt,
    Meta,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    MouseMoved(Point),
    MouseButton {
        button: MouseButton,
        pressed: bool,
        position: Point,
    },
    /// The pointer is no longer over the page.
    MouseLeft,
    /// Scroll request in physical pixels. Positive values reveal what is above (`delta_y`) or
    /// to the left (`delta_x`) of the viewport.
    Wheel {
        delta_x: f32,
        delta_y: f32,
        position: Point,
        modifiers: Modifiers,
    },
    Key {
        key: Key,
        pressed: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
}
