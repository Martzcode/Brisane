//! Settings panel, drawn over the page.

use eframe::egui;

use crate::search::SearchEngine;
use crate::settings::Settings;

const WIDTH: f32 = 240.0;

/// Returns false once the panel should be closed.
pub(super) fn show(ctx: &egui::Context, page: egui::Rect, settings: &mut Settings) -> bool {
    let area = egui::Area::new(egui::Id::unique("settings"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(page.right_top() + egui::vec2(-8.0, 4.0))
        .constrain_to(page)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.set_width(WIDTH.min(page.width()));
                    ui.heading("Settings");
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Search engine").strong());
                    for engine in SearchEngine::ALL {
                        ui.radio_value(&mut settings.search_engine, engine, engine.name());
                    }
                });
        });
    // Clicks on the toolbar do not count: its button closes the panel by itself.
    let is_left = ctx.input(|i| {
        i.key_pressed(egui::Key::Escape)
            || i.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { pos, pressed: true, .. }
                    if page.contains(*pos) && !area.response.rect.contains(*pos))
            })
    });
    !is_left
}
