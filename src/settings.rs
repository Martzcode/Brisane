//! Preferences of the user, kept in a text file with one `name = value` on each line.

use std::path::PathBuf;
use std::{fs, io, process};

use crate::search::SearchEngine;

const FILE_NAME: &str = "settings.txt";
const SEARCH_ENGINE: &str = "search_engine";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub search_engine: SearchEngine,
}

impl Settings {
    /// Ignores what it does not understand: a damaged file, or one from another version, must not
    /// prevent Brisane from starting.
    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            if name.trim() == SEARCH_ENGINE {
                let known = SearchEngine::ALL
                    .into_iter()
                    .find(|engine| engine.id() == value.trim());
                settings.search_engine = known.unwrap_or_default();
            }
        }
        settings
    }

    fn to_text(self) -> String {
        format!("{SEARCH_ENGINE} = {}\n", self.search_engine.id())
    }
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

    pub fn save(&self, settings: Settings) -> io::Result<()> {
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
            let settings = Settings { search_engine };
            store.save(settings).expect("save");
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
        ] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text:?}");
        }
        let settings = Settings::parse("other = 1\n search_engine=google \r\n");
        assert_eq!(settings.search_engine, SearchEngine::Google);
    }
}
