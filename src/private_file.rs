//! Files shared by every window, each of them being a program of its own.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{io, process};

use crate::secret;
use crate::storage::create_private_directory;

/// What to do on the systems where files cannot be encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encryption {
    Required,
    /// Only the directory protects the file: other users cannot open it.
    IfAvailable,
}

/// Text file in a directory only this user can open, encrypted if the system allows it.
#[derive(Debug)]
pub(crate) struct PrivateFile {
    directory: PathBuf,
    /// Without extension.
    name: &'static str,
    encryption: Encryption,
}

impl PrivateFile {
    pub fn open(directory: &Path, name: &'static str, encryption: Encryption) -> io::Result<Self> {
        if encryption == Encryption::Required && !secret::AVAILABLE {
            return Err(io::ErrorKind::Unsupported.into());
        }
        create_private_directory(directory)?;
        Ok(Self {
            directory: directory.to_owned(),
            name,
            encryption,
        })
    }

    /// Keeps the other windows out until the result is dropped. To be held from the reading to the
    /// writing, so as not to lose what they save.
    pub fn lock(&self) -> io::Result<File> {
        let lock = File::create(self.directory.join(format!("{}.lock", self.name)))?;
        lock.lock()?;
        Ok(lock)
    }

    /// `None` if there is no file. The error is `InvalidData` if it cannot be decrypted.
    pub fn read(&self) -> io::Result<Option<String>> {
        let content = match fs::read(self.path()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            content => content?,
        };
        let content = if self.is_encrypted() {
            secret::unprotect(&content)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        } else {
            content
        };
        String::from_utf8(content)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn write(&self, text: &str) -> io::Result<()> {
        // Written next to the file, then moved: it is never left half written.
        let temporary = self
            .directory
            .join(format!("{}.dat.{}", self.name, process::id()));
        if self.is_encrypted() {
            fs::write(&temporary, secret::protect(text.as_bytes())?)?;
        } else {
            fs::write(&temporary, text)?;
        }
        fs::rename(&temporary, self.path())
    }

    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_file(self.path()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Tells whether another window wrote the file.
    pub fn modified(&self) -> Option<SystemTime> {
        fs::metadata(self.path()).ok()?.modified().ok()
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join(format!("{}.dat", self.name))
    }

    fn is_encrypted(&self) -> bool {
        self.encryption == Encryption::Required || secret::AVAILABLE
    }
}
