//! Preferences of the user, kept in a text file with one `name = value` on each line.

use std::path::PathBuf;
use std::{fs, io, process};

use crate::search::SearchEngine;

const FILE_NAME: &str = "settings.txt";
const SEARCH_ENGINE: &str = "search_engine";
const START_PAGE: &str = "start_page";
const THEME: &str = "theme";
const ZOOM: &str = "zoom";
const DOWNLOADS: &str = "downloads";
const KEEP_COOKIES: &str = "keep_cookies";
const KEEP_HISTORY: &str = "keep_history";

/// Zoom levels to choose from, in percent.
pub const ZOOM_LEVELS: [u16; 14] = [
    50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400,
];
pub const NORMAL_ZOOM: u16 = 100;

/// Level right above or below `zoom`, which stays the same at both ends.
pub fn next_zoom(zoom: u16, larger: bool) -> u16 {
    let mut levels = ZOOM_LEVELS.into_iter();
    let next = if larger {
        levels.find(|level| *level > zoom)
    } else {
        levels.rfind(|level| *level < zoom)
    };
    next.unwrap_or(zoom)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// Same as the other applications.
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub search_engine: SearchEngine,
    /// Address opened by a new window. Blank page if empty.
    pub start_page: String,
    pub theme: Theme,
    /// Zoom of the new tabs, in percent.
    pub zoom: u16,
    /// Where to save files. Default directory if empty.
    pub downloads: String,
    /// Stay signed in to sites after closing Brisane.
    pub keep_cookies: bool,
    /// Remember the visited pages, to find them again.
    pub keep_history: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search_engine: SearchEngine::default(),
            start_page: String::new(),
            theme: Theme::default(),
            zoom: NORMAL_ZOOM,
            downloads: String::new(),
            keep_cookies: true,
            keep_history: true,
        }
    }
}

impl Settings {
    /// Ignores what it does not understand: a damaged file, or one from another version, must not
    /// prevent Brisane from starting.
    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match name.trim() {
                SEARCH_ENGINE => {
                    let mut engines = SearchEngine::ALL.into_iter();
                    let known = engines.find(|engine| engine.id() == value);
                    settings.search_engine = known.unwrap_or_default();
                }
                START_PAGE => settings.start_page = value.to_owned(),
                THEME => {
                    let mut themes = Theme::ALL.into_iter();
                    let known = themes.find(|theme| theme.name().eq_ignore_ascii_case(value));
                    settings.theme = known.unwrap_or_default();
                }
                ZOOM => {
                    let zoom = value.parse().ok();
                    let zoom = zoom.filter(|zoom| ZOOM_LEVELS.contains(zoom));
                    settings.zoom = zoom.unwrap_or(NORMAL_ZOOM);
                }
                DOWNLOADS => settings.downloads = value.to_owned(),
                // If in doubt, keep nothing.
                KEEP_COOKIES => settings.keep_cookies = value == "yes",
                KEEP_HISTORY => settings.keep_history = value == "yes",
                _ => {}
            }
        }
        settings
    }

    fn to_text(&self) -> String {
        // A line break in a value could add another setting.
        let line = |name, value: &str| format!("{name} = {}\n", value.replace(['\r', '\n'], " "));
        [
            line(SEARCH_ENGINE, self.search_engine.id()),
            line(START_PAGE, &self.start_page),
            line(THEME, &self.theme.name().to_lowercase()),
            line(ZOOM, &self.zoom.to_string()),
            line(DOWNLOADS, &self.downloads),
            line(KEEP_COOKIES, yes_or_no(self.keep_cookies)),
            line(KEEP_HISTORY, yes_or_no(self.keep_history)),
        ]
        .concat()
    }
}

fn yes_or_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// Where the settings are kept.
#[derive(Clone, Debug, Default)]
pub struct SettingsStore {
    /// Without a directory, the changes are lost when the window is closed.
    pub directory: Option<PathBuf>,
}

impl SettingsStore {
    pub fn load(&self) -> Settings {
        self.directory
            .as_ref()
            .and_then(|directory| fs::read_to_string(directory.join(FILE_NAME)).ok())
            .map(|text| Settings::parse(&text))
            .unwrap_or_default()
    }

    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        fs::create_dir_all(directory)?;
        // Written next to the file, then moved: it is never left half written.
        let temporary = directory.join(format!("{FILE_NAME}.{}", process::id()));
        fs::write(&temporary, settings.to_text())?;
        fs::rename(&temporary, directory.join(FILE_NAME))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let directory = std::env::temp_dir().join(format!("brisane-settings-{}", process::id()));
        let store = SettingsStore {
            directory: Some(directory.clone()),
        };
        assert_eq!(store.load(), Settings::default());
        for search_engine in SearchEngine::ALL {
            let settings = Settings {
                search_engine,
                start_page: "https://example.com/?a=b".to_owned(),
                theme: Theme::Dark,
                zoom: 125,
                downloads: "C:\\My files = here".to_owned(),
                keep_cookies: false,
                keep_history: false,
            };
            store.save(&settings).expect("save");
            assert_eq!(store.load(), settings);
        }
        assert_eq!(fs::read_dir(&directory).expect("directory").count(), 1);
        fs::remove_dir_all(directory).expect("clean up");
    }

    #[test]
    fn unknown_content_is_ignored() {
        for text in [
            "",
            "\0\u{fffd}",
            "search_engine",
            "search_engine = other",
            "a = b",
            "theme = blue",
            "zoom = 0",
            "zoom = -5",
            "zoom = 1e9",
        ] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text:?}");
        }
        let settings = Settings::parse("other = 1\n search_engine=google \r\n");
        assert_eq!(settings.search_engine, SearchEngine::Google);
    }

    #[test]
    fn values_cannot_add_other_settings() {
        let settings = Settings {
            start_page: "a\ntheme = dark".to_owned(),
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&settings.to_text()).theme, Theme::System);
    }

    #[test]
    fn zoom_goes_through_every_level() {
        assert_eq!(next_zoom(100, true), 110);
        assert_eq!(next_zoom(100, false), 90);
        assert_eq!(next_zoom(103, false), 100);
        assert_eq!(next_zoom(400, true), 400);
        assert_eq!(next_zoom(50, false), 50);
    }
}
