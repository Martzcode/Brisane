//! Files being saved, listed in a corner of the page.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;

use crate::downloads::{Download, Downloads};

/// How long a file stays listed once it is saved.
const FINISHED_DURATION: Duration = Duration::from_secs(12);
const REFRESH_INTERVAL: Duration = Duration::from_millis(100);
const WIDTH: f32 = 260.0;
const MAX_LISTED: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadAction {
    /// Cancel it, or stop listing it.
    Remove(usize),
    /// Show the file in its folder.
    Show(PathBuf),
}

/// Also returns the area it covers.
pub fn show(
    ctx: &egui::Context,
    page: egui::Rect,
    downloads: &mut Downloads,
) -> (egui::Rect, Option<DownloadAction>) {
    downloads.forget_older_than(FINISHED_DURATION);
    let count = downloads.iter().count();
    if count == 0 {
        return (egui::Rect::NOTHING, None);
    }
    let mut action = None;
    let area = egui::Area::new(egui::Id::unique("downloads"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(page.right_bottom() + egui::vec2(-8.0, -8.0))
        .constrain_to(page)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(WIDTH.min((page.width() - 40.0).max(80.0)));
                let first = count.saturating_sub(MAX_LISTED);
                for (index, download) in downloads.iter().enumerate().skip(first) {
                    if index > first {
                        ui.separator();
                    }
                    action = row(ui, index, download).or(action.take());
                }
            });
        });
    ctx.request_repaint_after(REFRESH_INTERVAL);
    (area.response.rect, action)
}

fn row(ui: &mut egui::Ui, index: usize, download: &Download) -> Option<DownloadAction> {
    let mut action = None;
    let outcome = download.outcome().map(|outcome| outcome.result);
    ui.add(egui::Label::new(egui::RichText::new(&download.name).strong()).truncate());
    if outcome.is_none()
        && let Some(size) = download.size.filter(|size| *size > 0)
    {
        let progress = download.received() as f32 / size as f32;
        ui.add(egui::ProgressBar::new(progress).desired_height(4.0));
    }
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if outcome.is_some() { "Close" } else { "Cancel" };
            if ui.button(label).clicked() {
                action = Some(DownloadAction::Remove(index));
            }
            if let Some(Ok(path)) = &outcome
                && ui.button("Show").clicked()
            {
                action = Some(DownloadAction::Show(path.clone()));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let status = match &outcome {
                    None => progress_text(download.received(), download.size),
                    Some(Ok(path)) => {
                        let folder = path.parent().unwrap_or(path);
                        format!("Saved to {}", folder.display())
                    }
                    Some(Err(error)) => format!("Failed: {error}"),
                };
                ui.add(egui::Label::new(egui::RichText::new(status).small()).truncate());
            });
        });
    });
    action
}

fn progress_text(received: u64, size: Option<u64>) -> String {
    match size {
        Some(size) => format!("{} of {}", readable_size(received), readable_size(size)),
        None => readable_size(received),
    }
}

fn readable_size(size: u64) -> String {
    let mut value = size as f64;
    for unit in ["B", "kB", "MB"] {
        if value < 1000.0 {
            let decimals = usize::from(unit == "MB");
            return format!("{value:.decimals$} {unit}");
        }
        value /= 1000.0;
    }
    format!("{value:.2} GB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_readable() {
        for (size, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (45_300, "45 kB"),
            (12_340_000, "12.3 MB"),
            (3_456_000_000, "3.46 GB"),
        ] {
            assert_eq!(readable_size(size), expected);
        }
        assert_eq!(progress_text(1000, Some(2000)), "1 kB of 2 kB");
        assert_eq!(progress_text(1000, None), "1 kB");
    }
}
