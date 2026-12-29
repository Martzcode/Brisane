//! egui implementation of [`BrowserUi`]. Only this module and its `egui_*` siblings use
//! egui types.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;

use super::egui_context_menu::{MenuOutcome, MenuPopup};
use super::egui_dialog::DialogBox;
use super::egui_downloads::{self, DownloadAction};
use super::egui_find::{FindAction, FindBar};
use super::egui_input::{InputTranslator, to_cursor_icon};
use super::egui_library::{HistoryState, LibraryAction, LibraryPanel, Section};
use super::egui_pages::{self, Suggestions};
use super::egui_select::{SelectOutcome, SelectPopup};
use super::egui_settings;
use super::egui_tabs::{self, TabAction};
use super::file_dialog;
use super::{BrowserUi, UiError};
use crate::downloads::Downloads;
use crate::engine::{
    ContextAction, EngineRequest, FileRequest, FindStep, PageState, Security, Tab, TabId, WebEngine,
};
use crate::library::Library;
use crate::search::SearchEngine;
use crate::settings::{Settings, SettingsStore, Theme, next_zoom};
use crate::{address, launch, storage};

/// The engine asks for a repaint when it needs one. This is only a safety net.
const IDLE_INTERVAL: Duration = Duration::from_millis(250);
/// Distance to scroll with a touchpad to change the zoom by one level.
const ZOOM_SCROLL: f32 = 50.0;
const SAVE_INTERVAL: Duration = Duration::from_secs(60);
const NOTICE_DURATION: Duration = Duration::from_secs(6);
/// Time given to the engine in each frame while a page loads. Leaves enough of the usual 16 ms to
/// draw the interface.
const LOADING_BUDGET: Duration = Duration::from_millis(8);

const BACK_ICON: &str = "←";
const FORWARD_ICON: &str = "→";
const RELOAD_ICON: &str = "↻";
const SETTINGS_ICON: &str = "≡";
const LIBRARY_ICON: &str = "◷";
/// Room for the buttons on the right of the address bar.
const BUTTON_WIDTH: f32 = 24.0;
const MAX_SUGGESTIONS: usize = 6;
/// Some pages never stop loading.
const VISIT_DELAY: Duration = Duration::from_secs(5);

/// The emoji fonts of egui are left out to keep the binary small, and among the remaining ones
/// only the monospace font has arrows.
fn icon_button(icon: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(icon).monospace())
}

/// [`BrowserUi`] backed by egui, running in a native window.
#[derive(Default)]
pub struct EguiUi {
    /// Tells the window apart from the others. The engine is the one keeping it private.
    pub private: bool,
    /// Passed on to the windows opened from this one.
    pub single_process: bool,
    pub settings: SettingsStore,
    pub library: Library,
}

impl BrowserUi for EguiUi {
    fn run(self: Box<Self>, engine: Box<dyn WebEngine>) -> Result<(), UiError> {
        eframe::run_native(
            if self.private {
                "Brisane (private)"
            } else {
                "Brisane"
            },
            eframe::NativeOptions::default(),
            Box::new(move |cc| {
                let ctx = cc.egui_ctx.clone();
                let mut engine = engine;
                engine.set_waker(Arc::new(move || ctx.request_repaint()));
                let mut app = BrowserApp::new(engine);
                app.private = self.private;
                app.single_process = self.single_process;
                app.settings = self.settings.load();
                app.store = self.settings;
                app.library = self.library;
                Ok(Box::new(app))
            }),
        )
        .map_err(|e| UiError(e.to_string()))
    }
}

/// Page of a tab, to tell when it goes to another one.
struct SeenPage {
    url: String,
    title: String,
    since: Instant,
    is_visited: bool,
}

struct BrowserApp {
    engine: Box<dyn WebEngine>,
    address: String,
    error: Option<String>,
    texture: Option<egui::TextureHandle>,
    viewport_size: (u32, u32),
    input: InputTranslator,
    focus_page: bool,
    /// The address bar just got the focus and its content is still to be selected.
    select_address: bool,
    select_popup: Option<SelectPopup>,
    menu_popup: Option<MenuPopup>,
    dialog: Option<DialogBox>,
    /// Tab the state above belongs to.
    tab: TabId,
    focus_address: bool,
    private: bool,
    single_process: bool,
    settings: Settings,
    store: SettingsStore,
    settings_open: bool,
    /// Settings already taken into account.
    applied: Option<Settings>,
    dark: Option<bool>,
    /// Distance scrolled with a touchpad since the last change of zoom.
    zoom_scroll: f32,
    saved: Instant,
    cookies_failed: bool,
    history_failed: bool,
    library: Library,
    library_panel: Option<LibraryPanel>,
    seen: HashMap<TabId, SeenPage>,
    suggestions: Option<Suggestions>,
    address_rect: egui::Rect,
    /// Where the suggestions were drawn in the last frame, over the page.
    suggestions_rect: egui::Rect,
    /// Default directory of the saved files.
    downloads: Option<PathBuf>,
    /// Bar to search in the page, with the address of this page.
    find_bar: Option<(FindBar, Option<String>)>,
    /// Kept for the next time.
    last_search: String,
    saving: Downloads,
    /// Where they were listed in the last frame, over the page.
    saving_rect: egui::Rect,
    show_file: fn(&Path) -> io::Result<()>,
    /// Window opened for a page that wants files.
    file_choice: Option<(Rc<FileRequest>, Receiver<file_dialog::Answer>)>,
    choose_files: file_dialog::Opener,
    open_window: fn(&launch::Options) -> io::Result<()>,
    /// Message about something that was just done, and when it appeared.
    notice: Option<(String, Instant)>,
    /// Asked by the user. A page can also want the whole screen for itself.
    fullscreen: bool,
    page_fullscreen: bool,
    /// What the window was last told.
    window_fullscreen: bool,
    /// Whether the tabs and the toolbar are displayed, and where they end.
    bars_shown: bool,
    bars_bottom: f32,
    address_focused: bool,
}

impl BrowserApp {
    fn new(engine: Box<dyn WebEngine>) -> Self {
        Self {
            tab: engine.active_tab(),
            focus_address: false,
            private: false,
            single_process: false,
            settings: Settings::default(),
            store: SettingsStore::default(),
            settings_open: false,
            applied: None,
            dark: None,
            zoom_scroll: 0.0,
            saved: Instant::now(),
            cookies_failed: false,
            history_failed: false,
            library: Library::default(),
            library_panel: None,
            seen: HashMap::new(),
            suggestions: None,
            address_rect: egui::Rect::NOTHING,
            suggestions_rect: egui::Rect::NOTHING,
            downloads: storage::downloads_dir(),
            find_bar: None,
            last_search: String::new(),
            saving: Downloads::default(),
            saving_rect: egui::Rect::NOTHING,
            show_file: launch::show_file,
            file_choice: None,
            choose_files: file_dialog::open,
            open_window: launch::open_window,
            notice: None,
            fullscreen: false,
            page_fullscreen: false,
            window_fullscreen: false,
            bars_shown: true,
            bars_bottom: 0.0,
            address_focused: false,
            engine,
            address: String::new(),
            error: None,
            texture: None,
            viewport_size: (0, 0),
            input: InputTranslator::default(),
            focus_page: false,
            select_address: false,
            select_popup: None,
            menu_popup: None,
            dialog: None,
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let state = self.engine.state();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(state.can_go_back, icon_button(BACK_ICON))
                .clicked()
            {
                self.engine.go_back();
            }
            if ui
                .add_enabled(state.can_go_forward, icon_button(FORWARD_ICON))
                .clicked()
            {
                self.engine.go_forward();
            }
            if ui.add(icon_button(RELOAD_ICON)).clicked() {
                self.engine.reload();
            }

            if self.private {
                ui.label(egui::RichText::new("Private").strong())
                    .on_hover_text("Nothing from this window is kept once it is closed.");
            }
            security_badge(ui, state.security);

            let hint = format!(
                "Search with {} or enter an address",
                self.settings.search_engine.name()
            );
            let buttons = 3.0 * (BUTTON_WIDTH + ui.spacing().item_spacing.x);
            let address_width = (ui.available_width() - buttons).max(40.0);
            let mut chosen = None;
            if let Some(suggestions) = &mut self.suggestions {
                suggestions.handle_keys(ui.ctx());
                chosen = suggestions.pressed(ui.ctx()).map(str::to_owned);
            }
            let response = ui.add_sized(
                [address_width, 24.0],
                egui::TextEdit::singleline(&mut self.address).hint_text(hint),
            );
            self.address_rect = response.rect;
            self.address_focused = response.has_focus() || self.focus_address;
            if std::mem::take(&mut self.focus_address) {
                response.request_focus();
            }
            self.select_address_on_focus(ui, &response);
            let is_validated =
                response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if is_validated && let Some(suggestions) = &self.suggestions {
                chosen = suggestions.highlighted().map(str::to_owned);
            }
            if chosen.is_none() && is_validated && !self.address.trim().is_empty() {
                let engine = self.engine_choice();
                chosen = Some(address::resolve(&self.address, engine));
            }
            if let Some(url) = chosen {
                response.surrender_focus();
                self.suggestions = None;
                self.error = self.engine.load_url(&url).err().map(|e| e.to_string());
                // Let the user correct a mistake instead of typing everything again.
                self.focus_page = self.error.is_none();
                self.focus_address = self.error.is_some();
            } else if !response.has_focus() {
                self.suggestions = None;
                self.error = None;
                if let Some(url) = state.url.clone() {
                    self.address = displayed_address(url);
                }
            } else if response.changed() {
                let pages = self.library.suggest(&self.address, MAX_SUGGESTIONS);
                self.suggestions = Suggestions::new(pages);
            }

            self.star(ui, &state);
            let button = icon_button(LIBRARY_ICON).selected(self.library_panel.is_some());
            let button = ui.add(button).on_hover_text("Favorites and history");
            if button.clicked() {
                self.toggle_library(Section::Favorites);
            }
            let button = icon_button(SETTINGS_ICON).selected(self.settings_open);
            let button = ui.add(button).on_hover_text("Settings");
            if button.clicked() {
                self.settings_open = !self.settings_open;
                self.close_find_bar();
                self.library_panel = None;
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    fn star(&mut self, ui: &mut egui::Ui, state: &PageState) {
        let url = state.url.as_deref().unwrap_or_default();
        let is_favorite = self.library.is_favorite(url);
        let button = egui_pages::star_button(ui, is_favorite, Library::is_page(url));
        let button = button.on_hover_text(if is_favorite {
            "Remove from favorites"
        } else {
            "Add to favorites"
        });
        if button.clicked() {
            if is_favorite {
                self.remove_favorite(url);
            } else {
                self.add_favorite(state);
            }
        }
    }

    fn add_favorite(&mut self, state: &PageState) {
        let url = state.url.as_deref().unwrap_or_default();
        if !Library::is_page(url) {
            return;
        }
        let title = state.title.as_deref().unwrap_or_default();
        let message = match self.library.add_favorite(url, title) {
            Ok(()) => "Added to favorites".to_owned(),
            Err(error) => format!("Could not save the favorites: {error}"),
        };
        self.notify(message);
    }

    fn remove_favorite(&mut self, url: &str) {
        let message = match self.library.remove_favorite(url) {
            Ok(()) => "Removed from favorites".to_owned(),
            Err(error) => format!("Could not save the favorites: {error}"),
        };
        self.notify(message);
    }

    fn clear_history(&mut self) {
        let message = match self.library.clear_history() {
            Ok(()) => "History cleared".to_owned(),
            Err(error) => format!("Could not clear the history: {error}"),
        };
        self.notify(message);
    }

    /// Opens the panel, moves it to another section, or closes it if it is already there.
    fn toggle_library(&mut self, section: Section) {
        self.close_find_bar();
        self.settings_open = false;
        match &mut self.library_panel {
            Some(panel) if panel.section != section => panel.section = section,
            Some(_) => {
                self.library_panel = None;
                self.focus_page = true;
            }
            None => {
                self.library.reload_favorites();
                self.save_history();
                self.library_panel = Some(LibraryPanel::new(section));
            }
        }
    }

    fn show_library(&mut self, ctx: &egui::Context, page: egui::Rect) {
        let Some(panel) = &mut self.library_panel else {
            return;
        };
        let history = if self.private {
            HistoryState::Private
        } else if self.settings.keep_history {
            HistoryState::On
        } else {
            HistoryState::Off
        };
        match panel.show(ctx, page, &self.library, history) {
            None => {}
            Some(LibraryAction::Close) => {
                self.library_panel = None;
                self.focus_page = true;
            }
            Some(LibraryAction::Open { url, new_tab }) => {
                if new_tab {
                    self.engine.open_tab();
                }
                if let Err(error) = self.engine.load_url(&url) {
                    self.notify(error.to_string());
                }
                self.library_panel = None;
                self.focus_page = true;
            }
            Some(LibraryAction::RemoveFavorite(url)) => self.remove_favorite(&url),
            Some(LibraryAction::RemoveVisit(url)) => {
                self.library.remove_visit(&url);
                self.save_history();
            }
            Some(LibraryAction::ClearHistory) => self.clear_history(),
        }
    }

    /// Adds the pages that were just opened to the history, whatever tab they are in.
    fn record_visits(&mut self, tabs: &[Tab]) {
        self.seen
            .retain(|id, _| tabs.iter().any(|tab| tab.id == *id));
        let is_kept = self.settings.keep_history && !self.private;
        for tab in tabs {
            let url = tab.url.as_deref().unwrap_or_default();
            let title = tab.title.as_deref().unwrap_or_default();
            if self.seen.get(&tab.id).is_none_or(|seen| seen.url != url) {
                let page = SeenPage {
                    url: url.to_owned(),
                    title: String::new(),
                    since: Instant::now(),
                    is_visited: false,
                };
                self.seen.insert(tab.id, page);
            }
            let Some(seen) = self.seen.get_mut(&tab.id) else {
                continue;
            };
            // Until then, it may only lead to another page, and have the title of the last one.
            let is_ready = !tab.loading || seen.since.elapsed() >= VISIT_DELAY;
            if !is_ready || (seen.is_visited && seen.title == title) {
                continue;
            }
            let is_new = !std::mem::replace(&mut seen.is_visited, true);
            title.clone_into(&mut seen.title);
            if is_kept && is_new {
                self.library.record_visit(url, title);
            } else if is_kept {
                self.library.update_title(url, title);
            }
        }
    }

    /// Selects the whole address when the bar gets the focus, so that typing replaces it.
    fn select_address_on_focus(&mut self, ui: &egui::Ui, response: &egui::Response) {
        if response.gained_focus() {
            self.select_address = true;
        }
        // The text field moves its cursor while the button is down: wait for the release, and
        // leave the selection alone if the user is making their own by dragging.
        if response.dragged() && response.drag_delta() != egui::Vec2::ZERO {
            self.select_address = false;
        }
        if self.select_address && !response.is_pointer_button_down_on() {
            self.select_address = false;
            let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::select_all_str(
                    &self.address,
                )));
            state.store(ui.ctx(), response.id);
        }
    }

    fn launch(&mut self, private: bool, url: Option<String>) {
        let options = launch::Options {
            private,
            single_process: self.single_process,
            url,
        };
        if let Err(error) = (self.open_window)(&options) {
            self.notify(format!("Could not open a window: {error}"));
        }
    }

    /// Read again each time, as it can be changed from another window.
    fn engine_choice(&mut self) -> SearchEngine {
        if self.store.directory.is_some() {
            self.settings = self.store.load();
        }
        self.settings.search_engine
    }

    /// Makes the settings effective when they change, whatever window it was from.
    fn apply_settings(&mut self, ctx: &egui::Context) {
        let applied = self.applied.replace(self.settings.clone());
        let is_new = |changed: fn(&Settings, &Settings) -> bool| {
            applied
                .as_ref()
                .is_none_or(|applied| changed(applied, &self.settings))
        };
        if applied.is_none() {
            // Zooming applies to the page only, not to the whole interface.
            ctx.options_mut(|options| options.zoom_with_keyboard = false);
        }
        if is_new(|old, new| old.theme != new.theme) {
            ctx.set_theme(match self.settings.theme {
                Theme::System => egui::ThemePreference::System,
                Theme::Light => egui::ThemePreference::Light,
                Theme::Dark => egui::ThemePreference::Dark,
            });
        }
        if is_new(|old, new| old.zoom != new.zoom) {
            self.engine
                .set_default_zoom(f32::from(self.settings.zoom) / 100.0);
        }
        if is_new(|old, new| old.keep_cookies != new.keep_cookies) {
            self.keep_cookies();
        }
        // The one of the system can change at any time.
        let dark = ctx.theme() == egui::Theme::Dark;
        if self.dark.replace(dark) != Some(dark) {
            self.engine.set_dark(dark);
        }
    }

    /// Now and then, in case Brisane does not end normally.
    fn save_regularly(&mut self) {
        if self.saved.elapsed() >= SAVE_INTERVAL {
            // Another window may have been told to stop keeping them.
            self.engine_choice();
            self.keep_cookies();
            self.save_history();
            self.library.reload_favorites();
            self.saved = Instant::now();
        }
    }

    fn save_history(&mut self) {
        // Once is enough: it would fail again each time.
        if let Err(error) = self.library.save_history()
            && !std::mem::replace(&mut self.history_failed, true)
        {
            self.notify(format!("Could not save the history: {error}"));
        }
    }

    fn keep_cookies(&mut self) {
        let result = self.engine.keep_cookies(self.settings.keep_cookies);
        // Once is enough: it would fail again each time.
        if let Err(error) = result
            && !std::mem::replace(&mut self.cookies_failed, true)
        {
            self.notify(format!("Could not save the cookies: {error}"));
        }
    }

    fn save_directory(&self) -> Option<PathBuf> {
        let chosen = PathBuf::from(self.settings.downloads.trim());
        if chosen.is_absolute() {
            Some(chosen)
        } else {
            self.downloads.clone()
        }
    }

    /// `larger` is `None` to go back to the default zoom.
    fn change_zoom(&mut self, larger: Option<bool>) {
        let current = (self.engine.zoom() * 100.0).round() as u16;
        let zoom = match larger {
            Some(larger) => next_zoom(current, larger),
            None => self.settings.zoom,
        };
        self.engine.set_zoom(f32::from(zoom) / 100.0);
        self.notify(format!("Zoom: {zoom}%"));
    }

    fn show_settings(&mut self, ctx: &egui::Context, page: egui::Rect) {
        if !self.settings_open {
            return;
        }
        let mut settings = self.settings.clone();
        let default = self.downloads.as_deref();
        let outcome = egui_settings::show(
            ctx,
            page,
            &mut settings,
            default,
            self.engine.can_keep_cookies(),
        );
        self.settings_open = outcome.open;
        if outcome.clear_cache {
            self.engine.clear_cache();
            self.notify("Cached files cleared".to_owned());
        }
        if outcome.clear_cookies {
            let message = match self.engine.clear_cookies() {
                Ok(()) => "Cookies cleared".to_owned(),
                Err(error) => format!("Could not clear the cookies: {error}"),
            };
            self.notify(message);
        }
        if outcome.clear_history {
            self.clear_history();
        }
        if settings != self.settings {
            self.settings = settings;
            if let Err(error) = self.store.save(&self.settings) {
                self.notify(format!("Could not save the settings: {error}"));
            }
        }
    }

    fn notify(&mut self, message: String) {
        self.notice = Some((message, Instant::now()));
    }

    fn handle_requests(&mut self, ctx: &egui::Context) {
        while let Some(request) = self.engine.take_request() {
            match request {
                EngineRequest::OpenWindow { url, private } => self.launch(private, Some(url)),
                EngineRequest::Save {
                    name,
                    size,
                    content,
                } => {
                    let (directory, ctx) = (self.save_directory(), ctx.clone());
                    let wake = move || ctx.request_repaint();
                    self.saving.start(directory, &name, size, content.0, wake);
                }
                EngineRequest::CopyImage(image) => {
                    ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied(
                        [image.width as usize, image.height as usize],
                        &image.rgba,
                    ));
                    self.notify("Image copied".to_owned());
                }
                EngineRequest::Search(text) => {
                    let url = self.engine_choice().url(&text);
                    self.engine.open_tab();
                    if let Err(error) = self.engine.load_url(url.as_str()) {
                        self.notify(error.to_string());
                    }
                }
                EngineRequest::Report(message) => self.notify(message),
            }
        }
    }

    fn open_find_bar(&mut self) {
        self.settings_open = false;
        self.library_panel = None;
        let address = self.engine.state().url;
        let last_search = &self.last_search;
        let (bar, _) = self
            .find_bar
            .get_or_insert_with(|| (FindBar::new(last_search.clone()), address));
        bar.focus();
    }

    fn close_find_bar(&mut self) {
        if let Some((bar, _)) = self.find_bar.take() {
            self.last_search = bar.text;
            self.engine.stop_finding();
        }
    }

    /// Goes to another match, even when the bar is closed.
    fn find_again(&mut self, step: FindStep) {
        if self.find_bar.is_none() {
            self.open_find_bar();
        }
        if let Some((bar, _)) = &self.find_bar
            && !bar.text.trim().is_empty()
        {
            self.engine.find(&bar.text, step);
        }
    }

    fn show_find_bar(&mut self, ctx: &egui::Context, page: egui::Rect) {
        // The results are the ones of a single page. Going to a part of it changes nothing.
        let without_fragment = |url: &Option<String>| {
            let url = url.as_deref().unwrap_or_default();
            url.split('#').next().unwrap_or_default().to_owned()
        };
        let address = without_fragment(&self.engine.state().url);
        let result = self.engine.find_result();
        let Some((bar, searched)) = &mut self.find_bar else {
            return;
        };
        if without_fragment(searched) != address {
            return self.close_find_bar();
        }
        match bar.show(ctx, page, result) {
            None => {}
            Some(FindAction::Close) => {
                self.close_find_bar();
                self.focus_page = true;
            }
            Some(FindAction::Find(step)) if !bar.text.trim().is_empty() => {
                self.engine.find(&bar.text, step);
            }
            Some(FindAction::Find(_)) => self.engine.stop_finding(),
        }
    }

    fn show_downloads(&mut self, ctx: &egui::Context, page: egui::Rect) {
        let (rect, action) = egui_downloads::show(ctx, page, &mut self.saving);
        self.saving_rect = rect;
        match action {
            None => {}
            Some(DownloadAction::Remove(index)) => self.saving.remove(index),
            Some(DownloadAction::Show(path)) => {
                if let Err(error) = (self.show_file)(&path) {
                    self.notify(format!("Could not show the file: {error}"));
                }
            }
        }
    }

    /// Lets the user choose the files a page asks for.
    fn handle_file_request(&mut self, ctx: &egui::Context) {
        let request = self.engine.file_request();
        if let Some((asked, answer)) = &self.file_choice {
            let answer = match answer.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Ok(None),
                Ok(answer) => answer,
            };
            // The page may be gone, and must not get what was chosen for another one.
            let is_current = request.as_ref().is_some_and(|it| Rc::ptr_eq(it, asked));
            self.file_choice = None;
            if !is_current {
                return;
            }
            let files = answer.unwrap_or_else(|error| {
                self.notify(format!("Could not choose a file: {error}"));
                None
            });
            self.engine.answer_file_request(files);
        } else if let Some(request) = request {
            let ctx = ctx.clone();
            let answer = (self.choose_files)(&request, Box::new(move || ctx.request_repaint()));
            self.file_choice = Some((request, answer));
        }
    }

    /// Drawn over the page rather than above it, which would move its content.
    fn show_notice(&mut self, ctx: &egui::Context, page: egui::Rect) {
        let Some((message, since)) = &self.notice else {
            return;
        };
        let elapsed = since.elapsed();
        if elapsed > NOTICE_DURATION {
            self.notice = None;
            return;
        }
        // Hard to miss when a page takes the whole screen, as it could imitate another program.
        let (pivot, position) = if self.page_fullscreen {
            let position = page.center_top() + egui::vec2(0.0, 24.0);
            (egui::Align2::CENTER_TOP, position)
        } else {
            let position = page.left_bottom() + egui::vec2(8.0, -8.0);
            (egui::Align2::LEFT_BOTTOM, position)
        };
        egui::Area::new(egui::Id::unique("notice"))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(position)
            .constrain_to(page)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width((page.width() - 40.0).max(80.0));
                    ui.add(egui::Label::new(message).truncate());
                });
            });
        ctx.request_repaint_after(NOTICE_DURATION - elapsed);
    }

    /// Consumes the shortcuts, so that the page does not receive them.
    fn navigation_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        let (back, forward) = if cfg!(target_os = "macos") {
            (
                (Modifiers::COMMAND, Key::OpenBracket),
                (Modifiers::COMMAND, Key::CloseBracket),
            )
        } else {
            (
                (Modifiers::ALT, Key::ArrowLeft),
                (Modifiers::ALT, Key::ArrowRight),
            )
        };
        let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
        // Never left to the page, which could keep the user from leaving.
        if self.engine.is_fullscreen() && pressed(Modifiers::NONE, Key::Escape) {
            self.engine.exit_fullscreen();
        }
        if pressed(Modifiers::NONE, Key::F11) {
            self.fullscreen = !self.window_fullscreen;
            self.engine.exit_fullscreen();
        }
        // Those with Shift come first: egui ignores extra Shift keys when matching.
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        // Same as the other browsers.
        for (modifiers, key, section) in [
            (shift, Key::O, Section::Favorites),
            (Modifiers::COMMAND, Key::H, Section::History),
        ] {
            if pressed(modifiers, key) {
                self.toggle_library(section);
            }
        }
        if pressed(Modifiers::COMMAND, Key::D) {
            self.add_favorite(&self.engine.state());
        }
        if pressed(Modifiers::COMMAND, Key::F) {
            self.open_find_bar();
        }
        for (modifiers, key, step) in [
            (shift, Key::G, FindStep::Previous),
            (Modifiers::COMMAND, Key::G, FindStep::Next),
            (Modifiers::SHIFT, Key::F3, FindStep::Previous),
            (Modifiers::NONE, Key::F3, FindStep::Next),
        ] {
            if pressed(modifiers, key) {
                self.find_again(step);
            }
        }
        for (modifiers, private) in [(shift, true), (Modifiers::COMMAND, false)] {
            if pressed(modifiers, Key::N) {
                self.launch(private, None);
            }
        }
        for (key, larger) in [
            (Key::Plus, Some(true)),
            (Key::Equals, Some(true)),
            (Key::Minus, Some(false)),
            (Key::Num0, None),
        ] {
            if pressed(Modifiers::COMMAND, key) {
                self.change_zoom(larger);
            }
        }
        for (modifiers, key, action) in [
            (shift, Key::S, ContextAction::Screenshot),
            (Modifiers::COMMAND, Key::S, ContextAction::SavePage),
            (Modifiers::COMMAND, Key::U, ContextAction::ViewSource),
        ] {
            if pressed(modifiers, key) {
                self.engine.run_page_action(action);
            }
        }
        if pressed(back.0, back.1) {
            self.engine.go_back();
        }
        if pressed(forward.0, forward.1) {
            self.engine.go_forward();
        }
        if pressed(Modifiers::COMMAND, Key::R) || pressed(Modifiers::NONE, Key::F5) {
            self.engine.reload();
        }
    }

    /// Makes the window follow what the user and the page want, and hides the bars accordingly.
    fn update_fullscreen(&mut self, ctx: &egui::Context) {
        let by_page = self.engine.is_fullscreen();
        if by_page != self.page_fullscreen {
            self.page_fullscreen = by_page;
            self.notice = None;
            if by_page {
                let site = self.engine.state().url.and_then(|url| {
                    let url = url::Url::parse(&url).ok()?;
                    url.host_str().map(str::to_owned)
                });
                let site = site.unwrap_or_else(|| "This page".to_owned());
                let message = format!("Press Esc to leave full screen. Shown by {site}");
                self.notice = Some((message, Instant::now()));
                self.suggestions = None;
                self.address_focused = false;
                self.focus_page = true;
            }
        }
        let fullscreen = self.fullscreen || by_page;
        if fullscreen != self.window_fullscreen {
            self.window_fullscreen = fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
            if fullscreen && !by_page {
                let message = "Press F11 to leave full screen".to_owned();
                self.notice = Some((message, Instant::now()));
            }
        }
        // The bars come back when the pointer touches the top of the screen, but not for a page
        // that has it all.
        let limit = if self.bars_shown {
            self.bars_bottom
        } else {
            1.0
        };
        let (pointer, is_down) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_down()));
        let is_near = pointer.is_some_and(|pos| pos.y <= limit) && (self.bars_shown || !is_down);
        self.bars_shown =
            !fullscreen || !by_page && (is_near || self.address_focused || self.focus_address);
    }

    fn zoom_with_wheel(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());
        for event in events.iter().filter(|event| is_zoom(event)) {
            let egui::Event::MouseWheel { unit, delta, .. } = event else {
                continue;
            };
            // A wheel turns by steps, while a touchpad sends many small moves.
            self.zoom_scroll += match unit {
                egui::MouseWheelUnit::Point => delta.y,
                _ => delta.y.signum() * ZOOM_SCROLL,
            };
            if self.zoom_scroll.abs() >= ZOOM_SCROLL {
                self.change_zoom(Some(self.zoom_scroll > 0.0));
                self.zoom_scroll = 0.0;
            }
        }
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui) {
        let tabs = self.engine.tabs();
        self.record_visits(&tabs);
        let active = self.engine.active_tab();
        let shortcut = egui_tabs::shortcut(ui.ctx(), &tabs, active);
        let clicked = if self.bars_shown {
            egui::Panel::top("tabs")
                .exact_size(egui_tabs::HEIGHT)
                .show(ui, |ui| {
                    egui_tabs::show(ui, &tabs, active, active != self.tab)
                })
                .inner
        } else {
            None
        };
        match shortcut.or(clicked) {
            Some(TabAction::Open) => {
                self.engine.open_tab();
                self.focus_address = true;
            }
            Some(TabAction::Select(id)) => self.engine.select_tab(id),
            Some(TabAction::Close(id)) => self.engine.close_tab(id),
            None => {}
        }
        // Checked every frame rather than after an action, as pages can also open and close tabs.
        let active = self.engine.active_tab();
        if active != self.tab {
            self.tab = active;
            let url = self.engine.state().url.unwrap_or_default();
            self.address = displayed_address(url);
            self.error = None;
            self.suggestions = None;
            self.library_panel = None;
            self.select_popup = None;
            self.menu_popup = None;
            self.dialog = None;
            self.texture = None;
            self.focus_page = !self.focus_address;
            // The active tab changed after the strip was drawn.
            ui.ctx().request_repaint();
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        if self.engine.state().loading {
            self.engine.poll_until(Instant::now() + LOADING_BUDGET);
        } else {
            self.engine.poll();
        }
        self.handle_requests(ui.ctx());
        self.handle_file_request(ui.ctx());
        self.save_regularly();
        self.apply_settings(ui.ctx());
        self.navigation_shortcuts(ui.ctx());
        self.zoom_with_wheel(ui.ctx());
        self.update_fullscreen(ui.ctx());
        let screen = ui.available_rect_before_wrap();
        self.tab_strip(ui);
        if self.bars_shown {
            egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        }
        let page = ui.available_rect_before_wrap();
        self.bars_bottom = page.top();
        // In full screen, the bars push the page down without resizing it, as they do not stay.
        let page_size = if self.window_fullscreen {
            screen.size()
        } else {
            page.size()
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.page(ui, page_size));
        ui.ctx().request_repaint_after(IDLE_INTERVAL);
    }

    fn page(&mut self, ui: &mut egui::Ui, available: egui::Vec2) {
        let rect = ui.available_rect_before_wrap();
        let scale = ui.ctx().pixels_per_point();
        let size = (
            (available.x * scale).round().max(1.0) as u32,
            (available.y * scale).round().max(1.0) as u32,
        );
        if size != self.viewport_size {
            self.viewport_size = size;
            self.engine.resize(size.0, size.1);
        }

        // Visible while there is no page to draw: the window itself is black.
        ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
        self.engine.set_scale_factor(scale);
        self.forward_input(ui, rect, scale);

        self.engine.request_frame();
        if let Some(frame) = self.engine.take_frame() {
            // Pages are opaque: no need to convert the transparency of every pixel.
            let image = egui::ColorImage::from_rgba_premultiplied(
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
            // Drawn at its own size, not stretched, until the page has followed a resize.
            let area = egui::Rect::from_min_size(rect.min, texture.resolution_vec2() / scale);
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            ui.painter_at(rect)
                .image(texture.id(), area, uv, egui::Color32::WHITE);
        }
        if self.engine.state().crashed {
            self.texture = None;
            self.show_crash(ui, rect);
        }
        self.show_select_popup(ui.ctx(), rect, scale);
        self.show_context_menu(ui.ctx(), rect, scale);
        self.show_dialog(ui.ctx(), rect);
        self.show_settings(ui.ctx(), rect);
        self.show_library(ui.ctx(), rect);
        self.suggestions_rect = egui::Rect::NOTHING;
        if let Some(suggestions) = &mut self.suggestions {
            suggestions.show(ui.ctx(), self.address_rect);
            self.suggestions_rect = suggestions.rect();
        }
        self.show_find_bar(ui.ctx(), rect);
        self.show_downloads(ui.ctx(), rect);
        self.show_notice(ui.ctx(), rect);
    }

    fn show_dialog(&mut self, ctx: &egui::Context, page: egui::Rect) {
        let Some(dialog) = self.engine.dialog() else {
            self.dialog = None;
            return;
        };
        let current = match self.dialog.take() {
            Some(current) if current.is_for(&dialog) => current,
            _ => DialogBox::new(dialog),
        };
        if let Some(outcome) = self.dialog.insert(current).show(ctx, page) {
            self.engine
                .answer_dialog(outcome.answer, outcome.block_next);
            self.dialog = None;
            self.focus_page = true;
        }
    }

    /// Takes the place of a page that crashed.
    fn show_crash(&mut self, ui: &mut egui::Ui, page: egui::Rect) {
        let content = page.shrink2(egui::vec2(24.0, page.height() / 4.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            ui.vertical_centered(|ui| {
                ui.heading("This page crashed");
                ui.add_space(8.0);
                ui.label("Tabs showing other sites are not affected.");
                ui.add_space(16.0);
                if ui.button("Reload").clicked() {
                    self.engine.reload();
                }
            });
        });
    }

    fn show_context_menu(&mut self, ctx: &egui::Context, page: egui::Rect, scale: f32) {
        let Some(menu) = self.engine.context_menu() else {
            self.menu_popup = None;
            return;
        };
        let popup = match self.menu_popup.take() {
            Some(popup) if popup.is_for(&menu) => popup,
            _ => MenuPopup::new(menu, self.settings.search_engine),
        };
        match self.menu_popup.insert(popup).show(ctx, page, scale) {
            None => return,
            Some(MenuOutcome::Dismissed) => self.engine.close_context_menu(None),
            Some(MenuOutcome::Chosen(action)) => {
                self.engine.close_context_menu(Some(action));
            }
        }
        self.menu_popup = None;
    }

    fn show_select_popup(&mut self, ctx: &egui::Context, page: egui::Rect, scale: f32) {
        let Some(menu) = self.engine.select_menu() else {
            self.select_popup = None;
            return;
        };
        let popup = match self.select_popup.take() {
            Some(popup) if popup.is_for(&menu) => popup,
            _ => SelectPopup::new(menu),
        };
        match self.select_popup.insert(popup).show(ctx, page, scale) {
            None => return,
            Some(SelectOutcome::Dismissed) => self.engine.close_select_menu(None),
            Some(SelectOutcome::Chosen(ids)) => self.engine.close_select_menu(Some(ids)),
        }
        self.select_popup = None;
    }

    /// Makes the page area behave as a focusable widget and hands its input to the engine.
    fn forward_input(&mut self, ui: &mut egui::Ui, rect: egui::Rect, scale: f32) {
        let response = ui.interact(
            rect,
            ui.scope_id().with("page"),
            egui::Sense::click_and_drag(),
        );
        // Read before any focus change below, so that the Enter key that validated the address
        // bar is not also typed into the page.
        let had_focus = response.has_focus();
        // An open list or menu takes over the input. It is drawn over the page, so egui takes the
        // focus away from the page when an option is clicked. Keep it: Servo closes the list and
        // ignores the choice as soon as the element loses the focus.
        let panel_open = self.settings_open || self.library_panel.is_some();
        let list_open = self.select_popup.is_some() || self.menu_popup.is_some() || panel_open;
        // The panels have text fields: the page must not take the focus from them.
        let dialog_open = self.dialog.is_some() || panel_open;
        // The page is still there behind these, and must not notice them.
        let find_rect = self.find_bar.as_ref().map(|(bar, _)| bar.rect());
        let find_rect = find_rect.unwrap_or(egui::Rect::NOTHING);
        let covered = [self.suggestions_rect, self.saving_rect, find_rect];
        let is_covered = |pos: egui::Pos2| covered.iter().any(|area| area.contains(pos));
        let pressed_on_page = ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { pos, pressed, .. }
                    if rect.contains(*pos) && !is_covered(*pos) && (*pressed || list_open))
            })
        });
        if !dialog_open && (pressed_on_page || std::mem::take(&mut self.focus_page)) {
            response.request_focus();
        }
        // Tab, arrows and Escape belong to the page while it has the focus.
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });

        // Servo greys out what is selected when the page does not have the focus.
        let window_focused = ui.input(|i| i.focused);
        self.engine
            .set_focused((response.has_focus() || self.find_bar.is_some()) && window_focused);
        // The page still gets the release of what was pressed before the list appeared.
        let events = ui.input(|i| {
            let mut events = i.events.clone();
            events.retain(|event| !is_zoom(event));
            let pointer = i.pointer.latest_pos();
            events.retain(|event| {
                let is_over = |area: &egui::Rect| is_over(event, *area, pointer);
                is_release(event) || !covered.iter().any(is_over)
            });
            if list_open || dialog_open {
                events.retain(|event| {
                    let popup = self.menu_popup.as_ref();
                    is_release(event) || popup.is_some_and(|popup| popup.is_reopening(event))
                });
            }
            self.input
                .translate(&events, rect, scale, had_focus && window_focused)
        });
        for event in events {
            self.engine.send_input(event);
        }

        // The page has no say on the cursor outside of its own area, unless a drag started there.
        if response.hovered() || response.dragged() {
            ui.ctx()
                .set_cursor_icon(to_cursor_icon(self.engine.cursor()));
        }
    }
}

/// Only warns when something is wrong. A padlock would suggest that the site itself is honest,
/// which encryption says nothing about.
fn security_badge(ui: &mut egui::Ui, security: Security) {
    let (text, explanation) = match security {
        Security::Local | Security::Encrypted => return,
        Security::NotEncrypted => (
            "Not secure",
            "This connection is not encrypted. Others on the network can read or change what you \
             see and send, so do not enter passwords or card numbers.",
        ),
        Security::InvalidCertificate => (
            "Certificate not verified",
            "The identity of this site could not be verified. Someone may be impersonating it.",
        ),
    };
    let text = egui::RichText::new(text)
        .strong()
        .color(ui.visuals().error_fg_color);
    ui.label(text).on_hover_text(explanation);
}

/// A blank tab shows an empty address bar, ready to be filled.
fn displayed_address(url: String) -> String {
    if url == "about:blank" {
        String::new()
    } else {
        url
    }
}

/// Whether the event comes from the pointer while it is in `area`.
fn is_over(event: &egui::Event, area: egui::Rect, pointer: Option<egui::Pos2>) -> bool {
    match event {
        egui::Event::PointerMoved(position)
        | egui::Event::PointerButton { pos: position, .. }
        | egui::Event::Touch { pos: position, .. } => area.contains(*position),
        egui::Event::MouseWheel { .. } => pointer.is_some_and(|position| area.contains(position)),
        _ => false,
    }
}

/// Turning the wheel with Ctrl changes the zoom instead of scrolling.
fn is_zoom(event: &egui::Event) -> bool {
    matches!(event, egui::Event::MouseWheel { modifiers, .. } if modifiers.command)
}

fn is_release(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { pressed: false, .. }
            | egui::Event::PointerButton { pressed: false, .. }
            | egui::Event::ModifiersChanged(_)
            | egui::Event::PointerGone
    )
}

impl eframe::App for BrowserApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine_choice();
        self.keep_cookies();
        self.save_history();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::Read;

    use super::*;
    use crate::engine::{
        Content, ContextAction, ContextMenu, ContextMenuItem, Cursor, Dialog, DialogAnswer,
        DialogKind, EngineError, FindResult, Frame, InputEvent, Key, PageState, SelectItem,
        SelectMenu, SelectOption, Tab, Waker,
    };

    #[derive(Default)]
    struct Log {
        loaded: Vec<String>,
        focused: bool,
        /// Whether the page was ever told it lost the focus since this was last reset.
        lost_focus: bool,
        crashed: bool,
        security: Security,
        /// Page of every tab.
        url: Option<String>,
        title: Option<String>,
        /// Extra tabs, besides tab 0.
        tabs: Vec<u64>,
        active: u64,
        input: Vec<InputEvent>,
        select_menu: Option<Rc<SelectMenu>>,
        closed_with: Option<Option<Vec<usize>>>,
        menu: Option<Rc<ContextMenu>>,
        menu_choice: Option<Option<ContextAction>>,
        navigation: Vec<&'static str>,
        zoom: f32,
        dark: bool,
        cache_cleared: bool,
        cookies_kept: Vec<bool>,
        cookies_cleared: bool,
        actions: Vec<ContextAction>,
        requests: Vec<EngineRequest>,
        dialog: Option<Rc<Dialog>>,
        file_request: Option<Rc<FileRequest>>,
        files: Option<Option<Vec<PathBuf>>>,
        fullscreen: bool,
        searches: Vec<(String, FindStep)>,
        answer: Option<(DialogAnswer, bool)>,
        loading: bool,
    }

    impl Log {
        /// Keys pressed since the last call.
        fn take_pressed_keys(&mut self) -> Vec<Key> {
            std::mem::take(&mut self.input)
                .into_iter()
                .filter_map(|event| match event {
                    InputEvent::Key {
                        key, pressed: true, ..
                    } => Some(key),
                    _ => None,
                })
                .collect()
        }
    }

    /// Vertical position of the toolbar widgets.
    const TOOLBAR: f32 = egui_tabs::HEIGHT + 14.0;

    struct FakeEngine(Rc<RefCell<Log>>);

    impl WebEngine for FakeEngine {
        fn tabs(&self) -> Vec<Tab> {
            let tab = |id| Tab {
                id: TabId(id),
                url: self.0.borrow().url.clone(),
                title: Some(format!("tab {id}")),
                loading: self.0.borrow().loading,
            };
            let log = self.0.borrow();
            std::iter::once(0)
                .chain(log.tabs.iter().copied())
                .map(tab)
                .collect()
        }
        fn active_tab(&self) -> TabId {
            TabId(self.0.borrow().active)
        }
        fn open_tab(&mut self) {
            let mut log = self.0.borrow_mut();
            let id = log.tabs.len() as u64 + 1;
            log.tabs.push(id);
            log.active = id;
        }
        fn select_tab(&mut self, id: TabId) {
            self.0.borrow_mut().active = id.0;
        }
        fn close_tab(&mut self, id: TabId) {
            let mut log = self.0.borrow_mut();
            log.tabs.retain(|tab| *tab != id.0);
            log.active = 0;
        }
        fn load_url(&mut self, url: &str) -> Result<(), EngineError> {
            crate::engine::validate_url(url)?;
            self.0.borrow_mut().loaded.push(url.to_owned());
            Ok(())
        }
        fn reload(&mut self) {
            self.0.borrow_mut().navigation.push("reload");
        }
        fn go_back(&mut self) {
            self.0.borrow_mut().navigation.push("back");
        }
        fn go_forward(&mut self) {
            self.0.borrow_mut().navigation.push("forward");
        }
        fn resize(&mut self, _width: u32, _height: u32) {}
        fn set_scale_factor(&mut self, _scale: f32) {}
        fn zoom(&self) -> f32 {
            self.0.borrow().zoom
        }
        fn set_zoom(&mut self, zoom: f32) {
            self.0.borrow_mut().zoom = zoom;
        }
        fn set_default_zoom(&mut self, zoom: f32) {
            self.0.borrow_mut().zoom = zoom;
        }
        fn set_dark(&mut self, dark: bool) {
            self.0.borrow_mut().dark = dark;
        }
        fn clear_cache(&mut self) {
            self.0.borrow_mut().cache_cleared = true;
        }
        fn can_keep_cookies(&self) -> bool {
            true
        }
        fn keep_cookies(&mut self, keep: bool) -> Result<(), EngineError> {
            self.0.borrow_mut().cookies_kept.push(keep);
            Ok(())
        }
        fn clear_cookies(&mut self) -> Result<(), EngineError> {
            self.0.borrow_mut().cookies_cleared = true;
            Ok(())
        }
        fn set_focused(&mut self, focused: bool) {
            let mut log = self.0.borrow_mut();
            log.lost_focus |= log.focused && !focused;
            log.focused = focused;
        }
        fn send_input(&mut self, event: InputEvent) {
            self.0.borrow_mut().input.push(event);
        }
        fn poll(&mut self) {}
        fn poll_until(&mut self, _deadline: Instant) {}
        fn set_waker(&mut self, _waker: Waker) {}
        fn state(&self) -> PageState {
            PageState {
                security: self.0.borrow().security,
                crashed: self.0.borrow().crashed,
                url: self.0.borrow().url.clone(),
                title: self.0.borrow().title.clone(),
                ..PageState::default()
            }
        }
        fn cursor(&self) -> Cursor {
            Cursor::Pointer
        }
        fn select_menu(&self) -> Option<Rc<SelectMenu>> {
            self.0.borrow().select_menu.clone()
        }
        fn close_select_menu(&mut self, chosen: Option<Vec<usize>>) {
            let mut log = self.0.borrow_mut();
            log.select_menu = None;
            log.closed_with = Some(chosen);
        }
        fn context_menu(&self) -> Option<Rc<ContextMenu>> {
            self.0.borrow().menu.clone()
        }
        fn close_context_menu(&mut self, chosen: Option<ContextAction>) {
            let mut log = self.0.borrow_mut();
            log.menu = None;
            log.menu_choice = Some(chosen);
        }
        fn run_page_action(&mut self, action: ContextAction) {
            self.0.borrow_mut().actions.push(action);
        }
        fn take_request(&mut self) -> Option<EngineRequest> {
            self.0.borrow_mut().requests.pop()
        }
        fn dialog(&self) -> Option<Rc<Dialog>> {
            self.0.borrow().dialog.clone()
        }
        fn answer_dialog(&mut self, answer: DialogAnswer, block_next: bool) {
            let mut log = self.0.borrow_mut();
            log.dialog = None;
            log.answer = Some((answer, block_next));
        }
        fn file_request(&self) -> Option<Rc<FileRequest>> {
            self.0.borrow().file_request.clone()
        }
        fn answer_file_request(&mut self, files: Option<Vec<PathBuf>>) {
            let mut log = self.0.borrow_mut();
            log.file_request = None;
            log.files = Some(files);
        }
        fn find(&mut self, text: &str, step: FindStep) {
            self.0.borrow_mut().searches.push((text.to_owned(), step));
        }
        fn find_result(&self) -> Option<FindResult> {
            Some(FindResult {
                current: 2,
                total: 7,
            })
        }
        fn is_fullscreen(&self) -> bool {
            self.0.borrow().fullscreen
        }
        fn exit_fullscreen(&mut self) {
            self.0.borrow_mut().fullscreen = false;
        }
        fn stop_finding(&mut self) {
            self.0.borrow_mut().searches.clear();
        }
        fn request_frame(&mut self) {}
        fn take_frame(&mut self) -> Option<Frame> {
            None
        }
    }

    struct Harness {
        ctx: egui::Context,
        app: BrowserApp,
        log: Rc<RefCell<Log>>,
    }

    impl Harness {
        fn new() -> Self {
            let log = Rc::new(RefCell::new(Log::default()));
            let mut harness = Self {
                ctx: egui::Context::default(),
                app: BrowserApp::new(Box::new(FakeEngine(log.clone()))),
                log,
            };
            // Widgets only react to the pointer once they have been laid out.
            harness.frame(vec![]);
            harness
        }

        fn circles(&mut self) -> usize {
            let input = egui::RawInput::default();
            let mut output = self.ctx.run_ui(input, |ui| self.app.show(ui));
            output.textures_delta.clear();
            let is_circle =
                |shape: &&egui::epaint::ClippedShape| matches!(shape.shape, egui::Shape::Circle(_));
            output.shapes.iter().filter(is_circle).count()
        }

        /// Middle of the first piece of text containing `text`.
        fn position_of(&mut self, text: &str) -> egui::Pos2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| self.app.show(ui));
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(shape) if shape.galley.text().contains(text) => {
                        Some(shape.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("text on screen")
        }

        /// Middle of this text, once it is on screen.
        fn wait_for(&mut self, text: &str) -> egui::Pos2 {
            let start = Instant::now();
            while !self.text().contains(text) {
                assert!(start.elapsed() < Duration::from_secs(10), "no `{text}`");
                std::thread::sleep(Duration::from_millis(5));
            }
            self.position_of(text)
        }

        /// All the text currently on screen.
        fn text(&mut self) -> String {
            let input = egui::RawInput::default();
            let mut output = self.ctx.run_ui(input, |ui| self.app.show(ui));
            output.textures_delta.clear();
            let mut text = String::new();
            for clipped in output.shapes {
                if let egui::Shape::Text(shape) = clipped.shape {
                    text.push_str(shape.galley.text());
                    text.push('\n');
                }
            }
            text
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::CursorIcon {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| self.app.show(ui));
            output.textures_delta.clear();
            output.platform_output.cursor_icon
        }

        fn click(&mut self, x: f32, y: f32) {
            let pos = egui::pos2(x, y);
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        fn press(&mut self, key: egui::Key) {
            self.press_with(key, egui::Modifiers::NONE);
        }

        fn press_with(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }]);
            }
        }
    }

    #[test]
    fn f11_hides_the_bars_until_the_pointer_reaches_the_top() {
        let mut harness = Harness::new();
        harness.click(400.0, 300.0);
        let size = harness.app.viewport_size;
        harness.press(egui::Key::F11);
        assert!(harness.app.window_fullscreen && !harness.app.bars_shown);
        assert_eq!(harness.app.viewport_size, (800, 600));

        // The page keeps its size while the bars are there.
        harness.frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 0.0))]);
        assert!(harness.app.bars_shown);
        harness.frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 40.0))]);
        assert!(harness.app.bars_shown);
        assert_eq!(harness.app.viewport_size, (800, 600));
        harness.frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))]);
        assert!(!harness.app.bars_shown);

        // This one belongs to the page.
        harness.log.borrow_mut().input.clear();
        harness.press(egui::Key::Escape);
        assert!(harness.app.window_fullscreen);
        assert!(!harness.log.borrow().input.is_empty());

        harness.press(egui::Key::F11);
        assert!(!harness.app.window_fullscreen && harness.app.bars_shown);
        assert_eq!(harness.app.viewport_size, size);
        assert!(harness.log.borrow().input.iter().all(|event| {
            !matches!(
                event,
                InputEvent::Key {
                    key: crate::engine::Key::Function(11),
                    pressed: true,
                    ..
                }
            )
        }));
    }

    #[test]
    fn a_page_in_full_screen_can_always_be_left() {
        for key in [egui::Key::Escape, egui::Key::F11] {
            let mut harness = Harness::new();
            harness.click(400.0, 300.0);
            {
                let mut log = harness.log.borrow_mut();
                log.url = Some("https://video.example/watch".to_owned());
                log.fullscreen = true;
                log.input.clear();
            }
            harness.wait_for("Press Esc");
            let text = harness.text();
            assert!(text.contains("Press Esc"), "{text}");
            assert!(text.contains("video.example"), "{text}");
            assert!(harness.app.window_fullscreen);

            // Even there, the bars do not cover the page.
            harness.frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 0.0))]);
            assert!(!harness.app.bars_shown);

            harness.press(key);
            assert!(!harness.log.borrow().fullscreen);
            assert!(!harness.app.window_fullscreen && harness.app.bars_shown);
            let is_press =
                |event: &InputEvent| matches!(event, InputEvent::Key { pressed: true, .. });
            assert!(!harness.log.borrow().input.iter().any(is_press));
        }
    }

    #[test]
    fn a_new_tab_shows_the_address_bar_in_full_screen() {
        let mut harness = Harness::new();
        harness.click(400.0, 300.0);
        harness.press(egui::Key::F11);
        harness.press_with(egui::Key::T, egui::Modifiers::COMMAND);
        harness.frame(vec![]);
        assert!(harness.app.window_fullscreen && harness.app.bars_shown);
    }

    fn option(id: usize, disabled: bool) -> SelectOption {
        SelectOption {
            id,
            label: format!("option {id}"),
            disabled,
        }
    }

    /// Opens a list with option 0, then a group with 1 (disabled) and 2. The page has the focus.
    /// Also returns the height of the toolbar, that is where the page starts.
    fn open_list(multiple: bool) -> (Harness, f32) {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        let position = harness.log.borrow_mut().input.drain(..).find_map(|event| {
            let InputEvent::MouseMoved(position) = event else {
                return None;
            };
            Some(position)
        });
        let page_top = 500.0 - position.expect("the click should reach the page").y;

        harness.log.borrow_mut().select_menu = Some(Rc::new(SelectMenu {
            x: 100,
            y: 100,
            width: 200,
            height: 30,
            items: vec![
                SelectItem::Option(option(0, false)),
                SelectItem::Group {
                    label: "group".to_owned(),
                    options: vec![option(1, true), option(2, false)],
                },
            ],
            selected: vec![0],
            multiple,
        }));
        for _ in 0..3 {
            harness.frame(vec![]);
        }
        (harness, page_top)
    }

    #[test]
    fn a_list_is_driven_with_the_keyboard() {
        let (mut harness, _) = open_list(false);
        // Skips the group title and the disabled option.
        harness.press(egui::Key::ArrowDown);
        harness.press(egui::Key::Enter);
        let mut log = harness.log.borrow_mut();
        assert_eq!(log.closed_with, Some(Some(vec![2])));
        assert_eq!(log.take_pressed_keys(), []);
    }

    #[test]
    fn a_list_option_is_chosen_with_a_click() {
        let (mut harness, page_top) = open_list(false);
        // The first row is right under the element, which ends at y = 130 in the page.
        harness.log.borrow_mut().lost_focus = false;
        harness.click(150.0, page_top + 130.0 + 16.0);
        let log = harness.log.borrow();
        // Servo ignores the choice if the element loses the focus before receiving it.
        assert!(!log.lost_focus);
        assert_eq!(log.closed_with, Some(Some(vec![0])));
        assert!(log.input.is_empty(), "{:?}", log.input);
    }

    #[test]
    fn a_list_is_dismissed_by_escape_or_a_click_elsewhere() {
        let (mut harness, _) = open_list(false);
        harness.press(egui::Key::Escape);
        assert_eq!(harness.log.borrow().closed_with, Some(None));

        let (mut harness, _) = open_list(false);
        harness.click(700.0, 500.0);
        assert_eq!(harness.log.borrow().closed_with, Some(None));
    }

    #[test]
    fn a_multiple_list_stays_open_until_left() {
        let (mut harness, _) = open_list(true);
        harness.press(egui::Key::ArrowDown);
        harness.press(egui::Key::Space);
        assert_eq!(harness.log.borrow().closed_with, None);
        harness.press(egui::Key::Escape);
        assert_eq!(harness.log.borrow().closed_with, Some(Some(vec![0, 2])));
    }

    #[test]
    fn tabs_are_driven_with_the_keyboard() {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        harness.log.borrow_mut().input.clear();

        harness.press_with(egui::Key::T, egui::Modifiers::COMMAND);
        assert_eq!(harness.log.borrow().active, 1);
        // The address bar of the new tab is ready to be typed in.
        harness.frame(vec![egui::Event::Text("example.com".to_owned())]);
        assert_eq!(harness.app.address, "example.com");

        // What was typed stays with its tab, and the page gets the focus back.
        harness.press_with(egui::Key::Tab, egui::Modifiers::CTRL);
        harness.frame(vec![]);
        assert_eq!(harness.log.borrow().active, 0);
        assert_eq!(harness.app.address, "");
        assert!(harness.log.borrow().focused);

        let back = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        harness.press_with(egui::Key::Tab, back);
        assert_eq!(harness.log.borrow().active, 1);
        harness.press_with(egui::Key::W, egui::Modifiers::COMMAND);
        assert!(harness.log.borrow().tabs.is_empty());

        // The page never sees the shortcuts themselves.
        let pressed = harness.log.borrow_mut().take_pressed_keys();
        assert!(
            pressed
                .iter()
                .all(|key| matches!(key, Key::Control | Key::Shift | Key::Meta)),
            "{pressed:?}"
        );
    }

    #[test]
    fn tabs_are_driven_with_the_mouse() {
        let mut harness = Harness::new();
        harness.press_with(egui::Key::T, egui::Modifiers::COMMAND);
        harness.click(50.0, egui_tabs::HEIGHT / 2.0);
        assert_eq!(harness.log.borrow().active, 0);

        // A page can switch tabs by itself: the interface follows.
        harness.log.borrow_mut().active = 1;
        harness.frame(vec![]);
        assert_eq!(harness.app.tab, TabId(1));
    }

    #[test]
    fn the_toolbar_warns_about_untrusted_connections() {
        let mut harness = Harness::new();
        for (security, warning) in [
            (Security::Local, None),
            (Security::Encrypted, None),
            (Security::NotEncrypted, Some("Not secure")),
            (
                Security::InvalidCertificate,
                Some("Certificate not verified"),
            ),
        ] {
            harness.log.borrow_mut().security = security;
            let text = harness.text();
            for candidate in ["Not secure", "Certificate not verified"] {
                assert_eq!(
                    text.contains(candidate),
                    warning == Some(candidate),
                    "{text}"
                );
            }
        }
    }

    /// Opens a menu with a group for a link, then the history with a disabled action.
    fn open_menu() -> Harness {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        let item = |action, enabled| ContextMenuItem { action, enabled };
        harness.log.borrow_mut().input.clear();
        harness.log.borrow_mut().menu = Some(Rc::new(ContextMenu {
            x: 100,
            y: 100,
            groups: vec![
                vec![
                    item(ContextAction::OpenLink, true),
                    item(ContextAction::CopyLink, true),
                ],
                vec![
                    item(ContextAction::Back, false),
                    item(ContextAction::Reload, true),
                ],
            ],
            selection: None,
        }));
        for _ in 0..3 {
            harness.frame(vec![]);
        }
        harness
    }

    #[test]
    fn the_context_menu_is_driven_with_the_mouse() {
        let mut harness = open_menu();
        let position = harness.position_of("Copy link address");
        harness.log.borrow_mut().lost_focus = false;
        harness.click(position.x, position.y);
        let chosen = Some(Some(ContextAction::CopyLink));
        assert_eq!(harness.log.borrow().menu_choice, chosen);
        // The element has to stay focused for actions such as pasting.
        assert!(!harness.log.borrow().lost_focus);
        assert!(harness.log.borrow().input.is_empty());

        let mut harness = open_menu();
        let position = harness.position_of("Back");
        harness.click(position.x, position.y);
        assert_eq!(harness.log.borrow().menu_choice, None);
        harness.click(700.0, 500.0);
        assert_eq!(harness.log.borrow().menu_choice, Some(None));
        assert!(harness.log.borrow().input.is_empty());
    }

    #[test]
    fn a_right_click_elsewhere_moves_the_context_menu() {
        let mut harness = open_menu();
        harness.frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(700.0, 500.0),
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        let log = harness.log.borrow();
        assert_eq!(log.menu_choice, Some(None));
        assert!(
            matches!(log.input[..], [InputEvent::MouseButton { .. }]),
            "{:?}",
            log.input
        );
    }

    #[test]
    fn the_context_menu_is_driven_with_the_keyboard() {
        let mut harness = open_menu();
        for _ in 0..3 {
            harness.press(egui::Key::ArrowDown);
        }
        harness.press(egui::Key::Enter);
        // The disabled action is skipped.
        let chosen = Some(Some(ContextAction::Reload));
        assert_eq!(harness.log.borrow().menu_choice, chosen);

        let mut harness = open_menu();
        harness.press(egui::Key::Escape);
        assert_eq!(harness.log.borrow().menu_choice, Some(None));
        assert_eq!(harness.log.borrow_mut().take_pressed_keys(), []);
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn history_shortcuts_work_wherever_the_focus_is() {
        let mut harness = Harness::new();
        for y in [500.0, TOOLBAR] {
            harness.click(700.0, y);
            harness.log.borrow_mut().input.clear();
            harness.press_with(egui::Key::ArrowLeft, egui::Modifiers::ALT);
            harness.press_with(egui::Key::ArrowRight, egui::Modifiers::ALT);
            harness.press_with(egui::Key::R, egui::Modifiers::COMMAND);
            harness.press(egui::Key::F5);
            let navigation = std::mem::take(&mut harness.log.borrow_mut().navigation);
            assert_eq!(navigation, ["back", "forward", "reload", "reload"]);
            let pressed = harness.log.borrow_mut().take_pressed_keys();
            assert!(
                pressed
                    .iter()
                    .all(|key| matches!(key, Key::Alt | Key::Control)),
                "{pressed:?}"
            );
        }
    }

    fn open_dialog(kind: DialogKind, repeated: bool) -> Harness {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        harness.log.borrow_mut().input.clear();
        harness.log.borrow_mut().dialog = Some(Rc::new(Dialog {
            site: "example.com".to_owned(),
            message: "Hello".to_owned(),
            kind,
            repeated,
        }));
        for _ in 0..3 {
            harness.frame(vec![]);
        }
        harness
    }

    #[test]
    fn a_prompt_is_answered_with_the_keyboard() {
        let prompt = DialogKind::Prompt {
            default: "a".to_owned(),
        };
        let mut harness = open_dialog(prompt.clone(), false);
        harness.press(egui::Key::End);
        harness.frame(vec![egui::Event::Text("b".to_owned())]);
        harness.press(egui::Key::Enter);
        let accepted = DialogAnswer::Accepted("ab".to_owned());
        assert_eq!(harness.log.borrow().answer, Some((accepted, false)));
        // The page gets the focus back, but nothing of what was typed.
        assert!(harness.log.borrow().focused);
        assert_eq!(harness.log.borrow_mut().take_pressed_keys(), []);

        let mut harness = open_dialog(prompt, false);
        harness.press(egui::Key::Escape);
        let answer = harness.log.borrow().answer.clone();
        assert_eq!(answer, Some((DialogAnswer::Cancelled, false)));
    }

    #[test]
    fn a_dialog_names_its_site_and_suspends_the_page() {
        let mut harness = open_dialog(DialogKind::Confirm, false);
        let text = harness.text();
        for expected in ["example.com says", "Hello", "OK", "Cancel"] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("Block"), "{text}");

        harness.click(20.0, 580.0);
        let log = harness.log.borrow();
        assert!(log.input.is_empty() && log.answer.is_none());
    }

    #[test]
    fn repeated_dialogs_can_be_blocked() {
        let mut harness = open_dialog(DialogKind::Alert, true);
        let text = harness.text();
        assert!(text.contains("Block further messages"), "{text}");
        assert!(!text.contains("Cancel"), "{text}");

        let checkbox = harness.position_of("Block further messages");
        harness.click(checkbox.x, checkbox.y);
        assert_eq!(harness.log.borrow().answer, None);
        harness.press(egui::Key::Enter);
        let accepted = DialogAnswer::Accepted(String::new());
        assert_eq!(harness.log.borrow().answer, Some((accepted, true)));
    }

    #[test]
    fn tabs_show_when_their_page_is_loading() {
        let mut harness = Harness::new();
        let idle = harness.circles();
        harness.log.borrow_mut().loading = true;
        assert!(harness.circles() > idle);
    }

    #[test]
    fn page_actions_have_shortcuts() {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        harness.log.borrow_mut().input.clear();
        let shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        harness.press_with(egui::Key::S, egui::Modifiers::COMMAND);
        harness.press_with(egui::Key::S, shift);
        harness.press_with(egui::Key::U, egui::Modifiers::COMMAND);
        assert_eq!(
            harness.log.borrow().actions,
            [
                ContextAction::SavePage,
                ContextAction::Screenshot,
                ContextAction::ViewSource
            ]
        );
    }

    #[test]
    fn requests_of_the_engine_are_handled() {
        let directory = std::env::temp_dir().join(format!("brisane-ui-{}", std::process::id()));
        let mut harness = Harness::new();
        harness.app.downloads = Some(directory.clone());
        let save = |content: Box<dyn Read + Send>| EngineRequest::Save {
            name: "page.html".to_owned(),
            size: Some(7),
            content: Content(content),
        };
        let request = save(Box::new(&b"content"[..]));
        harness.log.borrow_mut().requests.push(request);
        harness.wait_for("Saved to");
        let path = directory.join("page.html");
        assert_eq!(std::fs::read(&path).expect("saved file"), b"content");

        // The page does not see the clicks on the list.
        harness.app.show_file = |path| {
            assert!(path.ends_with("page.html"));
            Err(io::Error::other("no file manager"))
        };
        let position = harness.position_of("Show");
        harness.log.borrow_mut().input.clear();
        harness.click(position.x, position.y);
        assert!(harness.text().contains("no file manager"));
        let is_press =
            |event: &InputEvent| matches!(event, InputEvent::MouseButton { pressed: true, .. });
        assert!(!harness.log.borrow().input.iter().any(is_press));
        let position = harness.position_of("Close");
        harness.click(position.x, position.y);
        assert!(!harness.text().contains("page.html"));

        // Nothing is left of a cancelled download.
        let (sender, receiver) = std::sync::mpsc::channel();
        harness
            .log
            .borrow_mut()
            .requests
            .push(save(Box::new(Waiting(receiver))));
        let position = harness.wait_for("Cancel");
        harness.click(position.x, position.y);
        drop(sender);
        harness.app.saving = Downloads::default();
        assert!(!harness.text().contains("page.html"));
        let start = Instant::now();
        while std::fs::read_dir(&directory).expect("directory").count() > 1 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "partial file left"
            );
        }
        std::fs::remove_dir_all(directory).expect("clean up");

        harness.app.open_window = |options| {
            assert!(options.private);
            assert_eq!(options.url.as_deref(), Some("https://example.com/"));
            Err(io::Error::other("refused"))
        };
        harness
            .log
            .borrow_mut()
            .requests
            .push(EngineRequest::OpenWindow {
                url: "https://example.com/".to_owned(),
                private: true,
            });
        harness.frame(vec![]);
        assert!(harness.text().contains("refused"));
    }

    /// Waits for the sender to be dropped.
    struct Waiting(Receiver<()>);

    impl Read for Waiting {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let _ = self.0.recv();
            Err(io::ErrorKind::WouldBlock.into())
        }
    }

    #[test]
    fn chosen_files_go_to_the_page_that_asked() {
        let mut harness = Harness::new();
        harness.app.choose_files = |request, _| {
            let (sender, receiver) = std::sync::mpsc::channel();
            let files = request.multiple.then(|| vec![PathBuf::from("a")]);
            sender.send(Ok(files)).expect("send");
            receiver
        };
        for (multiple, expected) in [(true, Some(vec![PathBuf::from("a")])), (false, None)] {
            let request = FileRequest {
                multiple,
                ..FileRequest::default()
            };
            harness.log.borrow_mut().file_request = Some(Rc::new(request));
            harness.frame(vec![]);
            harness.frame(vec![]);
            assert_eq!(harness.log.borrow_mut().files.take(), Some(expected));
        }

        let request = || Some(Rc::new(FileRequest::default()));
        harness.log.borrow_mut().file_request = request();
        harness.frame(vec![]);
        // Another page asks while the window is still open for the first one.
        harness.log.borrow_mut().file_request = request();
        harness.frame(vec![]);
        assert!(harness.log.borrow().files.is_none());
        assert!(harness.log.borrow().file_request.is_some());
    }

    #[test]
    fn the_page_is_searched_from_the_keyboard() {
        let mut harness = Harness::new();
        harness.press_with(egui::Key::F, egui::Modifiers::COMMAND);
        harness.log.borrow_mut().take_pressed_keys();
        harness.frame(vec![egui::Event::Text("word".to_owned())]);
        harness.press(egui::Key::Enter);
        harness.press_with(egui::Key::Enter, egui::Modifiers::SHIFT);
        harness.press(egui::Key::F3);
        let searches: Vec<_> = harness.log.borrow().searches.clone();
        let expected = [
            FindStep::Stay,
            FindStep::Next,
            FindStep::Previous,
            FindStep::Next,
        ];
        assert_eq!(searches, expected.map(|step| ("word".to_owned(), step)));
        assert!(harness.text().contains("2/7"));
        assert!(harness.log.borrow_mut().take_pressed_keys().is_empty());

        harness.press(egui::Key::Escape);
        assert!(harness.app.find_bar.is_none());
        assert!(harness.log.borrow().searches.is_empty());
        // Same text the next time, replaced by typing.
        harness.press_with(egui::Key::F, egui::Modifiers::COMMAND);
        assert!(harness.text().contains("word"));
        harness.frame(vec![egui::Event::Text("x".to_owned())]);
        let last = harness.log.borrow().searches.last().cloned();
        assert_eq!(last, Some(("x".to_owned(), FindStep::Stay)));

        // Another page.
        harness.log.borrow_mut().url = Some("https://example.com/".to_owned());
        harness.frame(vec![]);
        assert!(harness.app.find_bar.is_none());
    }

    #[test]
    fn a_crashed_page_can_be_reloaded() {
        let mut harness = Harness::new();
        assert!(!harness.text().contains("crashed"));
        harness.log.borrow_mut().crashed = true;
        assert!(harness.text().contains("This page crashed"));
        let button = harness.position_of("Reload");
        harness.click(button.x, button.y);
        assert_eq!(harness.log.borrow().navigation, ["reload"]);
    }

    #[test]
    fn text_that_is_not_an_address_is_searched_for() {
        let mut harness = Harness::new();
        harness.click(700.0, TOOLBAR);
        harness.press(egui::Key::Enter);
        assert!(harness.log.borrow().loaded.is_empty());

        harness.click(700.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("two words".to_owned())]);
        harness.press(egui::Key::Enter);
        let search = "https://duckduckgo.com/?q=two+words";
        assert_eq!(harness.log.borrow().loaded, [search]);
    }

    #[test]
    fn an_invalid_address_can_be_corrected() {
        let mut harness = Harness::new();
        harness.click(700.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("htp://example.com".to_owned())]);
        harness.press(egui::Key::Enter);
        harness.frame(vec![]);
        assert!(harness.text().contains("not allowed"));
        assert_eq!(harness.app.address, "htp://example.com");

        // The bar still has the focus: no need to click again.
        harness.frame(vec![egui::Event::Text("example.com".to_owned())]);
        harness.press(egui::Key::Enter);
        assert_eq!(harness.log.borrow().loaded, ["https://example.com"]);
        assert!(!harness.text().contains("not allowed"));

        // The message goes away with the text it was about.
        harness.click(700.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("htp://".to_owned())]);
        harness.press(egui::Key::Enter);
        harness.click(700.0, 500.0);
        assert!(!harness.text().contains("not allowed"));
    }

    #[test]
    fn the_search_engine_can_be_changed() {
        let directory = std::env::temp_dir().join(format!("brisane-panel-{}", std::process::id()));
        let mut harness = Harness::new();
        harness.app.store.directory = Some(directory.clone());
        let button = harness.position_of(SETTINGS_ICON);
        harness.click(button.x, button.y);
        harness.frame(vec![]);
        let google = harness.position_of("Google");
        harness.click(google.x, google.y);
        // The page does not receive the clicks, and one outside the panel closes it.
        assert!(harness.app.settings_open);
        harness.click(100.0, 500.0);
        assert!(!harness.app.settings_open);
        assert!(
            harness
                .log
                .borrow()
                .input
                .iter()
                .all(|event| { !matches!(event, InputEvent::MouseButton { pressed: true, .. }) })
        );

        harness.click(400.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("two words".to_owned())]);
        harness.press(egui::Key::Enter);
        let request = EngineRequest::Search("selected".to_owned());
        harness.log.borrow_mut().requests.push(request);
        harness.frame(vec![]);
        assert_eq!(
            harness.log.borrow().loaded,
            [
                "https://www.google.com/search?q=two+words",
                "https://www.google.com/search?q=selected"
            ]
        );
        assert_eq!(harness.app.store.load(), harness.app.settings);
        std::fs::remove_dir_all(directory).expect("clean up");
    }

    #[test]
    fn settings_apply_right_away() {
        let mut harness = Harness::new();
        assert_eq!(harness.log.borrow().zoom, 1.0);
        let button = harness.position_of(SETTINGS_ICON);
        harness.click(button.x, button.y);
        harness.frame(vec![]);

        let dark = harness.position_of("Dark");
        harness.click(dark.x, dark.y);
        harness.frame(vec![]);
        assert!(harness.log.borrow().dark);
        let clear = harness.position_of("Clear cached files");
        harness.click(clear.x, clear.y);
        assert!(harness.log.borrow().cache_cleared);

        // The page must not take the focus from the text fields.
        let start_page = harness.position_of("Blank page");
        harness.click(start_page.x, start_page.y);
        harness.frame(vec![egui::Event::Text("two words".to_owned())]);
        assert_eq!(harness.app.settings.start_page, "two words");
        assert!(harness.text().contains("This is not an address"));
        assert!(!harness.log.borrow().focused);

        harness.app.settings.zoom = 150;
        harness.frame(vec![]);
        assert_eq!(harness.log.borrow().zoom, 1.5);
    }

    #[test]
    fn cookies_are_kept_unless_told_otherwise() {
        let mut harness = Harness::new();
        harness.log.borrow_mut().cookies_kept.clear();
        harness.app.saved -= SAVE_INTERVAL;
        harness.frame(vec![]);
        harness.frame(vec![]);
        assert_eq!(harness.log.borrow().cookies_kept, [true]);

        let button = harness.position_of(SETTINGS_ICON);
        harness.click(button.x, button.y);
        harness.frame(vec![]);
        let clear = harness.position_of("Clear cookies");
        harness.click(clear.x, clear.y);
        assert!(harness.log.borrow().cookies_cleared);
        let keep = harness.position_of("Stay signed in to sites");
        harness.click(keep.x, keep.y);
        harness.frame(vec![]);
        eframe::App::on_exit(&mut harness.app, None);
        assert_eq!(harness.log.borrow().cookies_kept, [true, false, false]);
    }

    #[test]
    fn zoom_has_the_usual_shortcuts() {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        harness.log.borrow_mut().input.clear();
        let zoom = |harness: &Harness| harness.log.borrow().zoom;
        harness.press_with(egui::Key::Plus, egui::Modifiers::COMMAND);
        assert_eq!(zoom(&harness), 1.1);
        harness.press_with(egui::Key::Num0, egui::Modifiers::COMMAND);
        assert_eq!(zoom(&harness), 1.0);
        harness.press_with(egui::Key::Minus, egui::Modifiers::COMMAND);
        assert_eq!(zoom(&harness), 0.9);

        let wheel = |modifiers| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        };
        harness.frame(vec![wheel(egui::Modifiers::COMMAND)]);
        assert_eq!(zoom(&harness), 1.0);
        let scrolls = |harness: &Harness| {
            let log = harness.log.borrow();
            let is_wheel = |event: &&InputEvent| matches!(event, InputEvent::Wheel { .. });
            log.input.iter().filter(is_wheel).count()
        };
        assert_eq!(scrolls(&harness), 0);
        harness.frame(vec![wheel(egui::Modifiers::NONE)]);
        assert_eq!(scrolls(&harness), 1);
        assert_eq!(harness.log.borrow_mut().take_pressed_keys(), []);
    }

    #[test]
    fn files_go_to_the_chosen_directory() {
        let mut harness = Harness::new();
        harness.app.downloads = Some(PathBuf::from("default"));
        let default = harness.app.downloads.clone();
        assert_eq!(harness.app.save_directory(), default);
        harness.app.settings.downloads = "relative".to_owned();
        assert_eq!(harness.app.save_directory(), default);
        let chosen = std::env::temp_dir();
        harness.app.settings.downloads = format!(" {} ", chosen.display());
        assert_eq!(harness.app.save_directory(), Some(chosen));
    }

    #[test]
    fn the_settings_button_closes_the_panel_too() {
        let mut harness = Harness::new();
        let button = harness.position_of(SETTINGS_ICON);
        harness.click(button.x, button.y);
        assert!(harness.app.settings_open);
        harness.click(button.x, button.y);
        assert!(!harness.app.settings_open);
        harness.click(button.x, button.y);
        harness.press(egui::Key::Escape);
        assert!(!harness.app.settings_open);
    }

    #[test]
    fn toolbar_icons_exist_in_the_bundled_fonts() {
        let harness = Harness::new();
        for icon in [BACK_ICON, FORWARD_ICON, RELOAD_ICON, SETTINGS_ICON] {
            let font = egui::FontId::monospace(14.0);
            assert!(
                harness.ctx.fonts_mut(|f| f.has_glyphs(&font, icon)),
                "{icon}"
            );
        }
    }

    #[test]
    fn focusing_the_address_bar_selects_its_content_once() {
        let mut harness = Harness::new();
        harness.app.address = "https://old.example".to_owned();
        harness.click(700.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("new".to_owned())]);
        assert_eq!(harness.app.address, "new");

        // Let half a second pass, otherwise the next click counts as a double click.
        for _ in 0..30 {
            harness.frame(vec![]);
        }
        // Clicking again only moves the cursor.
        harness.click(700.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text(".org".to_owned())]);
        assert_eq!(harness.app.address, "new.org");
    }

    #[test]
    fn the_page_cursor_only_applies_over_the_page() {
        let mut harness = Harness::new();
        let mut hover = |x, y| {
            harness.frame(vec![egui::Event::PointerMoved(egui::pos2(x, y))]);
            harness.frame(vec![])
        };
        assert_eq!(hover(400.0, 300.0), egui::CursorIcon::PointingHand);
        assert_eq!(hover(400.0, TOOLBAR), egui::CursorIcon::Text);
        assert_eq!(hover(18.0, TOOLBAR), egui::CursorIcon::Default);
    }

    #[test]
    fn validating_an_address_moves_the_focus_to_the_page() {
        let mut harness = Harness::new();
        harness.click(400.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("example.com".to_owned())]);
        harness.press(egui::Key::Enter);

        assert_eq!(harness.log.borrow().loaded, ["https://example.com"]);
        assert!(harness.log.borrow().focused);
        // Neither the address nor the Enter key that validated it reach the page.
        assert_eq!(harness.log.borrow_mut().take_pressed_keys(), []);

        harness.press(egui::Key::PageDown);
        assert_eq!(
            harness.log.borrow_mut().take_pressed_keys(),
            [Key::PageDown]
        );
    }

    #[test]
    fn the_page_keeps_navigation_keys_until_the_address_bar_is_clicked() {
        let mut harness = Harness::new();
        harness.click(400.0, 300.0);
        harness.log.borrow_mut().input.clear();

        harness.press(egui::Key::Tab);
        harness.press(egui::Key::ArrowUp);
        harness.press(egui::Key::Escape);
        harness.press(egui::Key::Enter);
        assert_eq!(
            harness.log.borrow_mut().take_pressed_keys(),
            [Key::Tab, Key::ArrowUp, Key::Escape, Key::Enter]
        );

        harness.click(400.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text("a".to_owned())]);
        assert!(!harness.log.borrow().focused);
        assert_eq!(harness.log.borrow_mut().take_pressed_keys(), []);
        assert_eq!(harness.app.address, "a");
    }

    /// Types in the address bar of a window that knows two pages.
    fn type_address(text: &str) -> Harness {
        let mut harness = Harness::new();
        let library = &mut harness.app.library;
        library.record_visit("https://rust.example/", "Rust");
        library.record_visit("https://news.example/rust", "News");
        harness.click(400.0, TOOLBAR);
        harness.frame(vec![egui::Event::Text(text.to_owned())]);
        harness.frame(vec![]);
        harness.log.borrow_mut().input.clear();
        harness
    }

    #[test]
    fn a_suggestion_is_chosen_with_the_keyboard() {
        let mut harness = type_address("rust");
        assert!(harness.text().contains("https://news.example/rust"));
        harness.press(egui::Key::ArrowDown);
        harness.press(egui::Key::ArrowDown);
        harness.press(egui::Key::Enter);
        assert_eq!(harness.log.borrow().loaded, ["https://news.example/rust"]);
        assert!(harness.app.suggestions.is_none());
        assert!(harness.log.borrow().focused);
    }

    #[test]
    fn typing_an_address_does_not_open_a_suggestion() {
        let mut harness = type_address("rust.example/a");
        harness.press(egui::Key::Enter);
        assert_eq!(harness.log.borrow().loaded, ["https://rust.example/a"]);

        // Past the last suggestion, back to what was typed.
        let mut harness = type_address("news.ex");
        harness.press(egui::Key::ArrowDown);
        harness.press(egui::Key::ArrowDown);
        harness.press(egui::Key::Enter);
        assert_eq!(harness.log.borrow().loaded, ["https://news.ex"]);
    }

    #[test]
    fn a_suggestion_is_chosen_with_a_click_the_page_does_not_see() {
        let mut harness = type_address("rust");
        let position = harness.position_of("https://news.example/rust");
        harness.click(position.x, position.y);
        harness.frame(vec![]);
        let log = harness.log.borrow();
        assert_eq!(log.loaded, ["https://news.example/rust"]);
        let is_press = |event: &InputEvent| {
            matches!(
                event,
                InputEvent::MouseButton { pressed: true, .. } | InputEvent::MouseMoved(_)
            )
        };
        let seen: Vec<_> = log.input.iter().filter(|event| is_press(event)).collect();
        // The list is gone when the button is released: only then is the pointer over the page.
        assert!(
            !seen
                .iter()
                .any(|event| matches!(event, InputEvent::MouseButton { .. })),
            "{seen:?}"
        );
    }

    #[test]
    fn suggestions_are_dismissed_by_escape_or_a_click_elsewhere() {
        let mut harness = type_address("rust");
        harness.press(egui::Key::Escape);
        assert!(harness.app.suggestions.is_none());

        let mut harness = type_address("rust");
        harness.click(700.0, 500.0);
        assert!(harness.app.suggestions.is_none());
        assert!(harness.log.borrow().focused);
        assert!(harness.log.borrow().loaded.is_empty());
    }

    #[test]
    fn opened_pages_are_added_to_the_history() {
        let mut harness = Harness::new();
        let visit = |harness: &mut Harness, url: &str| {
            harness.log.borrow_mut().url = Some(url.to_owned());
            harness.frame(vec![]);
            harness.frame(vec![]);
        };
        visit(&mut harness, "about:blank");
        assert!(harness.app.library.history().is_empty());
        visit(&mut harness, "https://a.example/");
        assert_eq!(harness.app.library.history()[0].count, 1);
        assert_eq!(harness.app.library.history()[0].page.title, "tab 0");

        // Not before knowing where the page leads.
        harness.log.borrow_mut().loading = true;
        visit(&mut harness, "https://redirect.example/");
        harness.log.borrow_mut().loading = false;
        visit(&mut harness, "https://b.example/");
        assert_eq!(harness.app.library.history().len(), 2);

        harness.app.settings.keep_history = false;
        visit(&mut harness, "https://c.example/");
        harness.app.settings.keep_history = true;
        harness.app.private = true;
        visit(&mut harness, "https://d.example/");
        harness.app.private = false;
        // Turning it on again does not reveal the page that is still open.
        harness.frame(vec![]);
        assert_eq!(harness.app.library.history().len(), 2);
    }

    #[test]
    fn favorites_are_added_from_the_toolbar_or_the_keyboard() {
        let mut harness = Harness::new();
        // A blank page cannot be added.
        harness.press_with(egui::Key::D, egui::Modifiers::COMMAND);
        assert!(harness.app.library.favorites().is_empty());

        harness.log.borrow_mut().url = Some("https://a.example/".to_owned());
        harness.log.borrow_mut().title = Some("A page".to_owned());
        for _ in 0..2 {
            harness.press_with(egui::Key::D, egui::Modifiers::COMMAND);
            assert_eq!(harness.app.library.favorites()[0].title, "A page");
            assert_eq!(harness.app.library.favorites().len(), 1);
        }
        let star = harness.app.address_rect.right_center() + egui::vec2(18.0, 0.0);
        harness.click(star.x, star.y);
        assert!(harness.app.library.favorites().is_empty());
        harness.click(star.x, star.y);
        assert_eq!(harness.app.library.favorites().len(), 1);
    }

    #[test]
    fn pages_are_opened_and_removed_from_the_panel() {
        let mut harness = Harness::new();
        harness.click(700.0, 500.0);
        harness.app.library.record_visit("https://a.example/", "A");
        harness.app.library.record_visit("https://b.example/", "B");
        harness.press_with(egui::Key::H, egui::Modifiers::COMMAND);
        for _ in 0..2 {
            harness.frame(vec![]);
        }
        harness.log.borrow_mut().input.clear();
        // The search is ready to be typed in.
        harness.frame(vec![egui::Event::Text("b.ex".to_owned())]);
        harness.frame(vec![]);
        let text = harness.text();
        assert!(text.contains("https://b.example/") && !text.contains("https://a.example/"));
        let row = harness.position_of("https://b.example/");
        harness.click(row.x, row.y);
        assert_eq!(harness.log.borrow().loaded, ["https://b.example/"]);
        assert!(harness.app.library_panel.is_none());
        assert_eq!(harness.log.borrow_mut().take_pressed_keys(), []);

        harness.press_with(egui::Key::H, egui::Modifiers::COMMAND);
        for _ in 0..2 {
            harness.frame(vec![]);
        }
        let clear = harness.position_of("Clear history");
        harness.click(clear.x, clear.y);
        assert!(harness.app.library.history().is_empty());
        assert!(harness.text().contains("No page visited yet"));
        harness.press(egui::Key::Escape);
        assert!(harness.app.library_panel.is_none());
    }
}
