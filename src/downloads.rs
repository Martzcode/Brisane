//! Files saved by the user.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use url::Url;

const MAX_NAME_LENGTH: usize = 120;

/// Saves `content` in `directory` without ever replacing a file. `name` comes from the web: it is
/// cleaned up first.
pub fn save(directory: &Path, name: &str, content: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let name = safe_name(name);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name.as_str(), String::new()),
    };
    for number in 0..1000 {
        let candidate = if number == 0 {
            name.clone()
        } else {
            format!("{stem} ({number}){extension}")
        };
        let path = directory.join(candidate);
        match File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(content)?;
                mark_as_downloaded(&path);
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Windows warns before running a file only if it is marked as coming from the internet.
fn mark_as_downloaded(path: &Path) {
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        // Not supported by every file system: the file is still saved.
        let _ = fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}

/// Keeps the name inside the directory, and valid on every system.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() || is_direction_override(c) => '_',
            c => c,
        })
        .take(MAX_NAME_LENGTH)
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = cleaned.split('.').next().unwrap_or_default();
    let is_device = ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || (stem.len() == 4
            && ["COM", "LPT"]
                .iter()
                .any(|port| stem.as_bytes()[..3].eq_ignore_ascii_case(port.as_bytes()))
            && stem.as_bytes()[3].is_ascii_digit());
    if cleaned.is_empty() || is_device {
        format!("download {cleaned}").trim_end().to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// These characters can make `exe.txt` look like something else.
fn is_direction_override(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Name for the file at `url`, with an extension matching its type if it has none.
pub fn name_from_url(url: &Url, content_type: &str) -> String {
    let segment = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|segment| !segment.is_empty())
        .map(percent_decode);
    let name = segment.unwrap_or_else(|| url.host_str().unwrap_or("download").to_owned() + ".");
    let has_extension = name
        .rsplit_once('.')
        .is_some_and(|(_, extension)| (1..=5).contains(&extension.len()));
    match extension_of(content_type) {
        Some(extension) if !has_extension => {
            format!("{}.{extension}", name.trim_end_matches('.'))
        }
        _ => name,
    }
}

fn extension_of(content_type: &str) -> Option<&'static str> {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    Some(match kind.to_ascii_lowercase().as_str() {
        "text/html" | "application/xhtml+xml" => "html",
        "text/plain" => "txt",
        "text/css" => "css",
        "text/javascript" | "application/javascript" => "js",
        "application/json" => "json",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        _ => return None,
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let value = (bytes[index] == b'%')
            .then(|| text.get(index + 1..index + 3))
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(value.unwrap_or(bytes[index]));
        index += if value.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_escape_the_directory_or_fool_the_user() {
        for (name, expected) in [
            ("photo.png", "photo.png"),
            ("../../etc/passwd", "_.._etc_passwd"),
            ("C:\\Windows\\a.exe", "C__Windows_a.exe"),
            ("a.txt:stream", "a.txt_stream"),
            ("nul.txt", "download nul.txt"),
            ("COM1", "download COM1"),
            ("com.html", "com.html"),
            ("..", "download"),
            ("", "download"),
            ("photo\u{202e}gnp.exe", "photo_gnp.exe"),
        ] {
            assert_eq!(safe_name(name), expected, "{name:?}");
        }
        assert_eq!(safe_name(&"é".repeat(500)).chars().count(), MAX_NAME_LENGTH);
    }

    #[test]
    fn names_come_from_the_address_and_the_type() {
        for (url, kind, expected) in [
            (
                "https://a.com/x/photo%20one.jpg?w=1",
                "image/jpeg",
                "photo one.jpg",
            ),
            ("https://a.com/photo", "image/png", "photo.png"),
            ("https://a.com/", "text/html; charset=utf-8", "a.com.html"),
            ("https://a.com/tool", "application/octet-stream", "tool"),
            ("https://a.com/100%", "text/plain", "100%.txt"),
        ] {
            let url = Url::parse(url).expect("url");
            assert_eq!(name_from_url(&url, kind), expected);
        }
    }

    #[test]
    fn existing_files_are_kept() {
        let directory = std::env::temp_dir().join(format!("brisane-save-{}", std::process::id()));
        let first = save(&directory, "a.txt", b"one").expect("save");
        let second = save(&directory, "a.txt", b"two").expect("save");
        assert_eq!(fs::read(&first).expect("read"), b"one");
        assert_eq!(fs::read(&second).expect("read"), b"two");
        assert!(second.ends_with("a (1).txt"));
        if cfg!(windows) {
            let mut stream = first.into_os_string();
            stream.push(":Zone.Identifier");
            assert!(
                fs::read_to_string(stream)
                    .expect("mark")
                    .contains("ZoneId=3")
            );
        }
        fs::remove_dir_all(directory).expect("clean up");
    }
}
