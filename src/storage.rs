//! Where Brisane keeps its files.

use std::env;
use std::path::PathBuf;

/// Where files saved by the user go.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = PathBuf::from(env::var_os(home)?);
    home.is_absolute().then(|| home.join("Downloads"))
}

/// Directory for data that can be deleted at any time. `None` if the system does not tell where the
/// profile of the user is.
pub fn cache_dir() -> Option<PathBuf> {
    let variable = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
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
