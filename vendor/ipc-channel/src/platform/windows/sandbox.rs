//! Exchange of handles with processes running in an AppContainer.
//!
//! Such a process must never be able to open the one it talks to: the right to duplicate handles is
//! enough to take control of a process. Handles sent by the sandboxed process therefore stay there
//! until the other one fetches them. The ones sent to it are kept behind a random ticket, which it
//! exchanges through a pipe: it only gets what was meant for it.

use std::{collections::HashMap, env, ffi::CString, mem, sync::LazyLock, sync::Mutex, thread};

use uuid::Uuid;
use windows::{
    core::{Error as WinError, PCSTR},
    Win32::{
        Foundation::{
            CloseHandle, DuplicateHandle, LocalFree, DUPLICATE_SAME_ACCESS, ERROR_ACCESS_DENIED,
            ERROR_INVALID_DATA, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidA, ConvertStringSecurityDescriptorToSecurityDescriptorA,
                SDDL_REVISION_1,
            },
            GetTokenInformation, TokenAppContainerSid, TokenIsAppContainer, PSECURITY_DESCRIPTOR,
            SECURITY_ATTRIBUTES, TOKEN_APPCONTAINER_INFORMATION, TOKEN_QUERY,
        },
        Storage::FileSystem::{ReadFile, WriteFile, PIPE_ACCESS_DUPLEX},
        System::{
            Pipes::{
                CallNamedPipeA, ConnectNamedPipe, CreateNamedPipeA, DisconnectNamedPipe,
                GetNamedPipeClientProcessId, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_MESSAGE, PIPE_WAIT,
            },
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    },
};

/// Identity of the sandboxed processes, set by the program before its first channel.
const SID_VARIABLE: &str = "IPC_CHANNEL_SANDBOX_SID";
/// Where they exchange their tickets.
const PIPE_VARIABLE: &str = "IPC_CHANNEL_SANDBOX_PIPE";
const SERVER_THREADS: usize = 4;
const MAX_HANDLES: usize = 1024;

/// Whether the current process is the sandboxed one.
pub static IS_SANDBOXED: LazyLock<bool> =
    LazyLock::new(|| unsafe { is_app_container(GetCurrentProcess()) }.unwrap_or(false));

static PEER_SID: LazyLock<Option<String>> = LazyLock::new(|| {
    let sid = env::var(SID_VARIABLE).ok()?;
    // Goes into a security descriptor.
    let is_valid = sid.starts_with("S-1-15-2-")
        && sid.bytes().all(|b| b == b'S' || b == b'-' || b.is_ascii_digit());
    is_valid.then_some(sid)
});

/// Handles of this process, waiting for their recipient.
static TICKETS: LazyLock<Mutex<HashMap<u128, Vec<isize>>>> = LazyLock::new(|| {
    if !*IS_SANDBOXED && PEER_SID.is_some() {
        start_server();
    }
    Mutex::default()
});

/// To be called before starting a process that may be sandboxed: it is told where to ask.
pub fn prepare() {
    LazyLock::force(&TICKETS);
}

fn denied() -> WinError {
    ERROR_ACCESS_DENIED.into()
}

unsafe fn is_app_container(process: HANDLE) -> Result<bool, WinError> {
    let mut token = HANDLE::default();
    OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
    let mut value = 0u32;
    let mut size = 0;
    let result = GetTokenInformation(
        token,
        TokenIsAppContainer,
        Some(&mut value as *mut _ as _),
        4,
        &mut size,
    );
    let _ = CloseHandle(token);
    result.map(|()| value != 0)
}

/// Whether this process is one of ours, and not another program an attacker would like us to use.
unsafe fn is_our_sandbox(process: HANDLE) -> bool {
    let Some(expected) = &*PEER_SID else {
        return false;
    };
    let mut token = HANDLE::default();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err() {
        return false;
    }
    let mut buffer = [0u64; 32];
    let mut size = 0;
    let result = GetTokenInformation(
        token,
        TokenAppContainerSid,
        Some(buffer.as_mut_ptr() as _),
        mem::size_of_val(&buffer) as u32,
        &mut size,
    );
    let _ = CloseHandle(token);
    let info = &*(buffer.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION);
    if result.is_err() || info.TokenAppContainer.is_invalid() {
        return false;
    }
    let mut text = windows::core::PSTR::null();
    if ConvertSidToStringSidA(info.TokenAppContainer, &mut text).is_err() {
        return false;
    }
    let is_ours = text.as_bytes() == expected.as_bytes();
    let _ = LocalFree(Some(HLOCAL(text.0 as _)));
    is_ours
}

/// Lets the sandboxed processes open a pipe, besides the current user.
pub fn with_peer_access<T>(f: impl FnOnce(Option<*const SECURITY_ATTRIBUTES>) -> T) -> T {
    let Some(sid) = PEER_SID.as_ref().filter(|_| !*IS_SANDBOXED) else {
        return f(None);
    };
    // The label is needed as well: sandboxed processes cannot write to anything above it.
    let text = CString::new(format!(
        "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GRGW;;;{sid})S:(ML;;NW;;;LW)"
    ))
    .unwrap();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorA(
            PCSTR(text.as_ptr() as _),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .expect("valid security descriptor");
        let attributes = SECURITY_ATTRIBUTES {
            nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let result = f(Some(&attributes));
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        result
    }
}

/// Keeps handles for whoever knows the ticket.
pub fn deposit(handles: Vec<isize>) -> u128 {
    let ticket = Uuid::new_v4().as_u128();
    TICKETS.lock().unwrap().insert(ticket, handles);
    ticket
}

/// The handles now belong to the current process.
pub fn redeem(ticket: u128, count: usize) -> Result<Vec<isize>, WinError> {
    let handles = if *IS_SANDBOXED {
        ask(ticket, count)?
    } else {
        TICKETS.lock().unwrap().remove(&ticket).ok_or_else(denied)?
    };
    if handles.len() == count {
        Ok(handles)
    } else {
        Err(ERROR_INVALID_DATA.into())
    }
}

/// Takes handles from a sandboxed process, which is not to be trusted.
pub fn fetch(process_id: u32, handles: &[isize]) -> Result<Vec<isize>, WinError> {
    if process_id == std::process::id() {
        // Only this process itself could have sent them, or someone lying.
        return if *IS_SANDBOXED {
            Ok(handles.to_vec())
        } else {
            Err(denied())
        };
    }
    unsafe {
        let rights = PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = OpenProcess(rights, false, process_id)?;
        let result = if *IS_SANDBOXED || is_our_sandbox(process) {
            copy(process, handles, GetCurrentProcess(), true)
        } else {
            Err(denied())
        };
        let _ = CloseHandle(process);
        result
    }
}

unsafe fn copy(
    from: HANDLE,
    handles: &[isize],
    to: HANDLE,
    close_source: bool,
) -> Result<Vec<isize>, WinError> {
    let mut options = DUPLICATE_SAME_ACCESS;
    if close_source {
        options |= windows::Win32::Foundation::DUPLICATE_CLOSE_SOURCE;
    }
    let mut copies = Vec::with_capacity(handles.len());
    for &handle in handles {
        // Pseudo handles, such as the one of the process itself, are not to be sent.
        if handle <= 0 {
            return Err(denied());
        }
        let mut copy = HANDLE::default();
        DuplicateHandle(from, HANDLE(handle as _), to, &mut copy, 0, false, options)?;
        copies.push(copy.0 as isize);
    }
    Ok(copies)
}

fn ask(ticket: u128, count: usize) -> Result<Vec<isize>, WinError> {
    let name = env::var(PIPE_VARIABLE).map_err(|_| denied())?;
    let name = CString::new(name).map_err(|_| denied())?;
    let request = ticket.to_le_bytes();
    let mut answer = vec![0u64; count.min(MAX_HANDLES) + 1];
    let mut size = 0;
    unsafe {
        CallNamedPipeA(
            PCSTR(name.as_ptr() as _),
            Some(request.as_ptr() as _),
            request.len() as u32,
            Some(answer.as_mut_ptr() as _),
            (answer.len() * 8) as u32,
            &mut size,
            10_000,
        )
        ?;
    }
    // Ends with a zero, as an empty message would look like an error.
    let count = (size as usize / 8).saturating_sub(1);
    Ok(answer[..count].iter().map(|&h| h as isize).collect())
}

fn start_server() {
    let name = format!(r"\\.\pipe\rust-ipc-handles-{}", Uuid::new_v4());
    // Inherited by the sandboxed processes.
    env::set_var(PIPE_VARIABLE, &name);
    let name = CString::new(name).unwrap();
    for _ in 0..SERVER_THREADS {
        let pipe = with_peer_access(|attributes| unsafe {
            CreateNamedPipeA(
                PCSTR(name.as_ptr() as _),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                SERVER_THREADS as u32,
                0,
                0,
                0,
                attributes,
            )
        })
        .expect("pipe for the sandboxed processes");
        let pipe = pipe.0 as isize;
        thread::Builder::new()
            .name("ipc-handles".to_owned())
            .spawn(move || serve(HANDLE(pipe as _)))
            .expect("thread for the sandboxed processes");
    }
}

fn serve(pipe: HANDLE) {
    loop {
        unsafe {
            match ConnectNamedPipe(pipe, None) {
                Err(error) if error.code() != ERROR_PIPE_CONNECTED.to_hresult() => return,
                _ => {},
            }
            let mut request = [0; 16];
            let mut size = 0;
            if ReadFile(pipe, Some(&mut request), Some(&mut size), None).is_ok() && size == 16 {
                let mut answer: Vec<u64> = answer(pipe, u128::from_le_bytes(request))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|handle| handle as u64)
                    .collect();
                answer.push(0);
                let bytes = std::slice::from_raw_parts(answer.as_ptr() as _, answer.len() * 8);
                let _ = WriteFile(pipe, Some(bytes), None, None);
                // Disconnecting drops an answer that is not read yet: the client closes first.
                let _ = ReadFile(pipe, Some(&mut request), Some(&mut size), None);
            }
            let _ = DisconnectNamedPipe(pipe);
        }
    }
}

unsafe fn answer(pipe: HANDLE, ticket: u128) -> Result<Vec<isize>, WinError> {
    let mut process_id = 0;
    GetNamedPipeClientProcessId(pipe, &mut process_id)?;
    let rights = PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION;
    let process = OpenProcess(rights, false, process_id)?;
    let result = if is_our_sandbox(process) {
        let handles = TICKETS.lock().unwrap().remove(&ticket);
        handles
            .ok_or_else(denied)
            .and_then(|handles| copy(GetCurrentProcess(), &handles, process, true))
    } else {
        Err(denied())
    };
    let _ = CloseHandle(process);
    result
}
