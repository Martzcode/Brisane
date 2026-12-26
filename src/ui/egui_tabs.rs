//! Tab strip and its keyboard shortcuts.

use eframe::egui;

use crate::engine::{Tab, TabId};

pub(super) const HEIGHT: f32 = 30.0;
const MAX_WIDTH: f32 = 180.0;
const MIN_WIDTH: f32 = 60.0;
const CLOSE_WIDTH: f32 = 20.0;
const NEW_TAB_WIDTH: f32 = 40.0;
const SPINNER_WIDTH: f32 = 16.0;
const SPINNER_DOTS: usize = 8;
/// Slow on purpose: redrawing the interface takes time away from the page being loaded.
const SPINNER_STEP: f64 = 0.1;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TabAction {
    Select(TabId),
    Close(TabId),
    Open,
}

/// Draws the tabs. `reveal` scrolls to the active one, for when it just changed.
pub(super) fn show(
    ui: &mut egui::Ui,
    tabs: &[Tab],
    active: TabId,
    reveal: bool,
) -> Option<TabAction> {
    let mut action = None;
    let share = (ui.available_width() - NEW_TAB_WIDTH) / tabs.len().max(1) as f32;
    let width = (share - SPINNER_WIDTH - CLOSE_WIDTH - 3.0 * ui.spacing().item_spacing.x)
        .clamp(MIN_WIDTH, MAX_WIDTH);
    egui::ScrollArea::horizontal()
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for tab in tabs {
                    ui.push_id(tab.id.0, |ui| {
                        let is_active = tab.id == active;
                        spinner(ui, tab.loading);
                        let label = ui.add_sized(
                            [width, ui.spacing().interact_size.y],
                            egui::Button::selectable(is_active, label(tab)).truncate(),
                        );
                        if is_active && reveal {
                            label.scroll_to_me(None);
                        }
                        if label.clicked() {
                            action = Some(TabAction::Select(tab.id));
                        }
                        let close = ui.add_sized(
                            [CLOSE_WIDTH, ui.spacing().interact_size.y],
                            egui::Button::new("×").frame(false),
                        );
                        if close.clicked() || label.middle_clicked() {
                            action = Some(TabAction::Close(tab.id));
                        }
                    });
                }
                if ui.button("+").clicked() {
                    action = Some(TabAction::Open);
                }
            });
        });
    action
}

/// Turning dots while a page loads. Takes the same room when it is done, so that tabs do not move.
fn spinner(ui: &mut egui::Ui, loading: bool) {
    let size = egui::vec2(SPINNER_WIDTH, ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    if !loading {
        return;
    }
    let step = (ui.input(|i| i.time) / SPINNER_STEP) as usize;
    let color = ui.visuals().strong_text_color();
    for dot in 0..SPINNER_DOTS {
        let angle = std::f32::consts::TAU * dot as f32 / SPINNER_DOTS as f32;
        let position = rect.center() + 5.0 * egui::Vec2::angled(angle);
        // The brightest dot leads, the ones behind it fade out.
        let age = (step + SPINNER_DOTS - dot) % SPINNER_DOTS;
        let opacity = 1.0 - age as f32 / SPINNER_DOTS as f32;
        ui.painter()
            .circle_filled(position, 1.3, color.gamma_multiply(opacity));
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(SPINNER_STEP));
    response.on_hover_text("Loading");
}

fn label(tab: &Tab) -> &str {
    let title = tab
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty());
    let url = tab.url.as_deref().filter(|url| *url != "about:blank");
    title.or(url).unwrap_or("New tab")
}

/// Consumes the tab shortcuts, so that the page does not receive them.
pub(super) fn shortcut(ctx: &egui::Context, tabs: &[Tab], active: TabId) -> Option<TabAction> {
    let index = tabs.iter().position(|tab| tab.id == active)?;
    let count = tabs.len();
    // Shift has to be checked first: egui ignores extra Shift keys when matching.
    let back = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    ctx.input_mut(|input| {
        if input.consume_key(egui::Modifiers::COMMAND, egui::Key::T) {
            Some(TabAction::Open)
        } else if input.consume_key(egui::Modifiers::COMMAND, egui::Key::W) {
            Some(TabAction::Close(active))
        } else if input.consume_key(back, egui::Key::Tab) {
            Some(TabAction::Select(tabs[(index + count - 1) % count].id))
        } else if input.consume_key(egui::Modifiers::CTRL, egui::Key::Tab) {
            Some(TabAction::Select(tabs[(index + 1) % count].id))
        } else {
            None
        }
    })
}
