//! Makes the processes of the pages end with the main one.
//!
//! They normally do it by themselves, but not if they are busy: they would then keep running
//! without any window. The main process holds a lock on a file, which the system releases when the
//! process ends, however it ends. The others just wait for that lock.
//!
//! The other way around, makes them end right away when they crash.

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use std::{env, io, process, thread};

const VARIABLE: &str = "BRISANE_LIFELINE";
const PREFIX: &str = "brisane-";
const SUFFIX: &str = ".lifeline";
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// To be called by the main process before it starts any thread.
pub fn hold() -> io::Result<()> {
    static LOCK: OnceLock<File> = OnceLock::new();
    remove_old_files();
    let path = env::temp_dir().join(format!("{PREFIX}{}{SUFFIX}", process::id()));
    let file = File::create(&path)?;
    file.try_lock().map_err(io::Error::from)?;
    // SAFETY: no other thread is running yet, so none can be reading the environment.
    unsafe { env::set_var(VARIABLE, &path) };
    let _ = LOCK.set(file);
    Ok(())
}

/// What the other processes have to watch.
pub struct Lifeline {
    path: PathBuf,
    file: io::Result<File>,
}

/// To be called by the other processes while they can still open files.
pub fn open() -> Option<Lifeline> {
    skip_error_report();
    let path = env::var_os(VARIABLE).map(PathBuf::from)?;
    let file = File::open(&path);
    Some(Lifeline { path, file })
}

impl Lifeline {
    /// Ends the current process as soon as the main one is gone.
    pub fn follow(self) {
        thread::spawn(move || {
            if let Ok(file) = self.file
                && file.lock().is_ok()
            {
                drop(file);
                // Refused in the sandbox of Linux: a later start does it.
                let _ = fs::remove_file(&self.path);
            }
            exit_now();
        });
    }
}

/// `process::exit` first cleans up what the script engine may still be using in another thread,
/// which can block forever.
fn exit_now() -> ! {
    unsafe extern "C" {
        fn _exit(code: i32) -> !;
    }
    // SAFETY: always available, and nothing runs in this process afterwards.
    unsafe { _exit(0) }
}

/// Windows keeps a process that crashed for many seconds, to write its memory in a report. The tab
/// looks stuck in the meantime, and this memory can hold private data of the user.
fn skip_error_report() {
    #[cfg(windows)]
    {
        const SEM_FAILCRITICALERRORS: u32 = 1;
        const SEM_NOGPFAULTERRORBOX: u32 = 2;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // SAFETY: only takes flags, and is always available.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    }
}

/// Nobody is left to remove the file of a program that ended normally. Recent ones are kept: they
/// may belong to a program that is just starting, and has not locked its own yet.
fn remove_old_files() {
    let Ok(files) = fs::read_dir(env::temp_dir()) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        let is_ours = name
            .to_str()
            .is_some_and(|name| name.starts_with(PREFIX) && name.ends_with(SUFFIX));
        let is_old = || {
            let modified = file.metadata().and_then(|data| data.modified());
            modified.is_ok_and(|date| date.elapsed().is_ok_and(|age| age > MAX_AGE))
        };
        if is_ours && is_old() && File::open(file.path()).is_ok_and(|file| file.try_lock().is_ok())
        {
            let _ = fs::remove_file(file.path());
        }
    }
}
