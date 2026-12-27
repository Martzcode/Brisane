//! Popup showing the context menu of the page.

use std::rc::Rc;

use eframe::egui;

use crate::engine::{ContextAction, ContextMenu, ContextMenuItem};
use crate::search::SearchEngine;

const WIDTH: f32 = 300.0;
const MAX_SEARCH_LENGTH: usize = 24;

/// How the user left the menu.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MenuOutcome {
    Dismissed,
    Chosen(ContextAction),
}

/// Interaction state of the menu being displayed.
pub(super) struct MenuPopup {
    menu: Rc<ContextMenu>,
    /// Item reached with the arrow keys, counting from the first group.
    highlighted: Option<usize>,
    rect: egui::Rect,
    engine: SearchEngine,
}

impl MenuPopup {
    pub fn new(menu: Rc<ContextMenu>, engine: SearchEngine) -> Self {
        Self {
            menu,
            highlighted: None,
            rect: egui::Rect::NOTHING,
            engine,
        }
    }

    pub fn is_for(&self, menu: &Rc<ContextMenu>) -> bool {
        Rc::ptr_eq(&self.menu, menu)
    }

    /// A right click elsewhere moves the menu there, so the page has to receive it.
    pub fn is_reopening(&self, event: &egui::Event) -> bool {
        matches!(event, egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            ..
        } if !self.rect.contains(*pos))
    }

    /// Displays the menu inside `page`, the page area in points. Returns something once the user is
    /// done with it.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        page: egui::Rect,
        scale: f32,
    ) -> Option<MenuOutcome> {
        if let Some(outcome) = self.handle_keys(ctx) {
            return Some(outcome);
        }

        let mut chosen = None;
        let position = page.min + egui::vec2(self.menu.x as f32, self.menu.y as f32) / scale;
        let area = egui::Area::new(egui::Id::unique(("context menu", Rc::as_ptr(&self.menu))))
            .order(egui::Order::Foreground)
            .fixed_pos(position)
            .constrain_to(page)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(WIDTH.min(page.width()));
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                        chosen = self.groups(ui);
                    });
                });
            });
        self.rect = area.response.rect;

        if let Some(action) = chosen {
            return Some(MenuOutcome::Chosen(action));
        }
        let pressed_outside = ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { pos, pressed: true, .. }
                    if !self.rect.contains(*pos))
            })
        });
        pressed_outside.then_some(MenuOutcome::Dismissed)
    }

    fn groups(&self, ui: &mut egui::Ui) -> Option<ContextAction> {
        let mut chosen = None;
        let mut index = 0;
        for (number, group) in self.menu.groups.iter().enumerate() {
            if number > 0 {
                ui.separator();
            }
            for item in group {
                let highlighted = self.highlighted == Some(index);
                let mut button = egui::Button::selectable(highlighted, self.label(item.action));
                if let Some(shortcut) = shortcut(item.action) {
                    button = button.shortcut_text(shortcut);
                }
                if ui.add_enabled(item.enabled, button).clicked() {
                    chosen = Some(item.action);
                }
                index += 1;
            }
        }
        chosen
    }

    /// Same wording as the other browsers.
    fn label(&self, action: ContextAction) -> String {
        let label = match action {
            ContextAction::OpenLink => "Open link in new tab",
            ContextAction::OpenLinkInWindow => "Open link in new window",
            ContextAction::OpenLinkInPrivateWindow => "Open link in new private window",
            ContextAction::SaveLink => "Save link",
            ContextAction::CopyLink => "Copy link address",
            ContextAction::OpenImage => "Open image in new tab",
            ContextAction::SaveImage => "Save image",
            ContextAction::CopyImage => "Copy image",
            ContextAction::CopyImageLink => "Copy image address",
            ContextAction::Cut => "Cut",
            ContextAction::Copy => "Copy",
            ContextAction::Paste => "Paste",
            ContextAction::SelectAll => "Select all",
            ContextAction::Back => "Back",
            ContextAction::Forward => "Forward",
            ContextAction::Reload => "Reload",
            ContextAction::SavePage => "Save page",
            ContextAction::Screenshot => "Take screenshot",
            ContextAction::ViewSource => "View page source",
            ContextAction::Search => {
                let text = self.menu.selection.as_deref().unwrap_or_default();
                let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let short: String = words.chars().take(MAX_SEARCH_LENGTH).collect();
                let more = if short.len() < words.len() { "..." } else { "" };
                return format!("Search {} for \"{short}{more}\"", self.engine.name());
            }
        };
        label.to_owned()
    }

    fn handle_keys(&mut self, ctx: &egui::Context) -> Option<MenuOutcome> {
        let (down, up, enter, escape) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Tab),
            )
        });
        let items: Vec<ContextMenuItem> = self.menu.groups.iter().flatten().copied().collect();
        let usable = |index: &usize| items[*index].enabled;
        if down {
            let first = self.highlighted.map_or(0, |index| index + 1);
            self.highlighted = (first..items.len()).find(usable).or(self.highlighted);
        } else if up {
            let end = self.highlighted.unwrap_or(items.len());
            self.highlighted = (0..end).rev().find(usable).or(self.highlighted);
        }
        if enter && let Some(index) = self.highlighted {
            return Some(MenuOutcome::Chosen(items[index].action));
        }
        escape.then_some(MenuOutcome::Dismissed)
    }
}

fn shortcut(action: ContextAction) -> Option<&'static str> {
    let (mac, other) = match action {
        ContextAction::Cut => ("Cmd+X", "Ctrl+X"),
        ContextAction::Copy => ("Cmd+C", "Ctrl+C"),
        ContextAction::Paste => ("Cmd+V", "Ctrl+V"),
        ContextAction::SelectAll => ("Cmd+A", "Ctrl+A"),
        ContextAction::Back => ("Cmd+[", "Alt+Left"),
        ContextAction::Forward => ("Cmd+]", "Alt+Right"),
        ContextAction::Reload => ("Cmd+R", "Ctrl+R"),
        ContextAction::SavePage => ("Cmd+S", "Ctrl+S"),
        ContextAction::Screenshot => ("Cmd+Shift+S", "Ctrl+Shift+S"),
        ContextAction::ViewSource => ("Cmd+U", "Ctrl+U"),
        _ => return None,
    };
    Some(if cfg!(target_os = "macos") {
        mac
    } else {
        other
    })
}
