//! Settings panel, drawn over the page.

use std::path::Path;

use eframe::egui;

use crate::address;
use crate::search::SearchEngine;
use crate::settings::{NORMAL_ZOOM, Settings, Theme, next_zoom};

const WIDTH: f32 = 300.0;

pub(super) struct PanelOutcome {
    pub open: bool,
    pub clear_cache: bool,
    pub clear_cookies: bool,
    pub clear_history: bool,
}

/// Lets the user change `settings`. `downloads` is the directory used when none is chosen.
pub(super) fn show(
    ctx: &egui::Context,
    page: egui::Rect,
    settings: &mut Settings,
    downloads: Option<&Path>,
    can_keep_cookies: bool,
) -> PanelOutcome {
    let mut clear_cookies = false;
    let mut clear_history = false;
    let mut clear_cache = false;
    let area = egui::Area::new(egui::Id::unique("settings"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(page.right_top() + egui::vec2(-8.0, 4.0))
        .constrain_to(page)
        .default_height(page.height())
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.set_width(WIDTH.min(page.width()));
                    egui::ScrollArea::vertical()
                        .max_height((page.height() - 48.0).max(60.0))
                        .show(ui, |ui| {
                            ui.heading("Settings");
                            search_engine(ui, settings);
                            start_page(ui, settings);
                            theme(ui, settings);
                            zoom(ui, settings);
                            downloads_directory(ui, settings, downloads);
                            title(ui, "Privacy");
                            if can_keep_cookies {
                                ui.checkbox(&mut settings.keep_cookies, "Stay signed in to sites")
                                    .on_hover_text(
                                        "Keeps the cookies, encrypted, after closing Brisane.",
                                    );
                            }
                            ui.checkbox(&mut settings.keep_history, "Remember visited pages")
                                .on_hover_text(
                                    "Used by the history and the address bar. Never leaves this \
                                     computer.",
                                );
                            ui.horizontal_wrapped(|ui| {
                                clear_history = ui
                                    .button("Clear history")
                                    .on_hover_text("Forgets the visited pages, not the favorites.")
                                    .clicked();
                                clear_cookies = ui
                                    .button("Clear cookies")
                                    .on_hover_text("Signs you out of most sites.")
                                    .clicked();
                                clear_cache = ui
                                    .button("Clear cached files")
                                    .on_hover_text("Sites will take longer to load the next time.")
                                    .clicked();
                            });
                        });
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
    PanelOutcome {
        open: !is_left,
        clear_cache,
        clear_cookies,
        clear_history,
    }
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(text).strong());
}

fn warning(ui: &mut egui::Ui, text: &str) {
    ui.colored_label(ui.visuals().error_fg_color, text);
}

fn search_engine(ui: &mut egui::Ui, settings: &mut Settings) {
    title(ui, "Search engine");
    ui.horizontal_wrapped(|ui| {
        for engine in SearchEngine::ALL {
            ui.radio_value(&mut settings.search_engine, engine, engine.name());
        }
    });
}

fn start_page(ui: &mut egui::Ui, settings: &mut Settings) {
    title(ui, "Start page");
    ui.add(
        egui::TextEdit::singleline(&mut settings.start_page)
            .hint_text("Blank page")
            .desired_width(f32::INFINITY),
    );
    let start_page = settings.start_page.trim();
    if !start_page.is_empty() && address::parse(start_page).is_none() {
        warning(ui, "This is not an address");
    }
}

fn theme(ui: &mut egui::Ui, settings: &mut Settings) {
    title(ui, "Theme");
    ui.horizontal(|ui| {
        for theme in Theme::ALL {
            ui.radio_value(&mut settings.theme, theme, theme.name());
        }
    });
}

fn zoom(ui: &mut egui::Ui, settings: &mut Settings) {
    title(ui, "Default zoom");
    ui.horizontal(|ui| {
        if ui.button("-").clicked() {
            settings.zoom = next_zoom(settings.zoom, false);
        }
        ui.label(format!("{}%", settings.zoom));
        if ui.button("+").clicked() {
            settings.zoom = next_zoom(settings.zoom, true);
        }
        if settings.zoom != NORMAL_ZOOM && ui.button("Reset").clicked() {
            settings.zoom = NORMAL_ZOOM;
        }
    });
}

fn downloads_directory(ui: &mut egui::Ui, settings: &mut Settings, default: Option<&Path>) {
    title(ui, "Save files to");
    let hint = default.map_or(String::new(), |path| path.display().to_string());
    ui.add(
        egui::TextEdit::singleline(&mut settings.downloads)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
    let directory = settings.downloads.trim();
    if !directory.is_empty() && !Path::new(directory).is_dir() {
        warning(ui, "This folder does not exist");
    }
}
