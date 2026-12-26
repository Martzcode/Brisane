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

/// Exclusive access to the cache, until dropped.
pub(super) struct HttpCacheFiles {
    pub database: PathBuf,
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
        match File::create_new(&database) {
            Ok(mut file) => file.write_all(EMPTY_DATABASE)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        Ok(Some(Self {
            database,
            _lock: lock,
        }))
    }
}

/// The cache tells which sites were visited: keep it from the other users of the machine. On
/// Windows, the profile of the user is already private.
fn create_private_directory(directory: &Path) -> io::Result<()> {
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
        drop(second);
        fs::remove_dir_all(directory).expect("clean up");
    }
}
