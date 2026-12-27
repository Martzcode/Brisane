//! Where Brisane keeps its files.

use std::env;
use std::path::PathBuf;

/// Where files saved by the user go.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    Some(variable(home)?.join("Downloads"))
}

/// Directory for the preferences of the user.
pub fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(variable("APPDATA")?.join("Brisane"))
    } else if cfg!(target_os = "macos") {
        Some(variable("HOME")?.join("Library/Application Support/Brisane"))
    } else {
        variable("XDG_CONFIG_HOME")
            .or_else(|| Some(variable("HOME")?.join(".config")))
            .map(|directory| directory.join("brisane"))
    }
}

/// Directory for what sites store, such as the cookies. Not copied to the other computers of the
/// user, unlike the preferences.
pub fn data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(variable("LOCALAPPDATA")?.join("Brisane").join("data"))
    } else if cfg!(target_os = "macos") {
        Some(variable("HOME")?.join("Library/Application Support/Brisane"))
    } else {
        variable("XDG_DATA_HOME")
            .or_else(|| Some(variable("HOME")?.join(".local/share")))
            .map(|directory| directory.join("brisane"))
    }
}

/// Directory for data that can be deleted at any time. `None` if the system does not tell where the
/// profile of the user is.
pub fn cache_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(variable("LOCALAPPDATA")?.join("Brisane").join("cache"))
    } else if cfg!(target_os = "macos") {
        Some(variable("HOME")?.join("Library/Caches/Brisane"))
    } else {
        variable("XDG_CACHE_HOME")
            .or_else(|| Some(variable("HOME")?.join(".cache")))
            .map(|directory| directory.join("brisane"))
    }
}

fn variable(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}
