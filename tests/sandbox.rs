//! Checks what the process of a page can reach. Not a regular test: this program is also the one of
//! the page, where it first tries everything an attacker would.

#[cfg(not(windows))]
fn main() {
    println!("sandbox: skipped, pages only have one on Windows");
}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(windows)]
mod windows {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::process::Command;
    use std::time::{Duration, Instant};
    use std::{env, fs, thread};

    use brisane::engine::{ServoEngine, ServoOptions, WebEngine, run_content_process_if_asked};

    const REPORT: &str = "BRISANE_TEST_REPORT";
    const TARGET: &str = "BRISANE_TEST_TARGET";
    /// Set where Servo cannot start: only the check done before it is run in the sandbox.
    const WITHOUT_ENGINE: &str = "BRISANE_TEST_WITHOUT_ENGINE";
    const PAGE: &str = "<!DOCTYPE html><title>loading</title><script>
        fetch('/data').then(r => r.text()).then(text => document.title = 'got ' + text);
    </script>";

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(rights: u32, inherit: i32, process: u32) -> isize;
    }

    /// Prints a line for each attempt that succeeds. The parent reads them.
    fn attack() {
        let allowed = |what: &str, succeeded: bool| {
            println!(
                "probe {what}: {}",
                if succeeded { "allowed" } else { "denied" }
            );
        };
        let target = env::var(TARGET).expect("target");
        let (process, file, address) = {
            let mut parts = target.splitn(3, '|');
            let mut next = || parts.next().expect("target").to_owned();
            (next(), next(), next())
        };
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
        // Needed by pages. Also tells that the attempts above are done properly.
        allowed("font", fs::read(r"C:\Windows\Fonts\arial.ttf").is_ok());
    }

    pub fn main() {
        if env::args().nth(1).as_deref() == Some("--sandboxed-content-process") {
            attack();
        }
        run_content_process_if_asked();
        if env::var_os(REPORT).is_some() {
            return open_page();
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        thread::spawn(move || serve(&listener));
        let file = env::temp_dir().join(format!("brisane-sandbox-{}", std::process::id()));
        fs::write(&file, "private").expect("file");
        let output = Command::new(env::current_exe().expect("program"))
            .env(REPORT, format!("http://{address}/"))
            .env(TARGET, format!("|{}|{address}", file.display()))
            .output()
            .expect("run");
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        let written = fs::remove_file(file.with_extension("new")).is_ok();
        fs::remove_file(&file).expect("clean up");
        let without_engine = env::var_os(WITHOUT_ENGINE).is_some();
        assert!(
            without_engine || output.status.success(),
            "{text}\n{errors}"
        );
        assert!(!written);

        let probes: Vec<&str> = text.lines().filter(|l| l.starts_with("probe ")).collect();
        // The check, then the blank page of the start, then the site, which has another process.
        let runs = probes.len() / 12;
        assert!(runs == 3 || without_engine && runs > 0, "{text}\n{errors}");
        assert_eq!(probes.len(), runs * 12, "{text}\n{errors}");
        let allowed: Vec<&&str> = probes.iter().filter(|l| l.ends_with("allowed")).collect();
        assert_eq!(allowed, vec![&"probe font: allowed"; runs], "{text}");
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
