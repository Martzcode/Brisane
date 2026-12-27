//! Cookies kept between two launches, in an encrypted file.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process;

use super::http_cache::create_private_directory;
use crate::secret;

const FILE_NAME: &str = "cookies.dat";
const LOCK_NAME: &str = "cookies.lock";
/// To change with the format.
const HEADER: &str = "brisane cookies 1";

/// What tells a cookie apart from the others.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CookieKey {
    pub domain: String,
    pub path: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SavedCookie {
    /// Not to be sent to the subdomains.
    pub host_only: bool,
    /// Same format as the `Set-Cookie` header.
    pub text: String,
}

pub(super) type Cookies = BTreeMap<CookieKey, SavedCookie>;

/// File shared by every window, each of them being a program with its own cookies.
pub(super) struct CookieFile {
    directory: PathBuf,
    /// Content of the file, as far as this window knows.
    known: Cookies,
}

impl CookieFile {
    pub fn open(directory: &Path) -> io::Result<Self> {
        create_private_directory(directory)?;
        let mut file = Self {
            directory: directory.to_owned(),
            known: Cookies::new(),
        };
        let _lock = file.lock()?;
        file.known = file.read()?;
        Ok(file)
    }

    pub fn known(&self) -> &Cookies {
        &self.known
    }

    /// Only writes what changed in this window, to keep what the others saved in the meantime.
    pub fn save(&mut self, current: Cookies) -> io::Result<()> {
        if current == self.known {
            return Ok(());
        }
        let _lock = self.lock()?;
        let mut saved = self.read()?;
        merge(&mut saved, &self.known, &current);
        let content = secret::protect(to_text(&saved).as_bytes())?;
        // Written next to the file, then moved: it is never left half written.
        let temporary = self
            .directory
            .join(format!("{FILE_NAME}.{}", process::id()));
        fs::write(&temporary, content)?;
        fs::rename(&temporary, self.directory.join(FILE_NAME))?;
        self.known = current;
        Ok(())
    }

    pub fn remove(&mut self) -> io::Result<()> {
        let _lock = self.lock()?;
        self.known.clear();
        match fs::remove_file(self.directory.join(FILE_NAME)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn lock(&self) -> io::Result<File> {
        let lock = File::create(self.directory.join(LOCK_NAME))?;
        lock.lock()?;
        Ok(lock)
    }

    /// A file that cannot be decrypted is lost for good: start again without it.
    fn read(&self) -> io::Result<Cookies> {
        let content = match fs::read(self.directory.join(FILE_NAME)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Cookies::new()),
            content => content?,
        };
        let text = secret::unprotect(&content)
            .ok()
            .and_then(|content| String::from_utf8(content).ok());
        if text.is_none() {
            eprintln!("brisane: the saved cookies cannot be read");
        }
        Ok(text.map(|text| parse(&text)).unwrap_or_default())
    }
}

/// Applies to `saved` the differences between `before` and `after`.
fn merge(saved: &mut Cookies, before: &Cookies, after: &Cookies) {
    for key in before.keys().filter(|key| !after.contains_key(key)) {
        saved.remove(key);
    }
    for (key, cookie) in after {
        if before.get(key) != Some(cookie) {
            saved.insert(key.clone(), cookie.clone());
        }
    }
}

fn to_text(cookies: &Cookies) -> String {
    let mut text = format!("{HEADER}\n");
    for (key, cookie) in cookies {
        let scope = if cookie.host_only { "host" } else { "domain" };
        let fields = [scope, &key.domain, &key.path, &key.name, &cookie.text];
        // Sites choose these values: they must not be able to add another line.
        if !fields.iter().any(|field| field.contains(char::is_control)) {
            text += &fields.join("\t");
            text.push('\n');
        }
    }
    text
}

fn parse(text: &str) -> Cookies {
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Cookies::new();
    }
    lines
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\t');
            let host_only = fields.next()? == "host";
            let key = CookieKey {
                domain: fields.next()?.to_owned(),
                path: fields.next()?.to_owned(),
                name: fields.next()?.to_owned(),
            };
            let text = fields.next()?.to_owned();
            Some((key, SavedCookie { host_only, text }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookies(list: &[(&str, &str)]) -> Cookies {
        list.iter()
            .map(|(name, value)| {
                let key = CookieKey {
                    domain: "example.com".to_owned(),
                    path: "/".to_owned(),
                    name: (*name).to_owned(),
                };
                let cookie = SavedCookie {
                    host_only: name.len() % 2 == 0,
                    text: format!("{name}={value}; Path=/"),
                };
                (key, cookie)
            })
            .collect()
    }

    #[test]
    fn text_can_be_read_back() {
        let list = cookies(&[("a", "1"), ("bb", "x=y é"), ("", "nameless")]);
        assert_eq!(parse(&to_text(&list)), list);
        assert!(parse("").is_empty());
        assert!(parse("other\nhost\ta\t/\tb\tb=1").is_empty());
    }

    #[test]
    fn sites_cannot_add_cookies_to_others() {
        let list = cookies(&[("a", "1\nhost\tbank.example\t/\tb\tb=1"), ("c", "1")]);
        assert_eq!(parse(&to_text(&list)), cookies(&[("c", "1")]));
    }

    #[test]
    fn windows_keep_the_changes_of_the_others() {
        let before = cookies(&[("same", "1"), ("changed", "1"), ("removed", "1")]);
        // Another window signed in somewhere, and out of somewhere else.
        let mut saved = cookies(&[("changed", "1"), ("removed", "1"), ("other", "1")]);
        let after = cookies(&[("same", "1"), ("changed", "2"), ("new", "1")]);
        merge(&mut saved, &before, &after);
        let expected = cookies(&[("changed", "2"), ("other", "1"), ("new", "1")]);
        assert_eq!(saved, expected);
    }

    #[cfg(windows)]
    #[test]
    fn cookies_are_encrypted_and_survive_a_restart() {
        let directory = std::env::temp_dir().join(format!("brisane-cookies-{}", process::id()));
        let _ = fs::remove_dir_all(&directory);
        let list = cookies(&[("session", "secret")]);
        let mut file = CookieFile::open(&directory).expect("open");
        file.save(list.clone()).expect("save");
        let content = fs::read(directory.join(FILE_NAME)).expect("read");
        assert!(!content.windows(6).any(|part| part == b"secret"));

        let mut second = CookieFile::open(&directory).expect("open");
        assert_eq!(second.known(), &list);
        second.remove().expect("remove");
        // This window did not change anything since: it must not bring them back.
        file.save(list).expect("save");
        assert!(!directory.join(FILE_NAME).exists());

        fs::write(directory.join(FILE_NAME), "damaged").expect("write");
        assert!(
            CookieFile::open(&directory)
                .expect("open")
                .known()
                .is_empty()
        );
        fs::remove_dir_all(directory).expect("clean up");
    }
}
