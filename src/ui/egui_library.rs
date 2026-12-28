//! Panel of the favorites and history, drawn over the page.

use eframe::egui;

use super::egui_pages::{self, ROW_HEIGHT};
use crate::library::{self, Library, Page};

const WIDTH: f32 = 380.0;
const REMOVE_WIDTH: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Favorites,
    History,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LibraryAction {
    Open { url: String, new_tab: bool },
    RemoveFavorite(String),
    RemoveVisit(String),
    ClearHistory,
    Close,
}

struct Row {
    page: Page,
    /// Time of the last visit, for the history.
    last: Option<u64>,
}

pub(super) struct LibraryPanel {
    pub section: Section,
    search: String,
    focus_search: bool,
    rows: Vec<Row>,
    /// What `rows` was made from. Going through the whole history in each frame would be slow.
    shown: Option<(Section, String, u64)>,
}

impl LibraryPanel {
    pub fn new(section: Section) -> Self {
        Self {
            section,
            search: String::new(),
            focus_search: true,
            rows: Vec::new(),
            shown: None,
        }
    }

    fn update_rows(&mut self, library: &Library) {
        let wanted = (self.section, self.search.clone(), library.revision());
        if self.shown.as_ref() == Some(&wanted) {
            return;
        }
        self.rows = match self.section {
            Section::Favorites => library::search(library.favorites(), |page| page, &self.search)
                .into_iter()
                .map(|page| Row {
                    page: page.clone(),
                    last: None,
                })
                .collect(),
            Section::History => {
                library::search(library.history(), |visit| &visit.page, &self.search)
                    .into_iter()
                    .map(|visit| Row {
                        page: visit.page.clone(),
                        last: Some(visit.last),
                    })
                    .collect()
            }
        };
        self.shown = Some(wanted);
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        page: egui::Rect,
        library: &Library,
        history: HistoryState,
    ) -> Option<LibraryAction> {
        let mut action = None;
        let area = egui::Area::new(egui::Id::unique("library"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(page.right_top() + egui::vec2(-8.0, 4.0))
            .constrain_to(page)
            .default_height(page.height())
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH.min(page.width() - 40.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.section, Section::Favorites, "Favorites");
                            ui.selectable_value(&mut self.section, Section::History, "History");
                        });
                        let search = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("Search")
                                .desired_width(f32::INFINITY),
                        );
                        if std::mem::take(&mut self.focus_search) {
                            search.request_focus();
                        }
                        ui.add_space(4.0);
                        self.update_rows(library);
                        let height = (page.height() - 150.0).max(ROW_HEIGHT);
                        action = self.list(ui, height, history);
                        if self.section == Section::History && !library.history().is_empty() {
                            ui.add_space(4.0);
                            if ui.button("Clear history").clicked() {
                                action = Some(LibraryAction::ClearHistory);
                            }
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
        action.or(is_left.then_some(LibraryAction::Close))
    }

    fn list(&self, ui: &mut egui::Ui, height: f32, history: HistoryState) -> Option<LibraryAction> {
        if self.rows.is_empty() {
            ui.weak(match (self.section, history) {
                _ if !self.search.trim().is_empty() => "Nothing found",
                (Section::Favorites, _) => "Click the star to add the current page",
                (_, HistoryState::Private) => "Private windows have no history",
                (_, HistoryState::Off) => "The history is turned off in the settings",
                (_, HistoryState::On) => "No page visited yet",
            });
            return None;
        }
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            // Each list keeps its own position.
            .id_salt(self.section == Section::History)
            .max_height(height)
            .auto_shrink([false, true])
            .show_rows(ui, ROW_HEIGHT, self.rows.len(), |ui, range| {
                for row in &self.rows[range] {
                    ui.horizontal(|ui| {
                        let spacing = ui.spacing().item_spacing.x;
                        let width = ui.available_width() - REMOVE_WIDTH - spacing;
                        let detail = row.last.map(library::age).unwrap_or_default();
                        let response = egui_pages::row(ui, &row.page, &detail, false, width)
                            .on_hover_text(&row.page.url);
                        let new_tab = response.middle_clicked()
                            || (response.clicked() && ui.input(|i| i.modifiers.command));
                        if response.clicked() || new_tab {
                            action = Some(LibraryAction::Open {
                                url: row.page.url.clone(),
                                new_tab,
                            });
                        }
                        let remove = egui::Button::new("×").frame(false);
                        let remove = ui
                            .add_sized([REMOVE_WIDTH, ROW_HEIGHT], remove)
                            .on_hover_text("Remove");
                        if remove.clicked() {
                            let url = row.page.url.clone();
                            action = Some(match self.section {
                                Section::Favorites => LibraryAction::RemoveFavorite(url),
                                Section::History => LibraryAction::RemoveVisit(url),
                            });
                        }
                    });
                }
            });
        action
    }
}

/// Why the history may be empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryState {
    On,
    Off,
    Private,
}
