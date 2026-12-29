//! Runs the processes of the pages with as few rights as possible.
//!
//! On Windows, they run in an AppContainer: they cannot reach the files of the user, the network,
//! nor the other programs, and everything they need goes through the main process. Servo starts them
//! with the rights of the main one, so they start themselves again in the container. What stays
//! outside only waits, and never sees any content.
//!
//! On Linux, they give up their rights themselves: see `linux.rs`.

/// Argument of the processes that are already in the container.
pub const ARGUMENT: &str = "--sandboxed-content-process";

#[cfg(windows)]
pub use windows::{check, prepare, run};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use linux::{check, close_inherited_files, enter, prepare};

/// Instead of a connection, to end right away.
pub const CHECK: &str = "check";

/// To be called by the main process before Servo starts.
#[cfg(not(any(windows, all(target_os = "linux", target_arch = "x86_64"))))]
pub fn prepare() -> std::io::Result<()> {
    Ok(())
}

/// Fails if pages cannot run in their sandbox.
#[cfg(not(any(windows, all(target_os = "linux", target_arch = "x86_64"))))]
pub fn check() -> std::io::Result<()> {
    Ok(())
}

/// Pages have no sandbox on this system yet.
#[cfg(not(any(windows, all(target_os = "linux", target_arch = "x86_64"))))]
pub fn close_inherited_files() -> std::io::Result<()> {
    Ok(())
}

/// Pages have no sandbox on this system yet.
#[cfg(not(any(windows, all(target_os = "linux", target_arch = "x86_64"))))]
pub fn enter(token: &str) -> std::io::Result<String> {
    Ok(token.to_owned())
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    use super::{ARGUMENT, CHECK};

    /// Read by our version of `ipc-channel`, and by the processes of the pages.
    const SIDS_VARIABLE: &str = "IPC_CHANNEL_SANDBOX_SIDS";
    /// Each process has its own container, so that sites cannot reach each other. Windows keeps
    /// them from one start to the next: they are used again instead of adding new ones.
    const CONTAINERS: usize = 128;

    type Handle = *mut c_void;

    #[repr(C)]
    struct SecurityCapabilities {
        sid: Handle,
        capabilities: Handle,
        count: u32,
        reserved: u32,
    }

    /// `STARTUPINFOEXW`
    #[repr(C)]
    struct StartupInfo {
        size: u32,
        reserved: Handle,
        desktop: Handle,
        title: Handle,
        position: [u32; 7],
        flags: u32,
        show: u16,
        reserved_size: u16,
        reserved_data: Handle,
        streams: [Handle; 3],
        attributes: Handle,
    }

    #[repr(C)]
    struct ProcessInformation {
        process: Handle,
        thread: Handle,
        process_id: u32,
        thread_id: u32,
    }

    /// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`
    #[repr(C)]
    struct JobLimits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        minimum_working_set: usize,
        maximum_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
        io: [u64; 6],
        memory: [usize; 4],
    }

    #[link(name = "userenv")]
    unsafe extern "system" {
        fn CreateAppContainerProfile(
            name: *const u16,
            display_name: *const u16,
            description: *const u16,
            capabilities: Handle,
            count: u32,
            sid: *mut Handle,
        ) -> i32;
        fn DeriveAppContainerSidFromAppContainerName(name: *const u16, sid: *mut Handle) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertSidToStringSidW(sid: Handle, text: *mut *mut u16) -> i32;
        fn ConvertStringSidToSidW(text: *const u16, sid: *mut Handle) -> i32;
        fn FreeSid(sid: Handle) -> Handle;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn InitializeProcThreadAttributeList(
            list: Handle,
            count: u32,
            flags: u32,
            size: *mut usize,
        ) -> i32;
        fn UpdateProcThreadAttribute(
            list: Handle,
            flags: u32,
            attribute: usize,
            value: *const c_void,
            size: usize,
            previous: Handle,
            previous_size: Handle,
        ) -> i32;
        fn CreateProcessW(
            program: *const u16,
            command: *mut u16,
            process_attributes: Handle,
            thread_attributes: Handle,
            inherit_handles: i32,
            flags: u32,
            environment: Handle,
            directory: *const u16,
            startup: *const StartupInfo,
            information: *mut ProcessInformation,
        ) -> i32;
        fn CreateMutexW(attributes: Handle, owned: i32, name: *const u16) -> Handle;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            attributes: Handle,
            disposition: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn CreateJobObjectW(attributes: Handle, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            class: i32,
            information: *const c_void,
            size: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn ResumeThread(thread: Handle) -> u32;
        fn TerminateProcess(process: Handle, code: u32) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
        fn GetStdHandle(number: u32) -> Handle;
        fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
        fn LocalFree(memory: Handle) -> Handle;
    }

    fn container_name(number: usize) -> String {
        format!("Brisane.Page.{number}")
    }

    /// Identity of a container, whether it was already created or not.
    fn identity(name: &str) -> io::Result<String> {
        let name = wide(name);
        let mut sid = null_mut();
        let mut text = null_mut();
        // SAFETY: the name ends with a zero, as the text given by the system, and both are only
        // released once copied.
        unsafe {
            let result = DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid);
            if result != 0 {
                return Err(io::Error::from_raw_os_error(result));
            }
            let converted = check_call(ConvertSidToStringSidW(sid, &mut text));
            FreeSid(sid);
            converted?;
            let length = (0..).take_while(|&index| *text.add(index) != 0).count();
            let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Ok(result)
        }
    }

    /// Reserved until dropped, or until the current process ends.
    struct Container {
        name: String,
        lock: Handle,
    }

    impl Drop for Container {
        fn drop(&mut self) {
            // SAFETY: nothing else uses this handle.
            unsafe { CloseHandle(self.lock) };
        }
    }

    /// Finds a container that no page of any window is using.
    fn reserve_container() -> io::Result<Container> {
        const ERROR_ALREADY_EXISTS: i32 = 183;
        const PROFILE_ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;
        for number in 0..CONTAINERS {
            let name = container_name(number);
            let lock_name = wide(&format!(r"Local\{name}"));
            let wide_name = wide(&name);
            let description = wide("Web page opened in Brisane");
            let mut sid = null_mut();
            // SAFETY: every text ends with a zero and outlives the calls.
            let lock = unsafe { CreateMutexW(null_mut(), 0, lock_name.as_ptr()) };
            let error = io::Error::last_os_error();
            if lock.is_null() {
                continue;
            }
            let container = Container { name, lock };
            if error.raw_os_error() == Some(ERROR_ALREADY_EXISTS) {
                continue;
            }
            // SAFETY: as above.
            unsafe {
                let result = CreateAppContainerProfile(
                    wide_name.as_ptr(),
                    wide_name.as_ptr(),
                    description.as_ptr(),
                    null_mut(),
                    0,
                    &mut sid,
                );
                if result == 0 {
                    FreeSid(sid);
                } else if result != PROFILE_ALREADY_EXISTS {
                    return Err(io::Error::from_raw_os_error(result));
                }
            }
            return Ok(container);
        }
        Err(io::Error::other("too many pages"))
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn check_call(succeeded: i32) -> io::Result<()> {
        if succeeded == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// To be called by the main process before Servo starts, and before any thread.
    pub fn prepare() -> io::Result<()> {
        let sids: io::Result<Vec<String>> = (0..CONTAINERS)
            .map(|number| identity(&container_name(number)))
            .collect();
        // SAFETY: no other thread is running yet, so none can be reading the environment.
        unsafe { std::env::set_var(SIDS_VARIABLE, sids?.join(";")) };
        Ok(())
    }

    /// Fails if pages cannot run in their sandbox. Servo would wait for them forever.
    pub fn check() -> io::Result<()> {
        if std::env::var_os(SIDS_VARIABLE).is_none() {
            return Err(io::Error::other("it was not prepared"));
        }
        match run(CHECK)? {
            0 => Ok(()),
            code => Err(io::Error::other(format!("exit code {code:#x}"))),
        }
    }

    /// Runs this program again in the container, until it ends, and returns its exit code. The
    /// token tells where the main process waits for it.
    pub fn run(token: &str) -> io::Result<u32> {
        // Goes into a command line and the name of a pipe.
        if !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // First, as the main process is waiting: it goes on if this one fails afterwards.
        let connection = if token == CHECK {
            null_mut()
        } else {
            connect(token)?
        };
        let container = reserve_container()?;
        let sid = identity(&container.name)?;
        // SAFETY: the structures match the ones of Windows, and what they point to outlives the
        // calls.
        unsafe { start(&wide(&sid), connection) }
    }

    /// Opens the connection in the place of the page, which is not allowed to.
    fn connect(token: &str) -> io::Result<Handle> {
        const FILE_GENERIC_READ_WRITE: u32 = 0x0012_0089 | 0x0012_0116;
        const OPEN_EXISTING: u32 = 3;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        let name = wide(&format!(r"\\.\pipe\rust-ipc-{token}"));
        // SAFETY: the name ends with a zero, and the other pointers are optional.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_READ_WRITE,
                0,
                null_mut(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }

    unsafe fn start(sid_text: &[u16], connection: Handle) -> io::Result<u32> {
        const HANDLE_LIST: usize = 0x0002_0002;
        const MITIGATION_POLICY: usize = 0x0002_0007;
        const SECURITY_CAPABILITIES: usize = 0x0002_0009;
        const CHILD_PROCESS_POLICY: usize = 0x0002_000E;
        /// No library from other programs, from the network, nor written by a restricted process.
        static MITIGATIONS: u64 = 1 << 32 | 1 << 52 | 1 << 56 | 1 << 60;
        const CREATE_SUSPENDED: u32 = 0x4;
        const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
        const STARTF_USESTDHANDLES: u32 = 0x100;
        const INFINITE: u32 = u32::MAX;

        unsafe {
            let mut sid = null_mut();
            check_call(ConvertStringSidToSidW(sid_text.as_ptr(), &mut sid))?;
            // No capability at all: the network is one of them.
            let capabilities = SecurityCapabilities {
                sid,
                capabilities: null_mut(),
                count: 0,
                reserved: 0,
            };
            let no_child_process = 1_u32;

            // Only for the messages of debug builds. Besides them, only the connection is inherited.
            let mut streams = [-10_i32, -11, -12].map(|number| GetStdHandle(number as u32));
            let mut inherited: Vec<Handle> = Vec::new();
            for stream in &mut streams {
                let is_valid = !stream.is_null() && *stream as isize != -1;
                if is_valid && SetHandleInformation(*stream, 1, 1) != 0 {
                    if !inherited.contains(stream) {
                        inherited.push(*stream);
                    }
                } else {
                    *stream = null_mut();
                }
            }

            let argument = if connection.is_null() {
                CHECK.to_owned()
            } else {
                check_call(SetHandleInformation(connection, 1, 1))?;
                inherited.push(connection);
                (connection as isize).to_string()
            };

            let mut size = 0;
            InitializeProcThreadAttributeList(null_mut(), 4, 0, &mut size);
            let mut buffer = vec![0_u64; size / 8 + 1];
            let list: Handle = buffer.as_mut_ptr().cast();
            check_call(InitializeProcThreadAttributeList(list, 4, 0, &mut size))?;
            let set = |attribute, value: *const c_void, size| {
                let none = null_mut();
                check_call(UpdateProcThreadAttribute(
                    list, 0, attribute, value, size, none, none,
                ))
            };
            set(
                SECURITY_CAPABILITIES,
                (&raw const capabilities).cast(),
                size_of::<SecurityCapabilities>(),
            )?;
            set(
                CHILD_PROCESS_POLICY,
                (&raw const no_child_process).cast(),
                4,
            )?;
            set(MITIGATION_POLICY, (&raw const MITIGATIONS).cast(), 8)?;
            if !inherited.is_empty() {
                let size = inherited.len() * size_of::<Handle>();
                set(HANDLE_LIST, inherited.as_ptr().cast(), size)?;
            }

            let mut startup: StartupInfo = zeroed();
            startup.size = size_of::<StartupInfo>() as u32;
            startup.flags = STARTF_USESTDHANDLES;
            startup.streams = streams;
            startup.attributes = list;
            let program: Vec<u16> = std::env::current_exe()?
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect();
            let mut command = wide(&format!("brisane {ARGUMENT} {argument}"));
            // The current one may not be readable from the container.
            let directory = std::env::var("SystemRoot").map_or(vec![], |path| wide(&path));
            let mut child: ProcessInformation = zeroed();
            check_call(CreateProcessW(
                program.as_ptr(),
                command.as_mut_ptr(),
                null_mut(),
                null_mut(),
                (!inherited.is_empty()).into(),
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
                null_mut(),
                if directory.is_empty() {
                    null()
                } else {
                    directory.as_ptr()
                },
                &startup,
                &mut child,
            ))?;
            // The main process relies on the page being the only one at the other end.
            if !connection.is_null() {
                CloseHandle(connection);
            }
            if let Err(error) = confine(child.process) {
                TerminateProcess(child.process, 1);
                return Err(error);
            }
            ResumeThread(child.thread);
            WaitForSingleObject(child.process, INFINITE);
            let mut code = 0;
            check_call(GetExitCodeProcess(child.process, &mut code))?;
            Ok(code)
        }
    }

    /// The job ends with the process holding it, which is this one, and takes the page with it.
    unsafe fn confine(process: Handle) -> io::Result<()> {
        const BASIC_UI_RESTRICTIONS: i32 = 4;
        const EXTENDED_LIMITS: i32 = 9;
        const ACTIVE_PROCESS: u32 = 0x8;
        const KILL_ON_JOB_CLOSE: u32 = 0x2000;
        /// Clipboard, desktop, windows of the other programs, system settings, end of the session.
        static EVERYTHING: u32 = 0xFF;
        unsafe {
            let job = CreateJobObjectW(null_mut(), null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut limits: JobLimits = zeroed();
            limits.flags = ACTIVE_PROCESS | KILL_ON_JOB_CLOSE;
            limits.active_processes = 1;
            check_call(SetInformationJobObject(
                job,
                EXTENDED_LIMITS,
                (&raw const limits).cast(),
                size_of::<JobLimits>() as u32,
            ))?;
            check_call(SetInformationJobObject(
                job,
                BASIC_UI_RESTRICTIONS,
                (&raw const EVERYTHING).cast(),
                4,
            ))?;
            check_call(AssignProcessToJobObject(job, process))
        }
    }
}
