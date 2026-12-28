//! Files saved by the user.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use url::Url;

const MAX_NAME_LENGTH: usize = 120;

/// Extension of the files being received.
const PARTIAL: &str = "part";
const BUFFER_SIZE: usize = 256 * 1024;

/// Files being saved, and the last ones that were.
#[derive(Default)]
pub struct Downloads {
    list: Vec<Download>,
}

pub struct Download {
    pub name: String,
    pub size: Option<u64>,
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    received: AtomicU64,
    cancelled: AtomicBool,
    outcome: Mutex<Option<Outcome>>,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub at: Instant,
    /// Where the file is, or why it could not be saved.
    pub result: Result<PathBuf, String>,
}

impl Downloads {
    /// Saves `content` in `directory` without ever replacing a file, from another thread. `name`
    /// comes from the web: it is cleaned up first. `wake` is called at the end.
    pub fn start(
        &mut self,
        directory: Option<PathBuf>,
        name: &str,
        size: Option<u64>,
        content: Box<dyn Read + Send>,
        wake: impl FnOnce() + Send + 'static,
    ) {
        let name = safe_name(name);
        let shared = Arc::new(Shared::default());
        let writer = {
            let (name, shared) = (name.clone(), shared.clone());
            thread::spawn(move || {
                let result = directory
                    .ok_or_else(|| io::Error::other("no folder to save it to"))
                    .and_then(|directory| receive(&directory, &name, size, content, &shared))
                    .map_err(|error| error.to_string());
                let at = Instant::now();
                *shared.lock() = Some(Outcome { at, result });
                wake();
            })
        };
        self.list.push(Download {
            name,
            size,
            shared,
            writer: Some(writer),
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = &Download> {
        self.list.iter()
    }

    /// Cancels the download if it is not over, and forgets it.
    pub fn remove(&mut self, index: usize) {
        if index < self.list.len() {
            self.list.remove(index).cancel();
        }
    }

    /// Forgets the downloads that ended more than `age` ago.
    pub fn forget_older_than(&mut self, age: Duration) {
        self.list.retain(|download| {
            let outcome = download.outcome();
            outcome.is_none_or(|outcome| outcome.at.elapsed() < age)
        });
    }
}

impl Drop for Downloads {
    /// Leaves no partial file behind.
    fn drop(&mut self) {
        self.list.iter().for_each(Download::cancel);
        for writer in self.list.iter_mut().filter_map(|item| item.writer.take()) {
            let _ = writer.join();
        }
    }
}

impl Download {
    pub fn received(&self) -> u64 {
        self.shared.received.load(Ordering::Relaxed)
    }

    /// `None` while the file is being received.
    pub fn outcome(&self) -> Option<Outcome> {
        self.shared.lock().clone()
    }

    fn cancel(&self) {
        self.shared.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Option<Outcome>> {
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The file only gets its name once it is complete.
fn receive(
    directory: &Path,
    name: &str,
    size: Option<u64>,
    mut content: Box<dyn Read + Send>,
    shared: &Shared,
) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let (partial, mut file) = create(directory, &format!("{name}.{PARTIAL}"))?;
    mark_as_downloaded(&partial);
    let result = copy(&mut content, &mut file, size, shared);
    drop(file);
    let result = result.and_then(|()| {
        // Takes the name first, so that nothing is replaced.
        let (path, _) = create(directory, name)?;
        fs::rename(&partial, &path)
            .inspect_err(|_| drop(fs::remove_file(&path)))
            .map(|()| path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

fn copy(
    content: &mut dyn Read,
    file: &mut File,
    size: Option<u64>,
    shared: &Shared,
) -> io::Result<()> {
    let mut buffer = vec![0; BUFFER_SIZE];
    loop {
        if shared.cancelled.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match content.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                file.write_all(&buffer[..read])?;
                shared.received.fetch_add(read as u64, Ordering::Relaxed);
            }
            // Only tells that nothing arrived for a while.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return Err(io::Error::other("the connection was interrupted")),
        }
    }
    let received = shared.received.load(Ordering::Relaxed);
    if size.is_some_and(|size| size != received) {
        return Err(io::Error::other("the file is incomplete"));
    }
    Ok(())
}

/// Creates a file with this name, or a similar one if it is taken.
fn create(directory: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    for number in 0..1000 {
        let candidate = if number == 0 {
            name.to_owned()
        } else {
            format!("{stem} ({number}){extension}")
        };
        let path = directory.join(candidate);
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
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

/// Name given by the server in the `Content-Disposition` header.
pub fn name_from_disposition(header: &[u8]) -> Option<String> {
    // Not supposed to hold anything but ASCII, yet some servers send names as they are.
    let header = match std::str::from_utf8(header) {
        Ok(header) => header.to_owned(),
        Err(_) => header.iter().map(|byte| char::from(*byte)).collect(),
    };
    let mut name = None;
    for (key, value) in parameters(&header) {
        if key.eq_ignore_ascii_case("filename*") {
            let mut parts = value.splitn(3, '\'');
            let charset = parts.next()?;
            if let Some(encoded) = parts.nth(1)
                && charset.eq_ignore_ascii_case("utf-8")
            {
                return Some(percent_decode(encoded)).filter(|name| !name.is_empty());
            }
        } else if key.eq_ignore_ascii_case("filename") {
            // Not standard either, but common, and what other browsers do.
            name = Some(percent_decode(&value));
        }
    }
    name.filter(|name| !name.trim().is_empty())
}

/// Parameters of a header such as `attachment; filename="a;b.txt"`.
fn parameters(header: &str) -> Vec<(String, String)> {
    let mut parameters = Vec::new();
    let mut rest = header.split_once(';').map_or("", |(_, rest)| rest);
    while let Some((key, value)) = rest.split_once('=') {
        let value = value.trim_start();
        let mut text = String::new();
        if let Some(quoted) = value.strip_prefix('"') {
            let mut end = quoted.len();
            let mut characters = quoted.char_indices();
            while let Some((index, c)) = characters.next() {
                match c {
                    '"' => {
                        end = index;
                        break;
                    }
                    '\\' => text.extend(characters.next().map(|(_, c)| c)),
                    c => text.push(c),
                }
            }
            rest = quoted[end..].split_once(';').map_or("", |(_, rest)| rest);
        } else {
            let (unquoted, next) = value.split_once(';').unwrap_or((value, ""));
            text.push_str(unquoted.trim());
            rest = next;
        }
        // A parameter without value may come before this one.
        let key = key.rsplit(';').next().unwrap_or(key).trim();
        parameters.push((key.to_owned(), text));
    }
    parameters
}

/// Content of a `data:` address, with its type.
pub fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let (head, body) = url.strip_prefix("data:")?.split_once(',')?;
    let body = percent_decode_bytes(body);
    match head.strip_suffix(";base64") {
        Some(kind) => Some((
            kind.to_owned(),
            decode_base64(std::str::from_utf8(&body).ok()?)?,
        )),
        None => Some((head.to_owned(), body)),
    }
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=').as_bytes();
    let mut decoded = Vec::with_capacity(text.len() / 4 * 3 + 2);
    let (mut buffer, mut bits) = (0u32, 0);
    for &c in text {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            decoded.push((buffer >> bits) as u8);
        }
    }
    Some(decoded)
}

/// Name for the file at `url`, with an extension matching its type if it has none.
pub fn name_from_url(url: &Url, content_type: &str) -> String {
    let segment = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|segment| !segment.is_empty())
        .map(percent_decode);
    let name = segment.unwrap_or_else(|| url.host_str().unwrap_or("download").to_owned() + ".");
    name_from_type(&name, content_type)
}

/// Adds the extension of this type to a name without any.
pub fn name_from_type(name: &str, content_type: &str) -> String {
    let has_extension = name
        .rsplit_once('.')
        .is_some_and(|(_, extension)| (1..=5).contains(&extension.len()));
    match extension_of(content_type) {
        Some(extension) if !has_extension => {
            format!("{}.{extension}", name.trim_end_matches('.'))
        }
        _ => name.to_owned(),
    }
}

fn extension_of(content_type: &str) -> Option<&'static str> {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    Some(match kind.to_ascii_lowercase().as_str() {
        "text/html" | "application/xhtml+xml" => "html",
        "text/plain" => "txt",
        "text/csv" => "csv",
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
    String::from_utf8_lossy(&percent_decode_bytes(text)).into_owned()
}

fn percent_decode_bytes(text: &str) -> Vec<u8> {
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
    decoded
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
    fn names_come_from_the_server() {
        for (header, expected) in [
            ("attachment", None),
            ("attachment; filename=report.pdf", Some("report.pdf")),
            (
                "attachment; filename=\"a;b \\\"c\\\".txt\"; size=3",
                Some("a;b \"c\".txt"),
            ),
            ("attachment; foo; FileName = \"x.zip\"", Some("x.zip")),
            (
                "attachment; filename=\"ete.txt\"; filename*=UTF-8''%C3%A9t%C3%A9.txt",
                Some("été.txt"),
            ),
            (
                "attachment; filename*=other''x; filename=\"y.txt\"",
                Some("y.txt"),
            ),
            ("attachment; filename=\"été.txt\"", Some("été.txt")),
            ("attachment; filename=\"unfinished", Some("unfinished")),
            ("attachment; filename=\"\"", None),
        ] {
            let name = name_from_disposition(header.as_bytes());
            assert_eq!(name.as_deref(), expected, "{header}");
        }
        let latin = name_from_disposition(b"attachment; filename=\"\xe9.txt\"");
        assert_eq!(latin.as_deref(), Some("é.txt"));
    }

    #[test]
    fn data_addresses_are_decoded() {
        let decode = decode_data_url;
        let expected = Some(("text/plain".to_owned(), b"a b".to_vec()));
        assert_eq!(decode("data:text/plain,a%20b"), expected);
        assert_eq!(decode("data:text/plain;base64,YSBi"), expected);
        assert_eq!(decode("data:text/plain;base64,$$"), None);
        assert_eq!(decode_base64(""), Some(vec![]));
        assert_eq!(decode_base64("AP8QYQ=="), Some(vec![0, 255, 16, 97]));
    }

    fn directory(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("brisane-{name}-{}", std::process::id()))
    }

    fn finish(downloads: &Downloads, index: usize) -> Result<PathBuf, String> {
        let start = Instant::now();
        loop {
            if let Some(outcome) = downloads.list[index].outcome() {
                return outcome.result;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "stuck");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn files(directory: &Path) -> usize {
        fs::read_dir(directory).expect("directory").count()
    }

    #[test]
    fn existing_files_are_kept() {
        let directory = directory("save");
        let mut downloads = Downloads::default();
        let mut save = |content: &'static [u8]| {
            let (into, size) = (Some(directory.clone()), content.len() as u64);
            downloads.start(into, "a.txt", Some(size), Box::new(content), || {});
            finish(&downloads, downloads.list.len() - 1).expect("save")
        };
        let first = save(b"one");
        let second = save(b"two");
        assert_eq!(fs::read(&first).expect("read"), b"one");
        assert_eq!(fs::read(&second).expect("read"), b"two");
        assert!(second.ends_with("a (1).txt"));
        assert_eq!(files(&directory), 2);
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

    /// Never ends.
    struct Stalled;

    impl Read for Stalled {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            thread::sleep(Duration::from_millis(5));
            Err(io::ErrorKind::WouldBlock.into())
        }
    }

    #[test]
    fn nothing_is_left_of_an_unfinished_file() {
        let directory = directory("partial");
        let mut downloads = Downloads::default();
        let into = Some(directory.clone());
        downloads.start(
            into.clone(),
            "short",
            Some(9),
            Box::new(&b"short"[..]),
            || {},
        );
        assert!(finish(&downloads, 0).is_err());
        downloads.start(into, "stalled", None, Box::new(Stalled), || {});
        let start = Instant::now();
        while files(&directory) == 0 {
            assert!(start.elapsed() < Duration::from_secs(10), "not started");
        }
        assert!(downloads.list[1].outcome().is_none());
        drop(downloads);
        assert_eq!(files(&directory), 0);
        fs::remove_dir_all(directory).expect("clean up");
    }
}
