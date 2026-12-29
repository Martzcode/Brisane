//! Lets the process of a page give up its rights, before it receives anything from a site.
//!
//! Two protections of Linux are used together. Landlock closes the files, the network and the other
//! programs. Seccomp then leaves only the system calls pages need, which also hides most of the
//! kernel from them. Neither can be undone.

use std::ffi::{c_int, c_long, c_void};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::ptr::null;

use super::{ARGUMENT, CHECK};

/// No option.
const NONE: c_long = 0;
const CLOSE_RANGE: c_long = 436;
const SECCOMP: c_long = 317;
const LANDLOCK_CREATE_RULESET: c_long = 444;
const LANDLOCK_ADD_RULE: c_long = 445;
const LANDLOCK_RESTRICT_SELF: c_long = 446;

/// `struct rlimit`
#[repr(C)]
struct Limit {
    current: u64,
    maximum: u64,
}

/// `struct sockaddr_un`
#[repr(C)]
struct SocketAddress {
    family: u16,
    path: [u8; 108],
}

unsafe extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
    fn prctl(option: c_int, ...) -> c_int;
    fn setrlimit(resource: c_int, limit: *const Limit) -> c_int;
    fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn connect(socket: c_int, address: *const SocketAddress, length: u32) -> c_int;
}

fn check_call(result: c_long) -> io::Result<c_long> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

/// Nothing to do before Servo starts.
pub fn prepare() -> io::Result<()> {
    Ok(())
}

/// Fails if pages cannot run in their sandbox. Servo would wait for them forever.
pub fn check() -> io::Result<()> {
    let status = std::process::Command::new(std::env::current_exe()?)
        .args([ARGUMENT, CHECK])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "Landlock or seccomp is missing, they need Linux 5.13 or later",
        ))
    }
}

/// Closes what the main process may have left open by mistake. To be called first, as it would also
/// close the files of this process.
pub fn close_inherited_files() -> io::Result<()> {
    // SAFETY: nothing was opened yet, apart from the standard streams, which are kept.
    check_call(unsafe { syscall(CLOSE_RANGE, 3, u32::MAX, 0) }).map(|_| ())
}

/// Gives up the rights of this process, which must not have started any thread yet. The token tells
/// where the main process waits for it. Returns the one of the connection, opened beforehand.
pub fn enter(token: &str) -> io::Result<String> {
    // Both only apply to the current thread, and to the ones it starts.
    if std::fs::read_dir("/proc/self/task")?.count() != 1 {
        return Err(io::Error::other("too late, there are other threads"));
    }
    let connection = if token == CHECK {
        CHECK.to_owned()
    } else {
        open_connection(token)?.into_raw_fd().to_string()
    };
    disable_memory_dumps();
    const PR_SET_NO_NEW_PRIVS: c_int = 38;
    // SAFETY: only takes numbers.
    check_call(unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1_u64, 0_u64, 0_u64, 0_u64) }.into())?;
    restrict_access()?;
    restrict_calls()?;
    Ok(connection)
}

/// Pages cannot open any connection by themselves.
fn open_connection(path: &str) -> io::Result<OwnedFd> {
    const AF_UNIX: c_int = 1;
    const SOCK_SEQPACKET: c_int = 5;
    const SOCK_CLOEXEC: c_int = 0o2_000_000;
    let mut address = SocketAddress {
        family: AF_UNIX as u16,
        path: [0; 108],
    };
    // The last byte has to stay zero.
    if path.is_empty() || path.len() >= address.path.len() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    address.path[..path.len()].copy_from_slice(path.as_bytes());
    // SAFETY: the address has the format expected by the system and outlives the call, and nothing
    // else owns the new socket.
    unsafe {
        let socket = check_call(socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0).into())?;
        let socket = OwnedFd::from_raw_fd(socket as c_int);
        let length = size_of::<SocketAddress>() as u32;
        check_call(connect(socket.as_raw_fd(), &address, length).into())?;
        Ok(socket)
    }
}

/// When a page crashes, its memory must not end up in a report: it can hold private data.
fn disable_memory_dumps() {
    const RLIMIT_CORE: c_int = 4;
    // Zero would not be enough where another program receives them: one is for that very case.
    let limit = Limit {
        current: 1,
        maximum: 1,
    };
    // Refused if a stricter limit is already set, which is fine too.
    // SAFETY: the structure is the one of the system, and outlives the call.
    unsafe { setrlimit(RLIMIT_CORE, &limit) };
}

/// What pages can read: nothing private, and they cannot write anywhere.
fn readable_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = [
        // Fonts are opened by the pages.
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "/usr/share/texmf/fonts",
        "/usr/share/texlive/texmf-dist/fonts",
        "/usr/share/X11/fonts",
        "/run/host/fonts",
        "/nix/store",
        // Time zone.
        "/etc/localtime",
        "/usr/share/zoneinfo",
        // Used by the libraries: random numbers, size of the stack, number of processors.
        "/dev/null",
        "/dev/urandom",
        "/proc/self",
        "/proc/cpuinfo",
        "/proc/meminfo",
        "/sys/devices/system/cpu",
    ]
    .map(PathBuf::from)
    .to_vec();
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(home) = variable("HOME") {
        paths.push(home.join(".fonts"));
        paths.push(home.join(".local/share/fonts"));
    }
    if let Some(data) = variable("XDG_DATA_HOME") {
        paths.push(data.join("fonts"));
    }
    paths
}

/// `struct landlock_ruleset_attr`
#[repr(C)]
struct Ruleset {
    files: u64,
    network: u64,
    scopes: u64,
}

/// `struct landlock_path_beneath_attr`
#[repr(C, packed)]
struct PathRule {
    rights: u64,
    path: c_int,
}

fn restrict_access() -> io::Result<()> {
    const GET_VERSION: c_long = 1;
    const RULE_PATH_BENEATH: c_long = 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIRECTORY: u64 = 1 << 3;
    const O_PATH: c_int = 0o10_000_000;

    // SAFETY: the structures are the ones of the system and outlive the calls, and nothing else
    // owns the new file.
    unsafe {
        let nothing: *const c_void = null();
        let version = check_call(syscall(
            LANDLOCK_CREATE_RULESET,
            nothing,
            0_usize,
            GET_VERSION,
        ))?;
        // Whatever is listed here is refused, except where a rule allows it.
        let ruleset = Ruleset {
            files: match version {
                1 => 0x1FFF,
                2 => 0x3FFF,
                3 | 4 => 0x7FFF,
                _ => 0xFFFF,
            },
            network: if version >= 4 { 0b11 } else { 0 },
            scopes: if version >= 6 { 0b11 } else { 0 },
        };
        let size = size_of::<Ruleset>();
        let rules = check_call(syscall(
            LANDLOCK_CREATE_RULESET,
            &raw const ruleset,
            size,
            NONE,
        ))?;
        let rules = OwnedFd::from_raw_fd(rules as c_int);
        for path in readable_paths() {
            // Some do not exist everywhere.
            let Ok(file) = open_path(&path, O_PATH) else {
                continue;
            };
            let is_directory = file.metadata()?.is_dir();
            let rule = PathRule {
                rights: READ_FILE | if is_directory { READ_DIRECTORY } else { 0 },
                path: file.as_raw_fd(),
            };
            check_call(syscall(
                LANDLOCK_ADD_RULE,
                rules.as_raw_fd(),
                RULE_PATH_BENEATH,
                &raw const rule,
                NONE,
            ))?;
        }
        check_call(syscall(LANDLOCK_RESTRICT_SELF, rules.as_raw_fd(), NONE))?;
    }
    Ok(())
}

fn open_path(path: &PathBuf, flags: c_int) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}

/// Calls that are safe whatever they are given. The files they open are up to Landlock, and the
/// ones that change files without opening them are left out, as it does not cover them all.
#[rustfmt::skip]
const ALLOWED: &[u32] = &[
    // Files, and the channels with the main process.
    0,   // read
    1,   // write
    2,   // open
    3,   // close
    4,   // stat
    5,   // fstat
    6,   // lstat
    7,   // poll
    8,   // lseek
    17,  // pread64
    18,  // pwrite64
    19,  // readv
    20,  // writev
    21,  // access
    22,  // pipe
    23,  // select
    32,  // dup
    33,  // dup2
    44,  // sendto
    45,  // recvfrom
    46,  // sendmsg
    47,  // recvmsg
    48,  // shutdown
    51,  // getsockname
    52,  // getpeername
    55,  // getsockopt
    73,  // flock
    77,  // ftruncate
    79,  // getcwd
    89,  // readlink
    137, // statfs
    138, // fstatfs
    213, // epoll_create
    217, // getdents64
    221, // fadvise64
    232, // epoll_wait
    233, // epoll_ctl
    257, // openat
    262, // newfstatat
    267, // readlinkat
    269, // faccessat
    270, // pselect6
    271, // ppoll
    281, // epoll_pwait
    283, // timerfd_create
    284, // eventfd
    286, // timerfd_settime
    287, // timerfd_gettime
    290, // eventfd2
    291, // epoll_create1
    292, // dup3
    293, // pipe2
    295, // preadv
    296, // pwritev
    319, // memfd_create
    332, // statx
    436, // close_range
    // Memory. The script engine writes machine code.
    9,   // mmap
    10,  // mprotect
    11,  // munmap
    12,  // brk
    25,  // mremap
    26,  // msync
    27,  // mincore
    28,  // madvise
    149, // mlock
    150, // munlock
    // Threads.
    24,  // sched_yield
    60,  // exit
    143, // sched_getparam
    145, // sched_getscheduler
    146, // sched_get_priority_max
    147, // sched_get_priority_min
    186, // gettid
    202, // futex
    204, // sched_getaffinity
    218, // set_tid_address
    231, // exit_group
    273, // set_robust_list
    309, // getcpu
    324, // membarrier
    334, // rseq
    // Signals of this process.
    13,  // rt_sigaction
    14,  // rt_sigprocmask
    15,  // rt_sigreturn
    34,  // pause
    131, // sigaltstack
    // Time, randomness and information.
    35,  // nanosleep
    39,  // getpid
    63,  // uname
    96,  // gettimeofday
    97,  // getrlimit
    98,  // getrusage
    99,  // sysinfo
    100, // times
    102, // getuid
    104, // getgid
    107, // geteuid
    108, // getegid
    110, // getppid
    201, // time
    219, // restart_syscall
    228, // clock_gettime
    229, // clock_getres
    230, // clock_nanosleep
    318, // getrandom
];

/// A part of an argument, and the values it can have.
struct Argument {
    index: u32,
    mask: u32,
    values: Vec<u32>,
}

/// Calls that are only safe with some arguments.
fn limited_calls() -> Vec<(u32, Vec<Argument>)> {
    const EVERYTHING: u32 = u32::MAX;
    const THREAD: u32 = 0x0001_0000;
    /// New time zone, cgroup, name, IPC, user, process and network namespaces.
    const NAMESPACES: u32 = 0x80 | 0x0002_0000 | 0x7E00_0000;
    let one_of = |index, values: &[u32]| Argument {
        index,
        mask: EVERYTHING,
        values: values.to_vec(),
    };
    let current = std::process::id();
    vec![
        // clone: threads, but no process.
        (
            56,
            vec![Argument {
                index: 0,
                mask: THREAD | NAMESPACES,
                values: vec![THREAD],
            }],
        ),
        // kill and tgkill: only for itself, to abort.
        (62, vec![one_of(0, &[current])]),
        (234, vec![one_of(0, &[current])]),
        // prlimit64
        (302, vec![one_of(0, &[0, current])]),
        // socketpair: SOCK_STREAM and SOCK_SEQPACKET of AF_UNIX. The other kind could send messages
        // to any program.
        (
            53,
            vec![
                one_of(0, &[1]),
                Argument {
                    index: 1,
                    mask: 0xF,
                    values: vec![1, 5],
                },
            ],
        ),
        // setsockopt: SO_SNDBUF, SO_RCVBUF and SO_LINGER of SOL_SOCKET.
        (54, vec![one_of(1, &[1]), one_of(2, &[7, 8, 13])]),
        // ioctl: TCGETS, FIONREAD, FIONBIO and FIOCLEX. Others could type in the terminal.
        (16, vec![one_of(1, &[0x5401, 0x541B, 0x5421, 0x5451])]),
        // fcntl: duplicate, flags and seals. Others send signals.
        (72, vec![one_of(1, &[0, 1, 2, 3, 4, 1030, 1033, 1034])]),
        // prctl: PR_SET_NAME, PR_GET_NAME and PR_SET_VMA, which names threads and memory.
        (157, vec![one_of(0, &[15, 16, 0x5356_4D41])]),
    ]
}

/// `struct sock_filter`
#[repr(C)]
struct Instruction {
    code: u16,
    if_true: u8,
    if_false: u8,
    value: u32,
}

/// `struct sock_fprog`
#[repr(C)]
struct Program {
    length: u16,
    instructions: *const Instruction,
}

/// Program run by the kernel for each system call.
fn filter() -> Vec<Instruction> {
    const LOAD: u16 = 0x20;
    const AND: u16 = 0x54;
    const JUMP_IF_EQUAL: u16 = 0x15;
    const JUMP_IF_AT_LEAST: u16 = 0x35;
    const RETURN: u16 = 0x06;
    const ALLOW: u32 = 0x7FFF_0000;
    const KILL: u32 = 0x8000_0000;
    const ERROR: u32 = 0x0005_0000;
    const EPERM: u32 = 1;
    const ENOSYS: u32 = 38;
    /// Position of the fields of `struct seccomp_data`.
    const NUMBER: u32 = 0;
    const ARCHITECTURE: u32 = 4;
    const ARGUMENTS: u32 = 16;
    const X86_64: u32 = 0xC000_003E;
    /// First of the calls added in the last few years. The libraries do without them if they are
    /// told that they do not exist. One of them hides from us the processes it starts.
    const RECENT: u32 = 424;

    let mut program = Vec::new();
    let mut add = |code, if_true: usize, if_false: usize, value| {
        program.push(Instruction {
            code,
            if_true: if_true as u8,
            if_false: if_false as u8,
            value,
        });
    };
    // The numbers have another meaning for 32-bit calls.
    add(LOAD, 0, 0, ARCHITECTURE);
    add(JUMP_IF_EQUAL, 1, 0, X86_64);
    add(RETURN, 0, 0, KILL);
    add(LOAD, 0, 0, NUMBER);
    for &number in ALLOWED {
        add(JUMP_IF_EQUAL, 0, 1, number);
        add(RETURN, 0, 0, ALLOW);
    }
    for (number, arguments) in limited_calls() {
        let length: usize = arguments.iter().map(|a| a.values.len() + 3).sum();
        add(JUMP_IF_EQUAL, 0, length + 1, number);
        for Argument {
            index,
            mask,
            values,
        } in &arguments
        {
            // The kernel only looks at this half of these arguments.
            add(LOAD, 0, 0, ARGUMENTS + index * 8);
            add(AND, 0, 0, *mask);
            for (position, &value) in values.iter().enumerate() {
                add(JUMP_IF_EQUAL, values.len() - position, 0, value);
            }
            add(RETURN, 0, 0, ERROR | EPERM);
        }
        add(RETURN, 0, 0, ALLOW);
    }
    add(JUMP_IF_AT_LEAST, 0, 1, RECENT);
    add(RETURN, 0, 0, ERROR | ENOSYS);
    add(RETURN, 0, 0, ERROR | EPERM);
    program
}

fn restrict_calls() -> io::Result<()> {
    const SET_MODE_FILTER: c_long = 1;
    let instructions = filter();
    let program = Program {
        length: instructions.len() as u16,
        instructions: instructions.as_ptr(),
    };
    // SAFETY: the structures are the ones of the system, and outlive the call.
    check_call(unsafe { syscall(SECCOMP, SET_MODE_FILTER, NONE, &raw const program) })?;
    Ok(())
}
