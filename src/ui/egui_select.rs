//! Popup showing the drop-down list of a `<select>` element.

use std::rc::Rc;

use eframe::egui;

use crate::engine::{SelectItem, SelectMenu, SelectOption};

const MAX_HEIGHT: f32 = 320.0;
/// Below this height, the list opens above the element if there is more room there.
const COMFORTABLE_HEIGHT: f32 = 160.0;
const FRAME_MARGIN: f32 = 16.0;

/// How the user left the popup.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SelectOutcome {
    Dismissed,
    Chosen(Vec<usize>),
}

enum Row {
    Header(String),
    Option(SelectOption),
}

/// Interaction state of the list being displayed.
pub(super) struct SelectPopup {
    menu: Rc<SelectMenu>,
    rows: Vec<Row>,
    selected: Vec<usize>,
    highlighted: Option<usize>,
    scroll_to_highlighted: bool,
}

impl SelectPopup {
    pub fn new(menu: Rc<SelectMenu>) -> Self {
        let mut rows = Vec::new();
        for item in &menu.items {
            match item {
                SelectItem::Option(option) => rows.push(Row::Option(option.clone())),
                SelectItem::Group { label, options } => {
                    rows.push(Row::Header(label.clone()));
                    rows.extend(options.iter().cloned().map(Row::Option));
                }
            }
        }
        let selected = menu.selected.clone();
        let highlighted = rows
            .iter()
            .position(|row| matches!(row, Row::Option(option) if selected.contains(&option.id)));
        Self {
            menu,
            rows,
            selected,
            highlighted,
            scroll_to_highlighted: true,
        }
    }

    pub fn is_for(&self, menu: &Rc<SelectMenu>) -> bool {
        Rc::ptr_eq(&self.menu, menu)
    }

    /// Displays the list inside `page`, the page area in points. Returns something once the
    /// user is done with it.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        page: egui::Rect,
        scale: f32,
    ) -> Option<SelectOutcome> {
        if let Some(outcome) = self.handle_keys(ctx) {
            return Some(outcome);
        }

        let element = egui::Rect::from_min_size(
            page.min + egui::vec2(self.menu.x as f32, self.menu.y as f32) / scale,
            egui::vec2(self.menu.width as f32, self.menu.height as f32) / scale,
        );
        let below = page.bottom() - element.bottom();
        let above = element.top() - page.top();
        let (position, pivot, room) = if below < COMFORTABLE_HEIGHT && above > below {
            (element.left_top(), egui::Align2::LEFT_BOTTOM, above)
        } else {
            (element.left_bottom(), egui::Align2::LEFT_TOP, below)
        };
        let max_height = (room - FRAME_MARGIN).clamp(40.0, MAX_HEIGHT);
        let width = element.width().clamp(80.0, page.width().max(80.0));

        let mut clicked = None;
        // Kept inside the page area: a page must not be able to draw over the toolbar.
        let area = egui::Area::new(egui::Id::unique(("select popup", Rc::as_ptr(&self.menu))))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(position)
            .constrain_to(page)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(width);
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                        clicked = self.rows(ui, max_height);
                    });
                });
            });

        if let Some(index) = clicked {
            return self.activate(index);
        }
        let pressed_outside = ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { pos, pressed: true, .. }
                    if !area.response.rect.contains(*pos))
            })
        });
        pressed_outside.then(|| self.leave())
    }

    /// Only lays out the visible rows, as pages can have lists of thousands of options. Returns
    /// the index of the clicked row.
    fn rows(&mut self, ui: &mut egui::Ui, max_height: f32) -> Option<usize> {
        let row_height = ui.spacing().interact_size.y;
        let mut scroll = egui::ScrollArea::vertical().max_height(max_height);
        if std::mem::take(&mut self.scroll_to_highlighted)
            && let Some(index) = self.highlighted
        {
            let top = index as f32 * (row_height + ui.spacing().item_spacing.y);
            scroll = scroll.vertical_scroll_offset((top - max_height / 2.0).max(0.0));
        }
        let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);

        let mut clicked = None;
        scroll.show_rows(ui, row_height, self.rows.len(), |ui, range| {
            for index in range {
                let option = match &self.rows[index] {
                    Row::Header(label) => {
                        let text = egui::RichText::new(label).strong();
                        ui.add_enabled(false, egui::Button::new(text).frame(false).truncate());
                        continue;
                    }
                    Row::Option(option) => option,
                };
                let highlighted = self.highlighted == Some(index);
                let selected = if self.menu.multiple {
                    self.selected.contains(&option.id)
                } else {
                    highlighted
                };
                let mut button = egui::Button::selectable(selected, option.label.as_str())
                    .truncate()
                    .min_size(egui::vec2(0.0, row_height));
                if self.menu.multiple && highlighted {
                    button = button.stroke(ui.visuals().selection.stroke);
                }
                let response = ui.add_enabled(!option.disabled, button);
                if response.clicked() {
                    clicked = Some(index);
                } else if response.hovered() && pointer_moved {
                    self.highlighted = Some(index);
                }
            }
        });
        clicked
    }

    fn handle_keys(&mut self, ctx: &egui::Context) -> Option<SelectOutcome> {
        let keys: Vec<egui::Key> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key, pressed: true, ..
                    } => Some(*key),
                    _ => None,
                })
                .collect()
        });
        for key in keys {
            match key {
                egui::Key::ArrowDown => self.move_highlight(true),
                egui::Key::ArrowUp => self.move_highlight(false),
                egui::Key::Home => {
                    self.highlighted = None;
                    self.move_highlight(true);
                }
                egui::Key::End => {
                    self.highlighted = None;
                    self.move_highlight(false);
                }
                egui::Key::Escape | egui::Key::Tab => return Some(self.leave()),
                egui::Key::Enter | egui::Key::Space => {
                    let outcome = match self.highlighted {
                        Some(index) => self.activate(index),
                        None => Some(self.leave()),
                    };
                    if outcome.is_some() {
                        return outcome;
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Moves to the next option that can be chosen, and stays in place if there is none.
    /// Without a current one, starts from the first or the last option.
    fn move_highlight(&mut self, down: bool) {
        let usable =
            |index: &usize| matches!(&self.rows[*index], Row::Option(option) if !option.disabled);
        let next = match (down, self.highlighted) {
            (true, current) => (current.map_or(0, |i| i + 1)..self.rows.len()).find(usable),
            (false, current) => (0..current.unwrap_or(self.rows.len())).rev().find(usable),
        };
        if next.is_some() {
            self.highlighted = next;
            self.scroll_to_highlighted = true;
        }
    }

    /// Chooses the option, which ends the interaction unless several can be selected.
    fn activate(&mut self, index: usize) -> Option<SelectOutcome> {
        let Row::Option(option) = &self.rows[index] else {
            return None;
        };
        if option.disabled {
            return None;
        }
        if !self.menu.multiple {
            return Some(SelectOutcome::Chosen(vec![option.id]));
        }
        match self.selected.iter().position(|id| *id == option.id) {
            Some(position) => {
                self.selected.remove(position);
            }
            None => self.selected.push(option.id),
        }
        None
    }

    /// Leaving a multiple selection keeps what has been checked so far.
    fn leave(&self) -> SelectOutcome {
        if self.menu.multiple {
            SelectOutcome::Chosen(self.selected.clone())
        } else {
            SelectOutcome::Dismissed
        }
    }
}
