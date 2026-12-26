//! Translation of egui input events into engine input events.

use eframe::egui;

use crate::engine::{Cursor, InputEvent, Key, Modifiers, MouseButton, Point};

/// Pixels scrolled by one wheel line, before applying the screen scale.
const LINE_HEIGHT: f32 = 76.0;

/// Turns raw egui events into page input. Remembers what is held down, so that the page always
/// gets a release for each press.
#[derive(Default)]
pub(super) struct InputTranslator {
    held_keys: Vec<(egui::Key, Key)>,
    held_buttons: Vec<MouseButton>,
    modifiers: Modifiers,
    hovering: bool,
    last_position: Point,
}

impl InputTranslator {
    /// `rect` is the page area in egui points and `scale` the number of pixels per point.
    /// Keyboard events are only kept when `focused` is true.
    pub fn translate(
        &mut self,
        events: &[egui::Event],
        rect: egui::Rect,
        scale: f32,
        focused: bool,
    ) -> Vec<InputEvent> {
        let mut out = Vec::new();
        if !focused {
            self.release_keys(&mut out);
        }

        // egui reports a key and the text it produces as two consecutive events, while a page
        // expects a single one: keep the key until its text shows up.
        let mut pending: Option<(egui::Key, bool)> = None;
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } if focused => {
                    self.sync_modifiers(to_modifiers(*modifiers), &mut out);
                    pending = None;
                    if !pressed {
                        self.release_key(*key, &mut out);
                    } else if let Some(translated) = named_key(*key) {
                        self.press_key(*key, translated, *repeat, &mut out);
                    } else if modifiers.ctrl || modifiers.command {
                        // Shortcuts produce no text.
                        if let Some(text) = shortcut_text(*key, modifiers.shift) {
                            self.press_key(*key, Key::Character(text), *repeat, &mut out);
                        }
                    } else {
                        pending = Some((*key, *repeat));
                    }
                }
                egui::Event::Text(text) if focused => {
                    let key = Key::Character(text.clone());
                    if let Some((source, repeat)) = pending.take() {
                        self.press_key(source, key, repeat, &mut out);
                    } else {
                        // Text without a known key, for example composed with a dead key.
                        out.push(self.key_event(key.clone(), true, false));
                        out.push(self.key_event(key, false, false));
                    }
                }
                // egui swallows the clipboard shortcuts. Give them back to the page, which reads
                // or writes the clipboard itself.
                egui::Event::Copy if focused => self.press_shortcut("c", &mut out),
                egui::Event::Cut if focused => self.press_shortcut("x", &mut out),
                egui::Event::Paste(_) if focused => self.press_shortcut("v", &mut out),
                egui::Event::ModifiersChanged(modifiers) if focused => {
                    self.sync_modifiers(to_modifiers(*modifiers), &mut out);
                }
                egui::Event::PointerMoved(pos) => {
                    // A drag started on the page keeps going outside of it.
                    if rect.contains(*pos) || !self.held_buttons.is_empty() {
                        self.hovering = true;
                        self.last_position = to_point(*pos, rect, scale);
                        out.push(InputEvent::MouseMoved(self.last_position));
                    } else {
                        self.leave(&mut out);
                    }
                }
                egui::Event::PointerGone => self.leave(&mut out),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let button = to_button(*button);
                    let held = self.held_buttons.iter().position(|b| *b == button);
                    match (*pressed, held) {
                        (true, None) if rect.contains(*pos) => self.held_buttons.push(button),
                        (false, Some(index)) => {
                            self.held_buttons.remove(index);
                        }
                        _ => continue,
                    }
                    self.last_position = to_point(*pos, rect, scale);
                    out.push(InputEvent::MouseButton {
                        button,
                        pressed: *pressed,
                        position: self.last_position,
                    });
                }
                egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } if self.hovering => {
                    let pixels = match unit {
                        egui::MouseWheelUnit::Point => *delta,
                        egui::MouseWheelUnit::Line => *delta * LINE_HEIGHT,
                        egui::MouseWheelUnit::Page => *delta * rect.size(),
                    } * scale;
                    if pixels != egui::Vec2::ZERO {
                        out.push(InputEvent::Wheel {
                            delta_x: pixels.x,
                            delta_y: pixels.y,
                            position: self.last_position,
                            modifiers: to_modifiers(*modifiers),
                        });
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn key_event(&self, key: Key, pressed: bool, repeat: bool) -> InputEvent {
        InputEvent::Key {
            key,
            pressed,
            repeat,
            modifiers: self.modifiers,
        }
    }

    /// Sends a shortcut in its usual form, whatever keys triggered it (Shift+Insert also pastes
    /// on Windows, for example).
    fn press_shortcut(&mut self, character: &str, out: &mut Vec<InputEvent>) {
        let is_mac = cfg!(target_os = "macos");
        let held = self.modifiers;
        let command = Modifiers {
            ctrl: !is_mac,
            meta: is_mac,
            ..Modifiers::default()
        };
        self.sync_modifiers(command, out);
        for pressed in [true, false] {
            let key = Key::Character(character.to_owned());
            out.push(self.key_event(key, pressed, false));
        }
        // Without this the page would believe the modifier is still down, and treat the next
        // click on a link as a Ctrl+click.
        self.sync_modifiers(held, out);
    }

    fn press_key(&mut self, source: egui::Key, key: Key, repeat: bool, out: &mut Vec<InputEvent>) {
        self.held_keys.retain(|(held, _)| *held != source);
        self.held_keys.push((source, key.clone()));
        out.push(self.key_event(key, true, repeat));
    }

    fn release_key(&mut self, source: egui::Key, out: &mut Vec<InputEvent>) {
        if let Some(index) = self.held_keys.iter().position(|(held, _)| *held == source) {
            let (_, key) = self.held_keys.remove(index);
            out.push(self.key_event(key, false, false));
        }
    }

    fn release_keys(&mut self, out: &mut Vec<InputEvent>) {
        for (_, key) in std::mem::take(&mut self.held_keys) {
            out.push(self.key_event(key, false, false));
        }
        self.sync_modifiers(Modifiers::default(), out);
    }

    /// egui has no key event for the modifiers themselves, so derive them from state changes.
    fn sync_modifiers(&mut self, new: Modifiers, out: &mut Vec<InputEvent>) {
        let old = std::mem::replace(&mut self.modifiers, new);
        for (key, was_down, is_down) in [
            (Key::Shift, old.shift, new.shift),
            (Key::Control, old.ctrl, new.ctrl),
            (Key::Alt, old.alt, new.alt),
            (Key::Meta, old.meta, new.meta),
        ] {
            if was_down != is_down {
                out.push(self.key_event(key, is_down, false));
            }
        }
    }

    fn leave(&mut self, out: &mut Vec<InputEvent>) {
        if std::mem::take(&mut self.hovering) {
            out.push(InputEvent::MouseLeft);
        }
    }
}

fn to_point(pos: egui::Pos2, rect: egui::Rect, scale: f32) -> Point {
    let local = (pos - rect.min) * scale;
    Point {
        x: local.x,
        y: local.y,
    }
}

fn to_button(button: egui::PointerButton) -> MouseButton {
    match button {
        egui::PointerButton::Primary => MouseButton::Left,
        egui::PointerButton::Secondary => MouseButton::Right,
        egui::PointerButton::Middle => MouseButton::Middle,
        egui::PointerButton::Extra1 => MouseButton::Back,
        egui::PointerButton::Extra2 => MouseButton::Forward,
    }
}

fn to_modifiers(modifiers: egui::Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        meta: modifiers.mac_cmd,
    }
}

/// The windowing backend then maps the icon to the native cursor of the system.
pub(super) fn to_cursor_icon(cursor: Cursor) -> egui::CursorIcon {
    match cursor {
        Cursor::None => egui::CursorIcon::None,
        Cursor::Default => egui::CursorIcon::Default,
        Cursor::Pointer => egui::CursorIcon::PointingHand,
        Cursor::ContextMenu => egui::CursorIcon::ContextMenu,
        Cursor::Help => egui::CursorIcon::Help,
        Cursor::Progress => egui::CursorIcon::Progress,
        Cursor::Wait => egui::CursorIcon::Wait,
        Cursor::Cell => egui::CursorIcon::Cell,
        Cursor::Crosshair => egui::CursorIcon::Crosshair,
        Cursor::Text => egui::CursorIcon::Text,
        Cursor::VerticalText => egui::CursorIcon::VerticalText,
        Cursor::Alias => egui::CursorIcon::Alias,
        Cursor::Copy => egui::CursorIcon::Copy,
        Cursor::Move => egui::CursorIcon::Move,
        Cursor::NoDrop => egui::CursorIcon::NoDrop,
        Cursor::NotAllowed => egui::CursorIcon::NotAllowed,
        Cursor::Grab => egui::CursorIcon::Grab,
        Cursor::Grabbing => egui::CursorIcon::Grabbing,
        Cursor::EResize => egui::CursorIcon::ResizeEast,
        Cursor::NResize => egui::CursorIcon::ResizeNorth,
        Cursor::NeResize => egui::CursorIcon::ResizeNorthEast,
        Cursor::NwResize => egui::CursorIcon::ResizeNorthWest,
        Cursor::SResize => egui::CursorIcon::ResizeSouth,
        Cursor::SeResize => egui::CursorIcon::ResizeSouthEast,
        Cursor::SwResize => egui::CursorIcon::ResizeSouthWest,
        Cursor::WResize => egui::CursorIcon::ResizeWest,
        Cursor::EwResize => egui::CursorIcon::ResizeHorizontal,
        Cursor::NsResize => egui::CursorIcon::ResizeVertical,
        Cursor::NeswResize => egui::CursorIcon::ResizeNeSw,
        Cursor::NwseResize => egui::CursorIcon::ResizeNwSe,
        Cursor::ColResize => egui::CursorIcon::ResizeColumn,
        Cursor::RowResize => egui::CursorIcon::ResizeRow,
        Cursor::AllScroll => egui::CursorIcon::AllScroll,
        Cursor::ZoomIn => egui::CursorIcon::ZoomIn,
        Cursor::ZoomOut => egui::CursorIcon::ZoomOut,
    }
}

/// Keys that never produce text.
fn named_key(key: egui::Key) -> Option<Key> {
    Some(match key {
        egui::Key::Enter => Key::Enter,
        egui::Key::Tab => Key::Tab,
        egui::Key::Backspace => Key::Backspace,
        egui::Key::Delete => Key::Delete,
        egui::Key::Insert => Key::Insert,
        egui::Key::Escape => Key::Escape,
        egui::Key::ArrowLeft => Key::ArrowLeft,
        egui::Key::ArrowRight => Key::ArrowRight,
        egui::Key::ArrowUp => Key::ArrowUp,
        egui::Key::ArrowDown => Key::ArrowDown,
        egui::Key::Home => Key::Home,
        egui::Key::End => Key::End,
        egui::Key::PageUp => Key::PageUp,
        egui::Key::PageDown => Key::PageDown,
        egui::Key::F1 => Key::Function(1),
        egui::Key::F2 => Key::Function(2),
        egui::Key::F3 => Key::Function(3),
        egui::Key::F4 => Key::Function(4),
        egui::Key::F5 => Key::Function(5),
        egui::Key::F6 => Key::Function(6),
        egui::Key::F7 => Key::Function(7),
        egui::Key::F8 => Key::Function(8),
        egui::Key::F9 => Key::Function(9),
        egui::Key::F10 => Key::Function(10),
        egui::Key::F11 => Key::Function(11),
        egui::Key::F12 => Key::Function(12),
        _ => return None,
    })
}

/// The character of a key pressed as part of a shortcut such as Ctrl+A.
fn shortcut_text(key: egui::Key, shift: bool) -> Option<String> {
    match key {
        egui::Key::Space => return Some(" ".to_owned()),
        // egui displays it with the typographic minus sign.
        egui::Key::Minus => return Some("-".to_owned()),
        _ => {}
    }
    let symbol = key.symbol_or_name();
    // Longer names belong to keys without a character, such as media keys.
    (symbol.chars().count() == 1).then(|| {
        if shift {
            symbol.to_owned()
        } else {
            symbol.to_lowercase()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: egui::Rect = egui::Rect {
        min: egui::pos2(10.0, 30.0),
        max: egui::pos2(110.0, 130.0),
    };

    fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    fn button(x: f32, y: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: egui::pos2(x, y),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Keys sent to the page, as (key, pressed).
    fn keys(events: Vec<InputEvent>) -> Vec<(Key, bool)> {
        events
            .into_iter()
            .filter_map(|event| match event {
                InputEvent::Key { key, pressed, .. } => Some((key, pressed)),
                _ => None,
            })
            .collect()
    }

    fn character(text: &str) -> Key {
        Key::Character(text.to_owned())
    }

    #[test]
    fn positions_are_relative_to_the_page_and_scaled() {
        let events = [egui::Event::PointerMoved(egui::pos2(15.0, 40.0))];
        let out = InputTranslator::default().translate(&events, RECT, 2.0, false);
        assert_eq!(out, [InputEvent::MouseMoved(Point { x: 10.0, y: 20.0 })]);
    }

    #[test]
    fn clicks_outside_the_page_are_ignored() {
        let events = [button(5.0, 5.0, true), button(50.0, 50.0, false)];
        let out = InputTranslator::default().translate(&events, RECT, 1.0, true);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn a_press_on_the_page_is_released_even_outside() {
        let events = [button(50.0, 50.0, true), button(5.0, 5.0, false)];
        let out = InputTranslator::default().translate(&events, RECT, 1.0, true);
        assert_eq!(out.len(), 2);
        assert!(matches!(
            out[1],
            InputEvent::MouseButton { pressed: false, .. }
        ));
    }

    #[test]
    fn text_is_attached_to_the_key_that_produced_it() {
        // On an AZERTY layout, the key reported as `2` types an accented letter.
        let mut input = InputTranslator::default();
        let none = egui::Modifiers::NONE;
        let events = [
            key(egui::Key::Num2, true, none),
            egui::Event::Text("é".to_owned()),
            key(egui::Key::Num2, false, none),
        ];
        let out = keys(input.translate(&events, RECT, 1.0, true));
        assert_eq!(out, [(character("é"), true), (character("é"), false)]);
    }

    #[test]
    fn shortcuts_carry_their_character_and_modifier() {
        let mut input = InputTranslator::default();
        let events = [key(egui::Key::A, true, egui::Modifiers::CTRL)];
        let out = keys(input.translate(&events, RECT, 1.0, true));
        assert_eq!(out, [(Key::Control, true), (character("a"), true)]);
    }

    #[test]
    fn clipboard_shortcuts_reach_the_focused_page() {
        let events = [
            egui::Event::Copy,
            egui::Event::Cut,
            egui::Event::Paste("text".to_owned()),
        ];
        let mut input = InputTranslator::default();
        assert!(input.translate(&events, RECT, 1.0, false).is_empty());

        let command = if cfg!(target_os = "macos") {
            Key::Meta
        } else {
            Key::Control
        };
        let out = keys(input.translate(&events, RECT, 1.0, true));
        let expected: Vec<(Key, bool)> = ["c", "x", "v"]
            .into_iter()
            .flat_map(|text| {
                [
                    (command.clone(), true),
                    (character(text), true),
                    (character(text), false),
                    (command.clone(), false),
                ]
            })
            .collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn keyboard_is_ignored_without_focus_and_held_keys_are_released() {
        let mut input = InputTranslator::default();
        let events = [key(egui::Key::Enter, true, egui::Modifiers::NONE)];
        assert!(input.translate(&events, RECT, 1.0, false).is_empty());

        input.translate(&events, RECT, 1.0, true);
        let out = keys(input.translate(&[], RECT, 1.0, false));
        assert_eq!(out, [(Key::Enter, false)]);
    }
}
