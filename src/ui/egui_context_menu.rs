//! Popup showing the context menu of the page.

use std::rc::Rc;

use eframe::egui;

use crate::engine::{ContextMenu, ContextMenuItem};

const WIDTH: f32 = 220.0;

/// How the user left the menu.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MenuOutcome {
    Dismissed,
    Chosen(usize),
}

/// Interaction state of the menu being displayed.
pub(super) struct MenuPopup {
    menu: Rc<ContextMenu>,
    /// Index of the item reached with the arrow keys.
    highlighted: Option<usize>,
}

impl MenuPopup {
    pub fn new(menu: Rc<ContextMenu>) -> Self {
        Self {
            menu,
            highlighted: None,
        }
    }

    pub fn is_for(&self, menu: &Rc<ContextMenu>) -> bool {
        Rc::ptr_eq(&self.menu, menu)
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
                        for (index, item) in self.menu.items.iter().enumerate() {
                            let ContextMenuItem::Action { id, label, enabled } = item else {
                                ui.separator();
                                continue;
                            };
                            let highlighted = self.highlighted == Some(index);
                            let button =
                                egui::Button::selectable(highlighted, label.as_str()).truncate();
                            if ui.add_enabled(*enabled, button).clicked() {
                                chosen = Some(*id);
                            }
                        }
                    });
                });
            });

        if let Some(id) = chosen {
            return Some(MenuOutcome::Chosen(id));
        }
        let pressed_outside = ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { pos, pressed: true, .. }
                    if !area.response.rect.contains(*pos))
            })
        });
        pressed_outside.then_some(MenuOutcome::Dismissed)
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
        let items = &self.menu.items;
        let usable =
            |index: &usize| matches!(items[*index], ContextMenuItem::Action { enabled: true, .. });
        if down {
            let first = self.highlighted.map_or(0, |index| index + 1);
            self.highlighted = (first..items.len()).find(usable).or(self.highlighted);
        } else if up {
            let end = self.highlighted.unwrap_or(items.len());
            self.highlighted = (0..end).rev().find(usable).or(self.highlighted);
        }
        if enter && let Some(index) = self.highlighted {
            let ContextMenuItem::Action { id, .. } = &items[index] else {
                return None;
            };
            return Some(MenuOutcome::Chosen(*id));
        }
        escape.then_some(MenuOutcome::Dismissed)
    }
}
