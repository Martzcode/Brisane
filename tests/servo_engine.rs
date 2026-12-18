//! Integration test of the Servo adapter, against a page served from localhost.
//!
//! Servo can only be started once per process, so everything lives in a single test.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{EngineError, Frame, ServoEngine, WebEngine};

const TITLE: &str = "Brisane test page";
const PAGE: &str = "<!DOCTYPE html><html><head><title>Brisane test page</title></head>\
                    <body style=\"margin:0;background:#ff0000\"></body></html>";
const TIMEOUT: Duration = Duration::from_secs(60);

/// Serves `PAGE` on a free local port and returns its URL.
fn serve_page() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            // One thread per connection: browsers may open idle connections.
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                if stream.read(&mut buf).unwrap_or(0) == 0 {
                    return;
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{PAGE}",
                    PAGE.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    format!("http://127.0.0.1:{port}/")
}

fn wait_until(
    engine: &mut impl WebEngine,
    what: &str,
    mut done: impl FnMut(&mut dyn WebEngine) -> bool,
) {
    let start = Instant::now();
    while !done(engine) {
        assert!(
            start.elapsed() < TIMEOUT,
            "timed out waiting for {what}; state: {:?}",
            engine.state()
        );
        engine.poll();
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn loads_and_renders_a_local_page() {
    let url = serve_page();
    let mut engine = ServoEngine::new().expect("engine should start");

    // Disallowed schemes never reach the engine.
    assert!(matches!(
        engine.load_url("file:///etc/passwd"),
        Err(EngineError::InvalidUrl(_))
    ));

    engine.resize(320, 240);
    engine.load_url(&url).expect("load_url");

    wait_until(&mut engine, "page title", |e| {
        let state = e.state();
        !state.loading && state.title.as_deref() == Some(TITLE)
    });
    let state = engine.state();
    assert_eq!(state.url.as_deref(), Some(url.as_str()));
    assert!(!state.can_go_forward);

    // Request frames until one comes back.
    let mut frame: Option<Frame> = None;
    wait_until(&mut engine, "a rendered frame", |e| {
        e.request_frame();
        frame = e.take_frame();
        frame.is_some()
    });
    let frame = frame.expect("frame");
    assert!(frame.width > 0 && frame.height > 0);
    assert_eq!(
        frame.rgba.len(),
        frame.width as usize * frame.height as usize * 4
    );
    // The page background is pure red: check the center pixel.
    let center = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
    assert_eq!(&frame.rgba[center..center + 4], &[255, 0, 0, 255]);
}
