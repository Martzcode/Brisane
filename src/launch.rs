//! Command line, also used to open other windows.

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
