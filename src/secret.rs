//! Encryption of the files only this user may read.
//!
//! The key is kept by the system and tied to the session of the user: a copy of the file is
//! useless on another computer or account. It does not protect from programs run by this user.

use std::io;

/// Whether `protect` works on this system.
pub const AVAILABLE: bool = cfg!(windows);

#[cfg(windows)]
pub fn protect(content: &[u8]) -> io::Result<Vec<u8>> {
    windows::transform(content, windows::Direction::Protect)
}

/// Fails if the content was changed, or comes from someone else.
#[cfg(windows)]
pub fn unprotect(content: &[u8]) -> io::Result<Vec<u8>> {
    windows::transform(content, windows::Direction::Unprotect)
}

#[cfg(not(windows))]
pub fn protect(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(windows))]
pub fn unprotect(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::io;
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct Blob {
        size: u32,
        data: *mut u8,
    }

    /// `CryptProtectData` and `CryptUnprotectData` take the same arguments, except for the
    /// description, which is not used here.
    type Transform = unsafe extern "system" fn(
        input: *const Blob,
        description: *mut c_void,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            input: *const Blob,
            description: *mut c_void,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const Blob,
            description: *mut c_void,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    pub enum Direction {
        Protect,
        Unprotect,
    }

    pub fn transform(content: &[u8], direction: Direction) -> io::Result<Vec<u8>> {
        const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;
        let function: Transform = match direction {
            Direction::Protect => CryptProtectData,
            Direction::Unprotect => CryptUnprotectData,
        };
        let input = Blob {
            size: u32::try_from(content.len()).map_err(|_| io::ErrorKind::FileTooLarge)?,
            data: content.as_ptr().cast_mut(),
        };
        let mut output = Blob {
            size: 0,
            data: null_mut(),
        };
        // SAFETY: the input outlives the call, which only reads it, and the other pointers are
        // either optional or valid.
        let succeeded = unsafe {
            function(
                &input,
                null_mut(),
                null(),
                null_mut(),
                null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if succeeded == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.data.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: on success, the output is a buffer of this size, to be released by the caller.
        unsafe {
            let result = std::slice::from_raw_parts(output.data, output.size as usize).to_vec();
            LocalFree(output.data.cast());
            Ok(result)
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn content_can_be_read_back_but_not_changed() {
        let content = b"session=secret";
        let mut protected = protect(content).expect("protect");
        assert!(!protected.windows(6).any(|part| part == b"secret"));
        assert_eq!(unprotect(&protected).expect("unprotect"), content);

        let last = protected.len() - 1;
        protected[last] ^= 1;
        assert!(unprotect(&protected).is_err());
        assert!(unprotect(b"").is_err());
    }
}
