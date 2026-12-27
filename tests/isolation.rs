//! Checks that a page that crashes does not affect the others. Not a regular test: this program is
//! run again for each site.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{
    PageState, ServoEngine, ServoOptions, WebEngine, run_content_process_if_asked,
};

const TIMEOUT: Duration = Duration::from_secs(60);
/// Counts in its title for as long as it is alive.
const COUNTER: &str = "<!DOCTYPE html><title>0</title><script>
    setInterval(() => document.title = Number(document.title) + 1, 50);
</script>";
const TITLE: &str = "Too deep";
const BUSY_ARGUMENT: &str = "--busy";
const BUSY_TITLE: &str = "Busy";
const BUSY_PAGE: &str =
    "<!DOCTYPE html><title>Busy</title><script>setTimeout(() => { for (;;); }, 200)</script>";

/// Overflows the stack of its process.
fn crashing_page() -> String {
    format!(
        "<!DOCTYPE html><title>{TITLE}</title>{}",
        "<div>".repeat(20_000)
    )
}

/// Each host is a different site, so it gets its own process.
fn serve(host: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap_or(0);
                if read == 0 {
                    return;
                }
                let page = if request[..read].starts_with(b"GET /crash ") {
                    crashing_page()
                } else if request[..read].starts_with(b"GET /busy ") {
                    BUSY_PAGE.to_owned()
                } else {
                    COUNTER.to_owned()
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Cache-Control: no-store\r\nConnection: close\r\n\r\n",
                    page.len()
                );
                let _ = stream.write_all((head + &page).as_bytes());
            });
        }
    });
    format!("http://{host}:{port}/")
}

fn wait(engine: &mut ServoEngine, what: &str, ready: impl Fn(&PageState) -> bool) {
    let start = Instant::now();
    while !ready(&engine.state()) {
        let state = engine.state();
        assert!(start.elapsed() < TIMEOUT, "no {what}; state: {state:?}");
        engine.poll_until(Instant::now() + Duration::from_millis(16));
        engine.request_frame();
        engine.take_frame();
    }
}

fn count(state: &PageState) -> u32 {
    let title = state.title.as_deref().unwrap_or_default();
    title.parse().unwrap_or_default()
}

/// Runs this program again on a page that never stops working, and ends it abruptly. The process of
/// the page must not outlive it.
fn check_abrupt_end() {
    let site = serve("127.0.0.1");
    let program = std::env::current_exe().expect("program");
    let mut child = Command::new(program)
        .args([BUSY_ARGUMENT, &format!("{site}busy")])
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut ready = [0; 5];
    let mut output = child.stdout.take().expect("output");
    output
        .read_exact(&mut ready)
        .expect("the page should start");

    // Let the page enter its endless loop.
    thread::sleep(Duration::from_secs(1));
    child.kill().expect("kill");
    child.wait().expect("wait");

    // Every process of the program holds the other end of this pipe until it ends.
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = output.read_to_end(&mut Vec::new());
        let _ = sender.send(());
    });
    receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("a page outlived the program");
}

/// What the program run by `check_abrupt_end` does.
fn show_busy_page(url: &str) -> ! {
    let mut engine = ServoEngine::with_options(&ServoOptions {
        isolated: true,
        ..ServoOptions::default()
    })
    .expect("engine should start");
    engine.load_url(url).expect("load_url");
    wait(&mut engine, "busy page", |state| {
        state.title.as_deref() == Some(BUSY_TITLE)
    });
    println!("ready");
    loop {
        engine.poll_until(Instant::now() + Duration::from_millis(16));
    }
}

fn main() {
    run_content_process_if_asked();
    let arguments: Vec<String> = std::env::args().collect();
    if let [_, argument, url] = &arguments[..]
        && argument == BUSY_ARGUMENT
    {
        show_busy_page(url);
    }
    // Ending at the wrong time used to block, but only now and then.
    for _ in 0..3 {
        check_abrupt_end();
    }

    let mut engine = ServoEngine::with_options(&ServoOptions {
        isolated: true,
        ..ServoOptions::default()
    })
    .expect("engine should start");
    let (first_site, second_site) = (serve("127.0.0.1"), serve("localhost"));

    engine.load_url(&first_site).expect("load_url");
    wait(&mut engine, "counter", |state| count(state) > 0);
    let first = engine.active_tab();

    // The crash is noticed, and the tab still tells which page it was.
    engine.open_tab();
    let crash = format!("{second_site}crash");
    engine.load_url(&crash).expect("load_url");
    wait(&mut engine, "crash", |state| state.crashed);
    assert_eq!(engine.state().url, Some(crash));

    // The other page never stopped.
    let second = engine.active_tab();
    engine.select_tab(first);
    assert!(!engine.state().crashed);
    let before = count(&engine.state());
    wait(&mut engine, "sign of life", |state| {
        count(state) > before + 5
    });

    // The tab can be used again, by reloading or by going elsewhere.
    engine.select_tab(second);
    engine.reload();
    wait(&mut engine, "second start", |state| !state.crashed);
    wait(&mut engine, "second crash", |state| state.crashed);
    engine.load_url(&second_site).expect("load_url");
    wait(&mut engine, "page after the crash", |state| {
        count(state) > 0
    });
    assert!(!engine.state().crashed);

    // Nothing keeps the browser from closing.
    let start = Instant::now();
    drop(engine);
    assert!(start.elapsed() < Duration::from_secs(10));
    println!("isolation: ok");
}
