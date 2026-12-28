//! Bar to search in the page, drawn over it.

use eframe::egui;

use crate::engine::{FindResult, FindStep};

const FIELD_WIDTH: f32 = 180.0;
const PREVIOUS_ICON: &str = "↑";
const NEXT_ICON: &str = "↓";

pub struct FindBar {
    pub text: String,
    focus_pending: bool,
    rect: egui::Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindAction {
    Find(FindStep),
    Close,
}

impl FindBar {
    pub fn new(text: String) -> Self {
        Self {
            text,
            focus_pending: true,
            rect: egui::Rect::NOTHING,
        }
    }

    /// Gives the focus to the field, with its content selected.
    pub fn focus(&mut self) {
        self.focus_pending = true;
    }

    /// Area covered in the last frame.
    pub fn rect(&self) -> egui::Rect {
        self.rect
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        page: egui::Rect,
        result: Option<FindResult>,
    ) -> Option<FindAction> {
        let mut action = None;
        let area = egui::Area::new(egui::Id::unique("find"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(page.right_top() + egui::vec2(-24.0, 0.0))
            .constrain_to(page)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| action = self.content(ui, result))
                });
            });
        self.rect = area.response.rect;
        action
    }

    fn content(&mut self, ui: &mut egui::Ui, result: Option<FindResult>) -> Option<FindAction> {
        let mut action = None;
        let is_missing = result.is_some_and(|result| result.total == 0) && !self.text.is_empty();
        let mut edit = egui::TextEdit::singleline(&mut self.text)
            .hint_text("Find in page")
            .desired_width(FIELD_WIDTH);
        if is_missing {
            edit = edit.text_color(ui.visuals().error_fg_color);
        }
        let output = edit.show(ui);
        let field = &output.response.response;
        if std::mem::take(&mut self.focus_pending) {
            field.request_focus();
            let mut state = output.state;
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::default(),
                egui::text::CCursor::new(self.text.chars().count()),
            );
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), field.id);
        }
        if field.changed() {
            action = Some(FindAction::Find(FindStep::Stay));
        }
        // The field loses the focus with both keys.
        if field.lost_focus() {
            let (step, escape) = ui.input(|i| {
                let step = i.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.shift => Some(FindStep::Previous),
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        ..
                    } => Some(FindStep::Next),
                    _ => None,
                });
                (step, i.key_pressed(egui::Key::Escape))
            });
            if escape {
                return Some(FindAction::Close);
            }
            if let Some(step) = step {
                field.request_focus();
                action = Some(FindAction::Find(step));
            }
        }
        let status = match result {
            Some(result) if !self.text.is_empty() => {
                format!("{}/{}", result.current, result.total)
            }
            _ => String::new(),
        };
        ui.add_sized([56.0, 18.0], egui::Label::new(status).truncate());
        let icon = |icon| egui::Button::new(egui::RichText::new(icon).monospace());
        let has_matches = result.is_some_and(|result| result.total > 0);
        for (text, step, hint) in [
            (PREVIOUS_ICON, FindStep::Previous, "Previous"),
            (NEXT_ICON, FindStep::Next, "Next"),
        ] {
            let button = ui.add_enabled(has_matches, icon(text)).on_hover_text(hint);
            if button.clicked() {
                action = Some(FindAction::Find(step));
            }
        }
        if ui.add(icon("×")).on_hover_text("Close").clicked() {
            action = Some(FindAction::Close);
        }
        action
    }
}
