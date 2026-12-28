//! Favorites and history of the user, and the addresses suggested from them.
//!
//! Everything stays on this computer: nothing is sent anywhere while typing.

use std::cmp::Reverse;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::engine::validate_url;
use crate::private_file::{Encryption, PrivateFile};

/// To change with the formats.
const FAVORITES_HEADER: &str = "brisane favorites 1";
const HISTORY_HEADER: &str = "brisane history 1";
const MAX_VISITS: usize = 5000;
const DAY: u64 = 24 * 60 * 60;
/// Visits older than this are forgotten, in seconds.
const MAX_AGE: u64 = 90 * DAY;
/// Some sites put whole documents in their addresses.
const MAX_URL_LENGTH: usize = 2000;
const MAX_TITLE_LENGTH: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub url: String,
    /// Chosen by the site: always to be displayed along with the address.
    pub title: String,
}

impl Page {
    /// `None` if the address is not the one of a site.
    fn new(url: &str, title: &str) -> Option<Self> {
        let title = title.replace(char::is_control, " ");
        Some(Self {
            url: clean_url(url)?,
            title: title.trim().chars().take(MAX_TITLE_LENGTH).collect(),
        })
    }

    /// Whether every word is somewhere in the title or in the address. Words are in lowercase.
    fn contains(&self, words: &[String]) -> bool {
        let text = format!("{} {}", short_url(&self.url), self.title).to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    pub page: Page,
    pub count: u32,
    /// Time of the last one, in seconds since 1970.
    pub last: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub page: Page,
    pub is_favorite: bool,
}

/// Something done in this window that is not in the file yet.
#[derive(Clone, Debug)]
enum Change {
    Visit { page: Page, time: u64 },
    Title(Page),
    Remove(String),
}

/// Favorites are written as soon as they change, and the history from time to time.
#[derive(Debug, Default)]
pub struct Library {
    favorites: Vec<Page>,
    /// Most recent first.
    history: Vec<Visit>,
    changes: Vec<Change>,
    favorites_file: Option<PrivateFile>,
    history_file: Option<PrivateFile>,
    /// When the history was written, as of the last time it was read.
    history_seen: Option<SystemTime>,
    revision: u64,
}

impl Library {
    /// Without `with_history`, for private windows, the pages visited before are not even read.
    pub fn open(directory: &Path, with_history: bool) -> Self {
        let mut library = Self::default();
        match PrivateFile::open(directory, "favorites", Encryption::IfAvailable) {
            Ok(file) => library.favorites_file = Some(file),
            Err(error) => eprintln!("brisane: cannot keep the favorites: {error}"),
        }
        library.reload_favorites();
        if with_history {
            match PrivateFile::open(directory, "history", Encryption::Required) {
                Ok(file) => library.history_file = Some(file),
                Err(error) => eprintln!("brisane: cannot keep the history: {error}"),
            }
            if let Err(error) = library.save_history() {
                eprintln!("brisane: cannot read the history: {error}");
            }
        }
        library
    }

    /// In the order they were added.
    pub fn favorites(&self) -> &[Page] {
        &self.favorites
    }

    /// Most recent first.
    pub fn history(&self) -> &[Visit] {
        &self.history
    }

    /// Changes along with the content.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the page can be added to the favorites.
    pub fn is_page(url: &str) -> bool {
        clean_url(url).is_some()
    }

    pub fn is_favorite(&self, url: &str) -> bool {
        clean_url(url).is_some_and(|url| self.favorites.iter().any(|page| page.url == url))
    }

    /// Does nothing if the page is already there.
    pub fn add_favorite(&mut self, url: &str, title: &str) -> io::Result<()> {
        let page = Page::new(url, title).ok_or(io::ErrorKind::InvalidInput)?;
        self.change_favorites(|favorites| {
            if favorites.iter().all(|other| other.url != page.url) {
                favorites.push(page);
            }
        })
    }

    pub fn remove_favorite(&mut self, url: &str) -> io::Result<()> {
        let url = clean_url(url).ok_or(io::ErrorKind::InvalidInput)?;
        self.change_favorites(|favorites| favorites.retain(|page| page.url != url))
    }

    /// Applied to the content of the file, as another window may have changed it. A file that cannot
    /// be read is left alone: it may be the only copy.
    fn change_favorites(&mut self, change: impl FnOnce(&mut Vec<Page>)) -> io::Result<()> {
        if let Some(file) = &self.favorites_file {
            let _lock = file.lock()?;
            let mut favorites = read_favorites(file)?;
            change(&mut favorites);
            file.write(&favorites_to_text(&favorites))?;
            self.favorites = favorites;
        } else {
            change(&mut self.favorites);
        }
        self.revision += 1;
        Ok(())
    }

    /// Takes the changes of the other windows into account.
    pub fn reload_favorites(&mut self) {
        let Some(file) = &self.favorites_file else {
            return;
        };
        match read_favorites(file) {
            Ok(favorites) if favorites != self.favorites => {
                self.favorites = favorites;
                self.revision += 1;
            }
            Ok(_) => {}
            Err(error) => eprintln!("brisane: cannot read the favorites: {error}"),
        }
    }

    /// Ignores what is not the page of a site.
    pub fn record_visit(&mut self, url: &str, title: &str) {
        if let Some(page) = Page::new(url, title) {
            self.change_history(Change::Visit { page, time: now() });
        }
    }

    /// Pages often change their title after being loaded.
    pub fn update_title(&mut self, url: &str, title: &str) {
        if let Some(page) = Page::new(url, title) {
            self.change_history(Change::Title(page));
        }
    }

    pub fn remove_visit(&mut self, url: &str) {
        self.change_history(Change::Remove(url.to_owned()));
    }

    fn change_history(&mut self, change: Change) {
        apply(&mut self.history, &change);
        sort(&mut self.history);
        if self.history_file.is_some() {
            self.changes.push(change);
        }
        self.revision += 1;
    }

    /// Writes what was done in this window, and reads what was done in the others.
    pub fn save_history(&mut self) -> io::Result<()> {
        let Some(file) = &self.history_file else {
            return Ok(());
        };
        if self.changes.is_empty() && file.modified() == self.history_seen {
            return Ok(());
        }
        let _lock = file.lock()?;
        let mut history = match file.read() {
            // Lost for good, but not important enough to stop there.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => Vec::new(),
            text => text?.map(|text| parse_history(&text)).unwrap_or_default(),
        };
        if !self.changes.is_empty() {
            for change in &self.changes {
                apply(&mut history, change);
            }
            sort(&mut history);
            file.write(&history_to_text(&history))?;
            self.changes.clear();
        }
        self.history_seen = file.modified();
        self.history = history;
        self.revision += 1;
        Ok(())
    }

    pub fn clear_history(&mut self) -> io::Result<()> {
        self.history.clear();
        self.changes.clear();
        self.revision += 1;
        if let Some(file) = &self.history_file {
            let _lock = file.lock()?;
            file.remove()?;
            self.history_seen = None;
        }
        Ok(())
    }

    /// Pages matching what is being typed in the address bar, best ones first.
    pub fn suggest(&self, text: &str, limit: usize) -> Vec<Suggestion> {
        let text = text.trim().to_lowercase();
        // The user asked for a web search.
        if text.starts_with('?') {
            return Vec::new();
        }
        let start = short_url(&text);
        let words = words(start);
        if words.is_empty() {
            return Vec::new();
        }
        let now = now();
        let mut found: Vec<(u64, Suggestion)> = Vec::new();
        for page in &self.favorites {
            if page.contains(&words) {
                let visit = self.history.iter().find(|visit| visit.page.url == page.url);
                let score = 1000 + visit.map_or(0, |visit| habit(visit, now));
                let suggestion = Suggestion {
                    page: page.clone(),
                    is_favorite: true,
                };
                found.push((score, suggestion));
            }
        }
        for visit in &self.history {
            let is_favorite = |url: &str| self.favorites.iter().any(|page| page.url == url);
            if visit.page.contains(&words) && !is_favorite(&visit.page.url) {
                let suggestion = Suggestion {
                    page: visit.page.clone(),
                    is_favorite: false,
                };
                found.push((habit(visit, now), suggestion));
            }
        }
        for (score, suggestion) in &mut found {
            // The user is most likely typing the name of the site.
            if short_url(&suggestion.page.url)
                .to_lowercase()
                .starts_with(start)
            {
                *score += 3000;
            }
        }
        // For the same score, the shortest address is often the home page.
        found.sort_by_key(|(score, suggestion)| (Reverse(*score), suggestion.page.url.len()));
        found.truncate(limit);
        found
            .into_iter()
            .map(|(_, suggestion)| suggestion)
            .collect()
    }
}

/// Keeps the pages containing every word of `text`.
pub fn search<'a, T>(
    items: impl IntoIterator<Item = &'a T>,
    page: impl Fn(&T) -> &Page,
    text: &str,
) -> Vec<&'a T> {
    let words = words(&text.to_lowercase());
    items
        .into_iter()
        .filter(|item| page(item).contains(&words))
        .collect()
}

/// How long ago something happened, given in seconds since 1970.
pub fn age(time: u64) -> String {
    let seconds = now().saturating_sub(time);
    match seconds {
        0..60 => "now".to_owned(),
        60..3600 => format!("{} min", seconds / 60),
        3600..DAY => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / DAY),
    }
}

/// Between 0 and 2000, depending on how often and how recently the page was visited.
fn habit(visit: &Visit, now: u64) -> u64 {
    let weight = match now.saturating_sub(visit.last) / DAY {
        0..4 => 100,
        4..14 => 70,
        14..31 => 50,
        _ => 30,
    };
    u64::from(visit.count.min(20)) * weight
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// Without what users rarely type.
fn short_url(url: &str) -> &str {
    let url = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    url.strip_prefix("www.").unwrap_or(url)
}

/// `None` if it is not the address of a site. Never keeps the passwords some addresses contain.
fn clean_url(url: &str) -> Option<String> {
    let mut url = validate_url(url).ok()?;
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(String::from(url)).filter(|url| url.len() <= MAX_URL_LENGTH)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn find<'a>(history: &'a mut [Visit], url: &str) -> Option<&'a mut Visit> {
    history.iter_mut().find(|visit| visit.page.url == url)
}

fn apply(history: &mut Vec<Visit>, change: &Change) {
    match change {
        Change::Visit { page, time } => match find(history, &page.url) {
            Some(visit) => {
                visit.count = visit.count.saturating_add(1);
                visit.last = visit.last.max(*time);
                if !page.title.is_empty() {
                    visit.page.title.clone_from(&page.title);
                }
            }
            None => history.push(Visit {
                page: page.clone(),
                count: 1,
                last: *time,
            }),
        },
        Change::Title(page) => {
            if let Some(visit) = find(history, &page.url) {
                visit.page.title.clone_from(&page.title);
            }
        }
        Change::Remove(url) => history.retain(|visit| visit.page.url != *url),
    }
}

fn sort(history: &mut Vec<Visit>) {
    let oldest = now().saturating_sub(MAX_AGE);
    history.retain(|visit| visit.last >= oldest);
    history.sort_by_key(|visit| Reverse(visit.last));
    history.truncate(MAX_VISITS);
}

fn read_favorites(file: &PrivateFile) -> io::Result<Vec<Page>> {
    match file.read()? {
        Some(text) => parse_favorites(&text)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file from another version")),
        None => Ok(Vec::new()),
    }
}

/// Neither addresses nor titles can contain a tab or a line break, see [`Page::new`].
fn favorites_to_text(favorites: &[Page]) -> String {
    let mut text = format!("{FAVORITES_HEADER}\n");
    for page in favorites {
        text += &format!("{}\t{}\n", page.url, page.title);
    }
    text
}

fn parse_favorites(text: &str) -> Option<Vec<Page>> {
    let mut lines = text.lines();
    if lines.next() != Some(FAVORITES_HEADER) {
        return None;
    }
    let pages = lines.filter_map(|line| {
        let (url, title) = line.split_once('\t')?;
        Page::new(url, title)
    });
    Some(pages.collect())
}

fn history_to_text(history: &[Visit]) -> String {
    let mut text = format!("{HISTORY_HEADER}\n");
    for Visit { page, count, last } in history {
        text += &format!("{last}\t{count}\t{}\t{}\n", page.url, page.title);
    }
    text
}

fn parse_history(text: &str) -> Vec<Visit> {
    let mut lines = text.lines();
    if lines.next() != Some(HISTORY_HEADER) {
        return Vec::new();
    }
    let visits = lines.filter_map(|line| {
        let mut fields = line.splitn(4, '\t');
        Some(Visit {
            last: fields.next()?.parse().ok()?,
            count: fields.next()?.parse().ok()?,
            page: Page::new(fields.next()?, fields.next()?)?,
        })
    });
    let mut visits = visits.collect();
    sort(&mut visits);
    visits
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn urls<'a>(pages: impl IntoIterator<Item = &'a Page>) -> Vec<&'a str> {
        pages.into_iter().map(|page| page.url.as_str()).collect()
    }

    fn suggested(library: &Library, text: &str) -> Vec<String> {
        let suggestions = library.suggest(text, 5);
        suggestions
            .into_iter()
            .map(|found| found.page.url)
            .collect()
    }

    fn directory(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("brisane-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory
    }

    #[test]
    fn only_sites_are_kept_and_never_their_passwords() {
        let mut library = Library::default();
        for url in [
            "about:blank",
            "view-source:https://a.example/",
            "javascript:alert(1)",
            "file:///etc/passwd",
        ] {
            library.record_visit(url, "");
            assert!(library.add_favorite(url, "").is_err(), "{url}");
        }
        library.record_visit(&format!("https://a.example/{}", "a".repeat(5000)), "");
        assert!(library.history().is_empty());

        library.record_visit("https://name:secret@a.example/", "A");
        assert_eq!(library.history()[0].page.url, "https://a.example/");
    }

    #[test]
    fn visits_are_counted() {
        let mut library = Library::default();
        library.record_visit("https://a.example/", "A");
        library.record_visit("https://b.example/", "B");
        library.record_visit("https://a.example/", "");
        library.update_title("https://b.example/", "New B");
        library.update_title("https://unknown.example/", "Unknown");
        let mut found: Vec<_> = library
            .history()
            .iter()
            .map(|visit| (visit.page.title.as_str(), visit.count))
            .collect();
        found.sort_unstable();
        assert_eq!(found, [("A", 2), ("New B", 1)]);

        library.remove_visit("https://a.example/");
        assert_eq!(library.history().len(), 1);
        library.clear_history().expect("clear");
        assert!(library.history().is_empty());
    }

    #[test]
    fn the_name_of_a_site_comes_first() {
        let mut library = Library::default();
        for _ in 0..30 {
            library.record_visit("https://news.example/about-rust", "News about Rust");
        }
        library.record_visit("https://www.rust.example/learn", "Learn");
        library.record_visit("https://www.rust.example/", "Home");
        library
            .add_favorite("https://other.example/", "Rust things")
            .expect("add");
        let expected = [
            "https://www.rust.example/",
            "https://www.rust.example/learn",
            "https://news.example/about-rust",
            "https://other.example/",
        ];
        assert_eq!(suggested(&library, "Rust"), expected);
        assert_eq!(suggested(&library, "https://www.ru")[..2], expected[..2]);
        // Every word counts, in any order.
        assert_eq!(suggested(&library, "rust news"), expected[2..3]);
        for text in ["", "  ", "?rust", "nothing", "https://"] {
            assert!(suggested(&library, text).is_empty(), "{text:?}");
        }
        assert_eq!(library.suggest("example", 2).len(), 2);
    }

    #[test]
    fn a_favorite_is_only_suggested_once() {
        let mut library = Library::default();
        library.record_visit("https://a.example/", "A");
        library
            .add_favorite("https://a.example/", "A")
            .expect("add");
        library.add_favorite("https://a.example", "A").expect("add");
        assert_eq!(library.favorites().len(), 1);
        let suggestions = library.suggest("a.ex", 5);
        assert_eq!(suggestions.len(), 1);
        assert!(suggestions[0].is_favorite);
    }

    #[test]
    fn a_title_cannot_add_other_pages() {
        let page = Page::new("https://a.example/", "A\nhttps://evil.example/\tBank").expect("page");
        let favorites = [page.clone()];
        assert_eq!(
            parse_favorites(&favorites_to_text(&favorites)),
            Some(favorites.to_vec())
        );
        let history = [Visit {
            page,
            count: 3,
            last: now(),
        }];
        assert_eq!(parse_history(&history_to_text(&history)), history);
    }

    #[test]
    fn old_and_invalid_visits_are_dropped() {
        let (recent, old) = (now() - DAY, now() - MAX_AGE - DAY);
        let text = format!(
            "{HISTORY_HEADER}\n{old}\t9\thttps://old.example/\tOld\n\
             {recent}\t1\tfile:///secret\tFile\nx\n\
             {recent}\t1\thttps://a.example/\tA\n"
        );
        let history = parse_history(&text);
        assert_eq!(
            urls(history.iter().map(|visit| &visit.page)),
            ["https://a.example/"]
        );
        assert!(parse_history("other\n1\t1\thttps://a.example/\tA").is_empty());

        let mut many: Vec<_> = (0..MAX_VISITS as u64 + 10)
            .map(|index| Visit {
                page: Page::new(&format!("https://a.example/{index}"), "").expect("page"),
                count: 1,
                last: now() - index,
            })
            .collect();
        sort(&mut many);
        assert_eq!(many.len(), MAX_VISITS);
        assert_eq!(many[0].page.url, "https://a.example/0");
    }

    #[test]
    fn windows_share_their_favorites() {
        let directory = directory("favorites");
        let mut first = Library::open(&directory, true);
        let mut second = Library::open(&directory, false);
        first.add_favorite("https://a.example/", "A").expect("add");
        second.add_favorite("https://b.example/", "B").expect("add");
        first.reload_favorites();
        let expected = ["https://a.example/", "https://b.example/"];
        assert_eq!(urls(first.favorites()), expected);
        assert_eq!(urls(second.favorites()), expected);
        first.remove_favorite("https://a.example/").expect("remove");
        assert_eq!(
            urls(Library::open(&directory, false).favorites()),
            expected[1..]
        );

        // Better no new favorite than losing all of them.
        fs::write(directory.join("favorites.dat"), "damaged").expect("write");
        assert!(first.add_favorite("https://c.example/", "C").is_err());
        let content = fs::read(directory.join("favorites.dat")).expect("read");
        assert_eq!(content, b"damaged");
        fs::remove_dir_all(directory).expect("clean up");
    }

    #[cfg(windows)]
    #[test]
    fn windows_share_their_history() {
        let directory = directory("history");
        let mut first = Library::open(&directory, true);
        let mut second = Library::open(&directory, true);
        first.record_visit("https://secret.example/", "A");
        first.save_history().expect("save");
        second.record_visit("https://secret.example/", "A");
        second.record_visit("https://b.example/", "B");
        second.save_history().expect("save");
        first.save_history().expect("read again");
        assert_eq!(first.history(), second.history());
        let counts: u32 = first.history().iter().map(|visit| visit.count).sum();
        assert_eq!(counts, 3);

        let content = fs::read(directory.join("history.dat")).expect("read");
        assert!(!content.windows(6).any(|part| part == b"secret"));
        assert!(Library::open(&directory, false).history().is_empty());

        // The other window must not bring back what was cleared.
        first.clear_history().expect("clear");
        second.save_history().expect("save");
        assert!(second.history().is_empty());
        assert!(Library::open(&directory, true).history().is_empty());
        fs::remove_dir_all(directory).expect("clean up");
    }
}
