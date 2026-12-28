//! Command line, also used to open other windows.

use std::path::Path;
use std::process::Command;
use std::{env, io};

/// What a window starts with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Nothing is kept on disk, and nothing is shared with the other windows.
    pub private: bool,
    /// Runs every site in the same process. Only meant to look into problems.
    pub single_process: bool,
    pub url: Option<String>,
}

impl Options {
    /// `brisane [--private] [--single-process] [URL]`. The address is not checked here.
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        for argument in arguments {
            if argument == "--private" {
                options.private = true;
            } else if argument == "--single-process" {
                options.single_process = true;
            } else if argument.starts_with('-') || options.url.is_some() {
                return Err(format!("unexpected argument `{argument}`"));
            } else {
                options.url = Some(argument);
            }
        }
        Ok(options)
    }
}

/// Opens another window, in its own process.
pub fn open_window(options: &Options) -> io::Result<()> {
    let mut command = Command::new(env::current_exe()?);
    if options.private {
        command.arg("--private");
    }
    if options.single_process {
        command.arg("--single-process");
    }
    command.args(&options.url).spawn().map(drop)
}

/// Shows a file in the file manager, without opening it.
pub fn show_file(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // It has its own rules for quotes, which a file name cannot contain.
        let argument = format!("/select,\"{}\"", path.display());
        Command::new("explorer").raw_arg(argument).spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let directory = path.parent().unwrap_or(path);
        Command::new(program).arg(directory).spawn().map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Options, String> {
        Options::parse(arguments.iter().map(|argument| argument.to_string()))
    }

    #[test]
    fn arguments_are_optional_and_checked() {
        assert_eq!(parse(&[]), Ok(Options::default()));
        let expected = Options {
            private: true,
            single_process: false,
            url: Some("https://example.com/".to_owned()),
        };
        assert_eq!(parse(&["--private", "https://example.com/"]), Ok(expected));
        assert!(parse(&["--other"]).is_err());
        assert!(parse(&["a.com", "b.com"]).is_err());
    }
}
