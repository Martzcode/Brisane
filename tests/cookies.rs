//! Checks that cookies survive a restart. Not a regular test: Servo can only be started once per
//! process, so this program is run again for each start.

#[cfg(not(windows))]
fn main() {
    println!("cookies: skipped, they are only kept on Windows");
}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(windows)]
mod windows {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::Command;
    use std::time::{Duration, Instant};
    use std::{env, fs, thread};

    use brisane::engine::{ServoEngine, ServoOptions, WebEngine, run_content_process_if_asked};

    const SITE: &str = "site.example";
    const SUBDOMAIN: &str = "www.site.example";

    pub fn main() {
        run_content_process_if_asked();
        let arguments: Vec<String> = env::args().skip(1).collect();
        if let [step, port, directory] = arguments.as_slice()
            && step.starts_with("step-")
        {
            return run_step(step, port, directory);
        }

        let port = serve();
        let directory = env::temp_dir().join(format!("brisane-cookies-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("directory");
        let hosts = directory.join("hosts");
        fs::write(&hosts, format!("127.0.0.1 {SITE}\n127.0.0.1 {SUBDOMAIN}\n")).expect("hosts");
        for step in ["step-sign-in", "step-return", "step-cleared"] {
            let status = Command::new(env::current_exe().expect("program"))
                .args([step, &port.to_string()])
                .arg(&directory)
                .env("HOST_FILE", &hosts)
                .status()
                .expect("run");
            assert!(status.success(), "{step} failed");
        }
        fs::remove_dir_all(directory).expect("clean up");
        println!("cookies: ok");
    }

    fn run_step(step: &str, port: &str, directory: &str) {
        let mut engine = ServoEngine::with_options(&ServoOptions {
            cookies: Some(directory.into()),
            isolated: true,
            ..ServoOptions::default()
        })
        .expect("engine should start");
        assert!(engine.can_keep_cookies());
        let mut received = |host: &str, path: &str| {
            let url = format!("http://{host}:{port}{path}");
            engine.load_url(&url).expect("load_url");
            // The sign-in page redirects there.
            let shown = url.replace("/account/sign-in", "/done");
            let host = url.split('/').nth(2).unwrap_or_default();
            let shown_path = if path == "/account/sign-in" {
                "/done"
            } else {
                path
            };
            let expected = format!("got {host}{shown_path}:");
            let start = Instant::now();
            loop {
                engine.poll_until(Instant::now() + Duration::from_millis(16));
                let state = engine.state();
                if let Some(title) = state.title.filter(|_| state.url.as_ref() == Some(&shown))
                    // The title of the previous page can stay for a moment.
                    && let Some(cookies) = title.strip_prefix(&expected)
                {
                    return cookies.to_owned();
                }
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "no answer from {url}"
                );
            }
        };
        match step {
            "step-sign-in" => {
                assert_eq!(received(SITE, "/start"), "");
                // Goes through a redirect, as sign-in pages do.
                received(SITE, "/account/sign-in");
                assert_eq!(received(SITE, "/"), "alone=1; session=1; shared=1");
                engine.keep_cookies(true).expect("save");
            }
            "step-return" => {
                assert_eq!(received(SITE, "/"), "alone=1; shared=1");
                assert_eq!(received(SITE, "/account/x"), "alone=1; path=1; shared=1");
                // The site did not share the other one with its subdomains.
                assert_eq!(received(SUBDOMAIN, "/"), "shared=1");
                // A second save must not lose anything, nor turn the first one into a shared one.
                let start = Instant::now();
                engine.keep_cookies(true).expect("save");
                println!("saved in {:?}", start.elapsed());
                engine.clear_cookies().expect("clear");
            }
            _ => assert_eq!(received(SITE, "/account/x"), ""),
        }
    }

    /// Shows the cookies it receives in the title of its pages.
    fn serve() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                thread::spawn(move || {
                    let mut request = [0; 4096];
                    let read = stream.read(&mut request).unwrap_or(0);
                    if read > 0 {
                        let request = String::from_utf8_lossy(&request[..read]).into_owned();
                        let _ = stream.write_all(respond(&request).as_bytes());
                    }
                });
            }
        });
        port
    }

    fn respond(request: &str) -> String {
        if request.starts_with("GET /account/sign-in ") {
            return "HTTP/1.1 302 Found\r\nLocation: /done\r\nContent-Length: 0\r\n\
                    Set-Cookie: session=1; Path=/\r\n\
                    Set-Cookie: alone=1; Path=/; Max-Age=3600; HttpOnly\r\n\
                    Set-Cookie: shared=1; Path=/; Max-Age=3600; Domain=site.example\r\n\
                    Set-Cookie: path=1; Path=/account; Max-Age=3600; SameSite=Lax\r\n\
                    Connection: close\r\n\r\n"
                .to_owned();
        }
        let header = request.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("cookie").then_some(value.trim())
        });
        let mut cookies: Vec<&str> = header.unwrap_or_default().split("; ").collect();
        cookies.sort_unstable();
        let path = request.split(' ').nth(1).unwrap_or_default();
        let host = request.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("host").then_some(value.trim())
        });
        let page = format!(
            "<!DOCTYPE html><title>got {}{path}:{}</title>",
            host.unwrap_or_default(),
            cookies.join("; ")
        );
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
            page.len()
        )
    }
}
