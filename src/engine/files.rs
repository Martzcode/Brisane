//! Files exchanged with the pages.

use std::fmt;
use std::io::Read;

/// Content of a file to save, as it arrives. Meant to be read from another thread: reading waits
/// for the network, and fails with [`std::io::ErrorKind::WouldBlock`] from time to time when nothing
/// arrives. Dropping it interrupts the download.
pub struct Content(pub Box<dyn Read + Send>);

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Content")
    }
}

/// A page asking the user to choose files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileRequest {
    /// Extensions to show first, without the dot. Any file if empty. They only have letters and
    /// digits, and the user may choose something else.
    pub extensions: Vec<String>,
    pub multiple: bool,
}
