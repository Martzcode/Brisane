//! Exchange of handles with processes running in an AppContainer.
//!
//! Such a process must never be able to open the one it talks to: the right to duplicate handles is
//! enough to take control of a process. Handles sent by a sandboxed process therefore stay there
//! until the main one fetches them. The ones sent to it are kept behind a random ticket, which it
//! exchanges through a pipe: it only gets what was meant for it.
//!
//! Sandboxed processes do not trust each other either. The system tells which one is at the other
//! end of that pipe, where each gets a random key. It goes with the handles it sends, so that it
//! cannot pretend that they are in another process.

use std::{collections::HashMap, env, ffi::CString, mem, sync::LazyLock, sync::Mutex, thread};

use uuid::Uuid;
use windows::{
    core::{Error as WinError, PCSTR},
    Win32::{
        Foundation::{
            CloseHandle, DuplicateHandle, LocalFree, DUPLICATE_SAME_ACCESS, ERROR_ACCESS_DENIED,
            ERROR_INVALID_DATA, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, WAIT_TIMEOUT,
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
                GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject,
                PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
        },
    },
};

/// Identities the sandboxed processes can have, separated by semicolons. Set by the program before
/// its first channel.
const SIDS_VARIABLE: &str = "IPC_CHANNEL_SANDBOX_SIDS";
/// Where they exchange their tickets.
const PIPE_VARIABLE: &str = "IPC_CHANNEL_SANDBOX_PIPE";
const SERVER_THREADS: usize = 4;
const MAX_HANDLES: usize = 1024;
/// First byte of a request.
const REDEEM: u8 = 0;
const REGISTER: u8 = 1;
const REQUEST_SIZE: usize = 17;

/// Whether the current process is the sandboxed one.
pub static IS_SANDBOXED: LazyLock<bool> =
    LazyLock::new(|| unsafe { is_app_container(GetCurrentProcess()) }.unwrap_or(false));

static PEER_SIDS: LazyLock<Vec<String>> = LazyLock::new(|| {
    // They go into a security descriptor.
    let is_valid = |sid: &&str| {
        sid.starts_with("S-1-15-2-")
            && sid.bytes().all(|b| b == b'S' || b == b'-' || b.is_ascii_digit())
    };
    let sids = env::var(SIDS_VARIABLE).unwrap_or_default();
    sids.split(';').filter(is_valid).map(str::to_owned).collect()
});

/// Handles of this process, waiting for their recipient.
static TICKETS: LazyLock<Mutex<HashMap<u128, Vec<isize>>>> = LazyLock::new(|| {
    if !*IS_SANDBOXED && !PEER_SIDS.is_empty() {
        start_server();
    }
    Mutex::default()
});

/// Sandboxed processes by key. The handles keep their identifiers from being given to others.
static PROCESSES: LazyLock<Mutex<HashMap<u128, (u32, isize)>>> = LazyLock::new(Mutex::default);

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
    let is_ours = PEER_SIDS.iter().any(|sid| sid.as_bytes() == text.as_bytes());
    let _ = LocalFree(Some(HLOCAL(text.0 as _)));
    is_ours
}

/// Lets the sandboxed processes open a pipe, besides the current user.
fn with_peer_access<T>(f: impl FnOnce(Option<*const SECURITY_ATTRIBUTES>) -> T) -> T {
    let peers: String = PEER_SIDS
        .iter()
        .map(|sid| format!("(A;;GRGW;;;{sid})"))
        .collect();
    // The label is needed as well: sandboxed processes cannot write to anything above it.
    let text = format!("D:P(A;;GA;;;OW)(A;;GA;;;SY){peers}S:(ML;;NW;;;LW)");
    let text = CString::new(text).unwrap();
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

/// The program connects sandboxed processes before they start, as anyone could answer in the place
/// of a new one otherwise. They are given the number of the handle instead of a name.
pub fn inherited_connection(name: &str) -> Result<HANDLE, WinError> {
    match name.parse::<isize>() {
        Ok(handle) if handle > 0 => Ok(HANDLE(handle as _)),
        _ => Err(denied()),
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
    let handles: Vec<isize> = if *IS_SANDBOXED {
        ask(REDEEM, ticket, count)?.into_iter().map(|h| h as isize).collect()
    } else {
        TICKETS.lock().unwrap().remove(&ticket).ok_or_else(denied)?
    };
    if handles.len() == count {
        Ok(handles)
    } else {
        Err(ERROR_INVALID_DATA.into())
    }
}

/// Key of the current process, which has to be sandboxed.
pub fn own_key() -> Result<u128, WinError> {
    static KEY: Mutex<Option<u128>> = Mutex::new(None);
    let mut key = KEY.lock().unwrap();
    if let Some(key) = *key {
        return Ok(key);
    }
    let answer = ask(REGISTER, 0, 2)?;
    let [low, high] = answer[..] else {
        return Err(denied());
    };
    let new = u128::from(low) | u128::from(high) << 64;
    *key = Some(new);
    Ok(new)
}

/// Takes handles from the sandboxed process with this key, which is not to be trusted.
pub fn fetch(owner: u128, handles: &[isize]) -> Result<Vec<isize>, WinError> {
    if *IS_SANDBOXED {
        // Never seen in practice: they only talk to the main process.
        return if own_key()? == owner {
            Ok(handles.to_vec())
        } else {
            Err(denied())
        };
    }
    let processes = PROCESSES.lock().unwrap();
    let (_, process) = processes.get(&owner).ok_or_else(denied)?;
    unsafe { copy(HANDLE(*process as _), handles, GetCurrentProcess(), true) }
}

/// Gives a key to a process, and forgets the ones that ended.
unsafe fn register(process_id: u32, process: HANDLE) -> u128 {
    let mut processes = PROCESSES.lock().unwrap();
    processes.retain(|_, (_, process)| {
        let process = HANDLE(*process as _);
        let is_running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        if !is_running {
            let _ = CloseHandle(process);
        }
        is_running
    });
    let known = processes.iter().find(|(_, (id, _))| *id == process_id);
    if let Some((&key, _)) = known {
        let _ = CloseHandle(process);
        return key;
    }
    let key = Uuid::new_v4().as_u128();
    processes.insert(key, (process_id, process.0 as isize));
    key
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

fn ask(kind: u8, ticket: u128, count: usize) -> Result<Vec<u64>, WinError> {
    let name = env::var(PIPE_VARIABLE).map_err(|_| denied())?;
    let name = CString::new(name).map_err(|_| denied())?;
    let mut request = [kind; REQUEST_SIZE];
    request[1..].copy_from_slice(&ticket.to_le_bytes());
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
    answer.truncate((size as usize / 8).saturating_sub(1));
    Ok(answer)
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
            let mut request = [0; REQUEST_SIZE];
            let mut size = 0;
            if ReadFile(pipe, Some(&mut request), Some(&mut size), None).is_ok() 
                && size as usize == REQUEST_SIZE
            {
                let mut answer = answer(pipe, &request).unwrap_or_default();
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

unsafe fn answer(pipe: HANDLE, request: &[u8; REQUEST_SIZE]) -> Result<Vec<u64>, WinError> {
    let mut process_id = 0;
    GetNamedPipeClientProcessId(pipe, &mut process_id)?;
    let rights = PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let process = OpenProcess(rights, false, process_id)?;
    if !is_our_sandbox(process) {
        let _ = CloseHandle(process);
        return Err(denied());
    }
    if request[0] == REGISTER {
        let key = register(process_id, process);
        return Ok(vec![key as u64, (key >> 64) as u64]);
    }
    let ticket = u128::from_le_bytes(request[1..].try_into().unwrap());
    let handles = TICKETS.lock().unwrap().remove(&ticket);
    let result = handles
        .ok_or_else(denied)
        .and_then(|handles| copy(GetCurrentProcess(), &handles, process, true))
        .map(|handles| handles.into_iter().map(|handle| handle as u64).collect());
    let _ = CloseHandle(process);
    result
}
