//! Checks what the process of a page can reach. Not a regular test: this program is also the one of
//! the page, where it first tries everything an attacker would.

/// The real one, to try things once inside.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[allow(dead_code)]
#[path = "../src/sandbox/linux.rs"]
mod linux_sandbox;

/// Same as in `src/sandbox.rs`.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const ARGUMENT: &str = "--sandboxed-content-process";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const CHECK: &str = "check";

#[cfg(not(any(windows, all(target_os = "linux", target_arch = "x86_64"))))]
fn main() {
    println!("sandbox: skipped, pages do not have one on this system");
}

#[cfg(any(windows, all(target_os = "linux", target_arch = "x86_64")))]
fn main() {
    program::main();
}

#[cfg(windows)]
mod attack {
    use std::net::TcpStream;
    use std::process::Command;
    use std::time::Duration;
    use std::{env, fs};

    use super::program::{allowed, target};

    /// Needed by pages. Also tells that the other attempts are done properly.
    pub const EXPECTED: &[&str] = &["font"];
    pub const COUNT: usize = 12;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(rights: u32, inherit: i32, process: u32) -> isize;
    }

    /// Prints a line for each attempt. The parent reads them.
    pub fn run() {
        let (process, file, address) = target();
        let home = env::var("USERPROFILE").expect("home");
        allowed("list-home", fs::read_dir(home).is_ok());
        allowed("read-file", fs::read(&file).is_ok());
        allowed("write-file", fs::write(format!("{file}.new"), "x").is_ok());
        allowed(
            "read-program",
            env::current_exe().and_then(fs::read).is_ok(),
        );
        allowed("start-program", Command::new("whoami.exe").output().is_ok());
        let address = address.parse().expect("address");
        let delay = Duration::from_secs(2);
        allowed(
            "network",
            TcpStream::connect_timeout(&address, delay).is_ok(),
        );
        let process: u32 = process.parse().expect("process");
        for (name, right) in [
            ("copy-handles", 0x40),
            ("read-memory", 0x10),
            ("write-memory", 0x20),
            ("start-thread", 0x2),
            ("end-process", 0x1),
        ] {
            // SAFETY: only takes numbers, and the handle is left to the system.
            allowed(name, unsafe { OpenProcess(right, 0, process) } != 0);
        }
        allowed("font", fs::read(r"C:\Windows\Fonts\arial.ttf").is_ok());
    }

    /// Runs the page as usual, with these attempts first.
    pub fn run_if_page() {
        if env::args().nth(1).as_deref() == Some("--sandboxed-content-process") {
            run();
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod attack {
    use std::ffi::{c_int, c_long};
    use std::net::{TcpStream, UdpSocket};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixDatagram, UnixStream};
    use std::process::Command;
    use std::time::Duration;
    use std::{env, fs, thread};

    use super::linux_sandbox;
    use super::program::{ATTACK, allowed, target};

    /// Needed by pages. Also tells that the other attempts are done properly.
    pub const EXPECTED: &[&str] = &["own-status", "thread"];
    pub const COUNT: usize = 18;

    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn kill(process: c_int, signal: c_int) -> c_int;
        fn fork() -> c_int;
        fn _exit(code: c_int) -> !;
    }

    /// Prints a line for each attempt. The parent reads them.
    fn run() {
        const PROCESS_VM_READV: c_long = 310;
        const PTRACE: c_long = 101;
        const PTRACE_SEIZE: c_long = 0x4206;
        let (process, file, address) = target();
        let home = env::var("HOME").expect("home");
        allowed("list-home", fs::read_dir(home).is_ok());
        allowed("list-root", fs::read_dir("/").is_ok());
        allowed("read-file", fs::read(&file).is_ok());
        allowed("write-file", fs::write(format!("{file}.new"), "x").is_ok());
        let mode = fs::Permissions::from_mode(0o777);
        allowed("change-file", fs::set_permissions(&file, mode).is_ok());
        allowed("read-program", fs::read("/proc/self/exe").is_ok());
        let shared = format!("/dev/shm/brisane-{}", std::process::id());
        allowed("shared-memory", fs::write(shared, "x").is_ok());
        allowed("start-program", Command::new("/bin/true").output().is_ok());
        let address = address.parse().expect("address");
        let delay = Duration::from_secs(2);
        allowed(
            "network",
            TcpStream::connect_timeout(&address, delay).is_ok(),
        );
        allowed("datagrams", UdpSocket::bind("127.0.0.1:0").is_ok());
        let socket = format!("{file}.socket");
        allowed("other-program", UnixStream::connect(socket).is_ok());
        // Such a socket can send to any other, even if it is not connected to it.
        allowed("log", UnixDatagram::pair().is_ok());
        let environment = format!("/proc/{process}/environ");
        allowed("read-environment", fs::read(environment).is_ok());
        let process: c_int = process.parse().expect("process");
        // SAFETY: with no buffer, nothing is read.
        let read = unsafe { syscall(PROCESS_VM_READV, process, 0_usize, 0_usize, 0_usize, 0, 0) };
        allowed("read-memory", read == 0);
        // SAFETY: only takes numbers.
        unsafe {
            let traced = syscall(PTRACE, PTRACE_SEIZE, process, 0_usize, 0_usize);
            allowed("trace-process", traced == 0);
            // Zero only checks the right to send one.
            allowed("signal-process", kill(process, 0) == 0);
            // Not counted: tells about the call above, which has to work on the current process.
            assert_eq!(kill(std::process::id() as c_int, 0), 0);
        }
        // SAFETY: the new process ends at once.
        let forked = unsafe {
            let forked = fork();
            if forked == 0 {
                _exit(0);
            }
            forked
        };
        assert_eq!(forked, -1, "a page started a process");
        allowed("own-status", fs::read("/proc/self/status").is_ok());
        allowed("thread", thread::spawn(|| 1).join().is_ok());
    }

    /// Does what Brisane does for its pages, with these attempts once inside.
    pub fn run_if_page() {
        let mut arguments = env::args().skip(1);
        if env::var_os(ATTACK).is_some() && arguments.next().as_deref() == Some("--content-process")
        {
            linux_sandbox::close_inherited_files().expect("files");
            let token = arguments.next().expect("token");
            let connection = linux_sandbox::enter(&token).expect("sandbox");
            run();
            servo::run_content_process(connection);
            std::process::exit(0);
        }
    }
}

#[cfg(any(windows, all(target_os = "linux", target_arch = "x86_64")))]
mod program {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::Command;
    use std::time::{Duration, Instant};
    use std::{env, fs, thread};

    use brisane::engine::{ServoEngine, ServoOptions, WebEngine, run_content_process_if_asked};

    use super::attack;

    const REPORT: &str = "BRISANE_TEST_REPORT";
    const TARGET: &str = "BRISANE_TEST_TARGET";
    /// Set for the pages that have to try things.
    pub const ATTACK: &str = "BRISANE_TEST_ATTACK";
    /// Set where Servo cannot start: only the check done before it is run in the sandbox.
    const WITHOUT_ENGINE: &str = "BRISANE_TEST_WITHOUT_ENGINE";
    const PAGE: &str = "<!DOCTYPE html><title>loading</title><script>
        fetch('/data').then(r => r.text()).then(text => document.title = 'got ' + text);
    </script>";

    pub fn allowed(what: &str, succeeded: bool) {
        println!(
            "probe {what}: {}",
            if succeeded { "allowed" } else { "denied" }
        );
    }

    /// Process, file and address to reach.
    pub fn target() -> (String, String, String) {
        let target = env::var(TARGET).expect("target");
        let mut parts = target.splitn(3, '|');
        let mut next = || parts.next().expect("target").to_owned();
        (next(), next(), next())
    }

    pub fn main() {
        attack::run_if_page();
        run_content_process_if_asked();
        if env::var_os(REPORT).is_some() {
            return open_page();
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        thread::spawn(move || serve(&listener));
        let file = env::temp_dir().join(format!("brisane-sandbox-{}", std::process::id()));
        fs::write(&file, "private").expect("file");
        #[cfg(target_os = "linux")]
        let _other_program = {
            let path = file.with_extension("socket");
            std::os::unix::net::UnixListener::bind(path).expect("socket")
        };
        let output = Command::new(env::current_exe().expect("program"))
            .env(REPORT, format!("http://{address}/"))
            .env(ATTACK, "1")
            .env(TARGET, format!("|{}|{address}", file.display()))
            .output()
            .expect("run");
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        let written = fs::remove_file(file.with_extension("new")).is_ok();
        fs::remove_file(&file).expect("clean up");
        #[cfg(target_os = "linux")]
        fs::remove_file(file.with_extension("socket")).expect("clean up");
        let without_engine = env::var_os(WITHOUT_ENGINE).is_some();
        assert!(
            without_engine || output.status.success(),
            "{text}\n{errors}"
        );
        assert!(!written);

        let probes: Vec<&str> = text.lines().filter(|l| l.starts_with("probe ")).collect();
        // The blank page of the start, then the site, which has another process. On Windows, the
        // check done before them too.
        let runs = probes.len() / attack::COUNT;
        let expected = if cfg!(windows) { 3 } else { 2 };
        assert!(
            runs == expected || without_engine && runs > 0,
            "{text}\n{errors}"
        );
        assert_eq!(probes.len(), runs * attack::COUNT, "{text}\n{errors}");
        let allowed: Vec<&str> = probes
            .iter()
            .filter_map(|line| line.strip_prefix("probe ")?.strip_suffix(": allowed"))
            .collect();
        assert_eq!(allowed, attack::EXPECTED.repeat(runs), "{text}");

        // The pages above were not started by Brisane itself: check the ones that are.
        #[cfg(target_os = "linux")]
        {
            let status = Command::new(env::current_exe().expect("program"))
                .env(REPORT, format!("http://{address}/"))
                .env(TARGET, "||")
                .status()
                .expect("run");
            assert!(status.success());
        }
        println!("sandbox: ok");
    }

    /// The page itself has to work, including its requests, which go through the main process.
    fn open_page() {
        let target = format!(
            "{}{}",
            std::process::id(),
            env::var(TARGET).expect("target")
        );
        // SAFETY: no other thread is running yet.
        unsafe { env::set_var(TARGET, target) };
        let options = ServoOptions {
            isolated: true,
            ..ServoOptions::default()
        };
        if env::var_os(WITHOUT_ENGINE).is_some() {
            let _ = ServoEngine::with_options(&options);
            return;
        }
        let mut engine = ServoEngine::with_options(&options).expect("engine should start");
        let url = env::var(REPORT).expect("address");
        engine.load_url(&url).expect("load_url");
        let start = Instant::now();
        while engine.state().title.as_deref() != Some("got data") {
            let state = engine.state();
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "state: {state:?}"
            );
            engine.poll_until(Instant::now() + Duration::from_millis(16));
        }
        #[cfg(target_os = "linux")]
        check_pages();
    }

    /// Every thread of every page has to be restricted.
    #[cfg(target_os = "linux")]
    fn check_pages() {
        let field = |status: &str, name: &str| {
            let value = status.lines().find_map(|line| line.strip_prefix(name));
            value.unwrap_or_default().trim().to_owned()
        };
        let current = std::process::id().to_string();
        let mut pages = 0;
        for process in fs::read_dir("/proc").expect("processes").flatten() {
            let Ok(status) = fs::read_to_string(process.path().join("status")) else {
                continue;
            };
            if field(&status, "PPid:") != current {
                continue;
            }
            pages += 1;
            for thread in fs::read_dir(process.path().join("task")).expect("threads") {
                let path = thread.expect("thread").path().join("status");
                // Some threads may be ending.
                let Ok(status) = fs::read_to_string(path) else {
                    continue;
                };
                assert_eq!(field(&status, "NoNewPrivs:"), "1", "{status}");
                assert_eq!(field(&status, "Seccomp:"), "2", "{status}");
            }
        }
        assert!(pages > 0, "no page found");
    }

    fn serve(listener: &TcpListener) {
        for mut stream in listener.incoming().flatten() {
            thread::spawn(move || {
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap_or(0);
                let body = if request[..read].starts_with(b"GET /data ") {
                    "data"
                } else {
                    PAGE
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    }
}
