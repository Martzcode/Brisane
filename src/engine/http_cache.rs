//! Files of the persistent HTTP cache.
//!
//! Servo can keep downloaded files in an SQLite database, but the table it creates makes it read
//! the whole database again for every file it saves. It uses an existing table as is, so give it
//! one with an index. `empty_http_cache.sqlite3` was created with:
//!
//! ```sql
//! PRAGMA journal_mode = WAL;
//! CREATE TABLE "disk_cache" (
//!     "key" text NOT NULL PRIMARY KEY,
//!     "size" integer NOT NULL,
//!     "insertion_timestamp" integer NOT NULL,
//!     "data" blob NOT NULL
//! );
//! CREATE INDEX "disk_cache_size" ON "disk_cache" ("size");
//! ```

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const EMPTY_DATABASE: &[u8] = include_bytes!("empty_http_cache.sqlite3");
/// The number has to change when Servo changes the format of what it stores.
const DATABASE_NAME: &str = "http-cache-1.sqlite3";
const LOCK_NAME: &str = "http-cache.lock";
const CLEAR_NAME: &str = "http-cache.clear";

/// Exclusive access to the cache, until dropped.
pub(super) struct HttpCacheFiles {
    pub database: PathBuf,
    clear_mark: PathBuf,
    _lock: File,
}

impl HttpCacheFiles {
    /// Returns `None` if another instance is using the cache: Servo assumes it is alone.
    pub fn open(directory: &Path) -> io::Result<Option<Self>> {
        create_private_directory(directory)?;
        let lock = File::create(directory.join(LOCK_NAME))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
        let database = directory.join(DATABASE_NAME);
        let clear_mark = directory.join(CLEAR_NAME);
        if clear_mark.exists() {
            remove_database(&database)?;
            fs::remove_file(&clear_mark)?;
        }
        match File::create_new(&database) {
            Ok(mut file) => file.write_all(EMPTY_DATABASE)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        Ok(Some(Self {
            database,
            clear_mark,
            _lock: lock,
        }))
    }
}

impl HttpCacheFiles {
    /// Servo can empty the database, but SQLite leaves the content readable in its file, which
    /// cannot be removed while in use. Do it the next time.
    pub fn clear_next_time(&self) -> io::Result<()> {
        File::create(&self.clear_mark).map(drop)
    }
}

fn remove_database(database: &Path) -> io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut path = database.as_os_str().to_owned();
        path.push(suffix);
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// The cache tells which sites were visited: keep it from the other users of the machine. On
/// Windows, the profile of the user is already private.
pub(super) fn create_private_directory(directory: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_has_a_single_user_at_a_time() {
        let directory = std::env::temp_dir().join(format!("brisane-cache-{}", std::process::id()));
        let first = HttpCacheFiles::open(&directory)
            .expect("open")
            .expect("free");
        assert!(first.database.is_file());
        assert!(HttpCacheFiles::open(&directory).expect("open").is_none());

        // The content survives the next opening.
        fs::write(&first.database, "content").expect("write");
        drop(first);
        let second = HttpCacheFiles::open(&directory)
            .expect("open")
            .expect("free");
        assert_eq!(fs::read(&second.database).expect("read"), b"content");

        // Unless it was cleared.
        second.clear_next_time().expect("clear");
        drop(second);
        let open = || {
            HttpCacheFiles::open(&directory)
                .expect("open")
                .expect("free")
        };
        let third = open();
        assert_eq!(fs::read(&third.database).expect("read"), EMPTY_DATABASE);
        assert!(!third.clear_mark.exists());
        drop(third);
        fs::remove_dir_all(directory).expect("clean up");
    }
}
