//! egui implementation of [`BrowserUi`]. This is the only place that uses egui types.

use std::time::Duration;

use eframe::egui;

use super::{BrowserUi, UiError, normalize_address};
use crate::engine::WebEngine;

const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// [`BrowserUi`] backed by egui, running in a native window.
#[derive(Default)]
pub struct EguiUi;

impl BrowserUi for EguiUi {
    fn run(self: Box<Self>, engine: Box<dyn WebEngine>) -> Result<(), UiError> {
        eframe::run_native(
            "Brisane",
            eframe::NativeOptions::default(),
            Box::new(move |_cc| Ok(Box::new(BrowserApp::new(engine)))),
        )
        .map_err(|e| UiError(e.to_string()))
    }
}

struct BrowserApp {
    engine: Box<dyn WebEngine>,
    address: String,
    error: Option<String>,
    texture: Option<egui::TextureHandle>,
    viewport_size: (u32, u32),
}

impl BrowserApp {
    fn new(engine: Box<dyn WebEngine>) -> Self {
        Self {
            engine,
            address: String::new(),
            error: None,
            texture: None,
            viewport_size: (0, 0),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let state = self.engine.state();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(state.can_go_back, egui::Button::new("⬅"))
                .clicked()
            {
                self.engine.go_back();
            }
            if ui
                .add_enabled(state.can_go_forward, egui::Button::new("➡"))
                .clicked()
            {
                self.engine.go_forward();
            }
            if ui.button("⟳").clicked() {
                self.engine.reload();
            }

            let response = ui.add_sized(
                [ui.available_width(), 24.0],
                egui::TextEdit::singleline(&mut self.address).hint_text("Enter an address"),
            );
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let url = normalize_address(&self.address);
                self.error = self.engine.load_url(&url).err().map(|e| e.to_string());
            } else if !response.has_focus()
                && let Some(url) = state.url
            {
                self.address = url;
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    fn page(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        let scale = ui.ctx().pixels_per_point();
        let size = (
            (available.x * scale).round().max(1.0) as u32,
            (available.y * scale).round().max(1.0) as u32,
        );
        if size != self.viewport_size {
            self.viewport_size = size;
            self.engine.resize(size.0, size.1);
        }

        self.engine.request_frame();
        if let Some(frame) = self.engine.take_frame() {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [frame.width as usize, frame.height as usize],
                &frame.rgba,
            );
            match &mut self.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ui.ctx().load_texture(
                        "page",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }
        if let Some(texture) = &self.texture {
            ui.add(egui::Image::new(texture).fit_to_exact_size(available));
        }
    }
}

impl eframe::App for BrowserApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.engine.poll();
        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.page(ui));
        ui.ctx().request_repaint_after(FRAME_INTERVAL);
    }
}
