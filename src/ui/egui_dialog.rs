//! Message box opened by a page, drawn over it.

use std::rc::Rc;

use eframe::egui;

use crate::engine::{Dialog, DialogAnswer, DialogKind};

const WIDTH: f32 = 380.0;
const MARGIN: f32 = 24.0;

/// State of the message box being displayed.
pub(super) struct DialogBox {
    dialog: Rc<Dialog>,
    text: String,
    block_next: bool,
    focus_pending: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct DialogOutcome {
    pub answer: DialogAnswer,
    pub block_next: bool,
}

impl DialogBox {
    pub fn new(dialog: Rc<Dialog>) -> Self {
        let text = match &dialog.kind {
            DialogKind::Prompt { default } => default.clone(),
            _ => String::new(),
        };
        Self {
            dialog,
            text,
            block_next: false,
            focus_pending: true,
        }
    }

    pub fn is_for(&self, dialog: &Rc<Dialog>) -> bool {
        Rc::ptr_eq(&self.dialog, dialog)
    }

    /// Displays the box inside `page`, the page area in points, so that it can never cover the
    /// address bar. Returns something once the user has answered.
    pub fn show(&mut self, ctx: &egui::Context, page: egui::Rect) -> Option<DialogOutcome> {
        let (mut accepted, mut cancelled) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let id = egui::Id::unique(("page dialog", Rc::as_ptr(&self.dialog)));

        // Shows that the page is suspended. Also swallows the clicks meant for it.
        egui::Area::new(id.with("shade"))
            .order(egui::Order::Middle)
            .fixed_pos(page.min)
            .show(ctx, |ui| {
                ui.allocate_rect(page, egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(page, 0.0, egui::Color32::from_black_alpha(96));
            });

        egui::Area::new(id)
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(page.center_top() + egui::vec2(0.0, MARGIN))
            .constrain_to(page)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(16.0)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH.min(page.width() - 2.0 * MARGIN).max(120.0));
                        let title = format!("{} says", self.dialog.site);
                        ui.label(egui::RichText::new(title).strong());
                        ui.add_space(8.0);
                        egui::ScrollArea::vertical()
                            .max_height((page.height() - 180.0).max(40.0))
                            .show(ui, |ui| ui.label(&self.dialog.message));
                        if matches!(self.dialog.kind, DialogKind::Prompt { .. }) {
                            ui.add_space(8.0);
                            let field = ui.add(
                                egui::TextEdit::singleline(&mut self.text)
                                    .desired_width(f32::INFINITY),
                            );
                            if std::mem::take(&mut self.focus_pending) {
                                field.request_focus();
                            }
                        }
                        if self.dialog.repeated {
                            ui.add_space(8.0);
                            ui.checkbox(
                                &mut self.block_next,
                                "Block further messages from this page",
                            );
                        }
                        ui.add_space(12.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            accepted |= ui.button("OK").clicked();
                            if self.dialog.kind != DialogKind::Alert {
                                cancelled |= ui.button("Cancel").clicked();
                            }
                        });
                    });
            });

        let answer = if cancelled {
            DialogAnswer::Cancelled
        } else if accepted {
            DialogAnswer::Accepted(std::mem::take(&mut self.text))
        } else {
            return None;
        };
        Some(DialogOutcome {
            answer,
            block_next: self.block_next,
        })
    }
}
