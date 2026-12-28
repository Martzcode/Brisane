//! The window of the system to choose files.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use crate::engine::FileRequest;

/// `None` if the user changed their mind.
pub type Answer = io::Result<Option<Vec<PathBuf>>>;

pub type Opener = fn(&FileRequest, Box<dyn FnOnce() + Send>) -> Receiver<Answer>;

/// Opens the window in front of the current one. `wake` is called once the answer is there.
pub fn open(request: &FileRequest, wake: Box<dyn FnOnce() + Send>) -> Receiver<Answer> {
    let (sender, receiver) = channel();
    let request = request.clone();
    let owner = system::active_window();
    // Pages keep running in the meantime.
    thread::spawn(move || {
        let _ = sender.send(system::choose(&request, owner));
        wake();
    });
    receiver
}

/// `*.png;*.jpg`. The extensions only have letters and digits.
#[cfg(not(target_os = "macos"))]
fn patterns(request: &FileRequest, separator: &str) -> String {
    let patterns = request.extensions.iter().map(|text| format!("*.{text}"));
    patterns.collect::<Vec<_>>().join(separator)
}

#[cfg(windows)]
mod system {
    use std::ffi::{OsString, c_void};
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    use super::{Answer, patterns};
    use crate::engine::FileRequest;

    /// `OPENFILENAMEW`.
    #[repr(C)]
    struct OpenFileName {
        size: u32,
        owner: *mut c_void,
        instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        custom_filter_size: u32,
        filter_index: u32,
        file: *mut u16,
        file_size: u32,
        file_title: *mut u16,
        file_title_size: u32,
        initial_directory: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        default_extension: *const u16,
        custom_data: isize,
        hook: *mut c_void,
        template_name: *const u16,
        reserved: *mut c_void,
        reserved_size: u32,
        extended_flags: u32,
    }

    const HIDE_READ_ONLY: u32 = 0x4;
    const KEEP_CURRENT_DIRECTORY: u32 = 0x8;
    const ALLOW_MULTIPLE: u32 = 0x200;
    const FILE_MUST_EXIST: u32 = 0x1000;
    const EXPLORER: u32 = 0x8_0000;
    const APARTMENT_THREADED: u32 = 0x2;
    /// In UTF-16 units, for the names of every chosen file.
    const BUFFER_SIZE: usize = 64 * 1024;

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(options: *mut OpenFileName) -> i32;
        fn CommDlgExtendedError() -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> *mut c_void;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
        fn CoUninitialize();
    }

    /// Window of the calling thread, kept as a number to go to another one.
    pub fn active_window() -> usize {
        // SAFETY: takes nothing, and may return null.
        unsafe { GetActiveWindow() as usize }
    }

    pub fn choose(request: &FileRequest, owner: usize) -> Answer {
        let mut filter = String::new();
        if !request.extensions.is_empty() {
            filter = format!("Accepted files\0{}\0", patterns(request, ";"));
        }
        filter.push_str("All files\0*.*\0\0");
        let filter: Vec<u16> = filter.encode_utf16().collect();
        let mut buffer = vec![0u16; BUFFER_SIZE];
        let mut flags = EXPLORER | FILE_MUST_EXIST | HIDE_READ_ONLY | KEEP_CURRENT_DIRECTORY;
        if request.multiple {
            flags |= ALLOW_MULTIPLE;
        }
        let mut options = OpenFileName {
            size: size_of::<OpenFileName>() as u32,
            owner: owner as *mut c_void,
            instance: null_mut(),
            filter: filter.as_ptr(),
            custom_filter: null_mut(),
            custom_filter_size: 0,
            filter_index: 1,
            file: buffer.as_mut_ptr(),
            file_size: BUFFER_SIZE as u32,
            file_title: null_mut(),
            file_title_size: 0,
            initial_directory: null(),
            title: null(),
            flags,
            file_offset: 0,
            file_extension: 0,
            default_extension: null(),
            custom_data: 0,
            hook: null_mut(),
            template_name: null(),
            reserved: null_mut(),
            reserved_size: 0,
            extended_flags: 0,
        };
        // SAFETY: this thread was just created and has no other use. The filter ends with two
        // zeros, and both buffers live until the call returns, with their actual size.
        let (is_chosen, error) = unsafe {
            let is_ready = CoInitializeEx(null_mut(), APARTMENT_THREADED) >= 0;
            let is_chosen = GetOpenFileNameW(&mut options) != 0;
            let error = CommDlgExtendedError();
            if is_ready {
                CoUninitialize();
            }
            (is_chosen, error)
        };
        match (is_chosen, error) {
            (true, _) => Ok(Some(parse(&buffer))),
            (false, 0) => Ok(None),
            (false, code) => Err(io::Error::other(format!("error {code:#x}"))),
        }
    }

    /// Either one path, or a directory followed by the names of the files in it.
    fn parse(buffer: &[u16]) -> Vec<PathBuf> {
        let mut parts = buffer
            .split(|unit| *unit == 0)
            .take_while(|part| !part.is_empty())
            .map(|part| PathBuf::from(OsString::from_wide(part)));
        let Some(first) = parts.next() else {
            return Vec::new();
        };
        let files: Vec<PathBuf> = parts.map(|name| first.join(name)).collect();
        if files.is_empty() { vec![first] } else { files }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn chosen_files_are_read() {
            let read = |text: &str| parse(&text.encode_utf16().collect::<Vec<_>>());
            assert_eq!(read("C:\\a.txt\0\0"), [PathBuf::from("C:\\a.txt")]);
            let expected = [PathBuf::from("C:\\é\\a b"), PathBuf::from("C:\\é\\c")];
            assert_eq!(read("C:\\é\0a b\0c\0\0"), expected);
            assert!(read("\0\0").is_empty());
        }
    }
}

/// Linux has no such window of its own: these programs come with most desktops.
#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::ffi::OsString;
    use std::io;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::process::Command;

    use super::{Answer, patterns};
    use crate::engine::FileRequest;

    pub fn active_window() -> usize {
        0
    }

    pub fn choose(request: &FileRequest, _owner: usize) -> Answer {
        for mut command in [zenity(request), kdialog(request)] {
            let output = match command.output() {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                output => output?,
            };
            if !output.status.success() {
                return Ok(None);
            }
            let files = output.stdout.split(|byte| *byte == b'\n');
            let files = files.filter(|name| !name.is_empty());
            let to_path = |name: &[u8]| PathBuf::from(OsString::from_vec(name.to_vec()));
            return Ok(Some(files.map(to_path).collect()));
        }
        Err(io::Error::other("install zenity or kdialog first"))
    }

    fn zenity(request: &FileRequest) -> Command {
        let mut command = Command::new("zenity");
        command.args(["--file-selection", "--separator=\n"]);
        if request.multiple {
            command.arg("--multiple");
        }
        if !request.extensions.is_empty() {
            let accepted = patterns(request, " ");
            command.arg(format!("--file-filter=Accepted files | {accepted}"));
            command.arg("--file-filter=All files | *");
        }
        command
    }

    fn kdialog(request: &FileRequest) -> Command {
        let mut command = Command::new("kdialog");
        if request.multiple {
            command.args(["--multiple", "--separate-output"]);
        }
        command.args(["--getopenfilename", "."]);
        if !request.extensions.is_empty() {
            let accepted = patterns(request, " ");
            command.arg(format!("{accepted}|Accepted files\n*|All files"));
        }
        command
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::Answer;
    use crate::engine::FileRequest;

    pub fn active_window() -> usize {
        0
    }

    pub fn choose(_request: &FileRequest, _owner: usize) -> Answer {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}
