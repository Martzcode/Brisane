//! Measures page load and rendering latency through the `WebEngine` trait.
//!
//! Usage: `cargo run --release --example measure_load [URL]`
//!
//! Without a URL, a small page served from localhost is used, which isolates rendering cost
//! from network cost. Always measure with `--release`: debug builds of Servo are very slow.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{ServoEngine, WebEngine};

const TIMEOUT: Duration = Duration::from_secs(60);
const RESIZE_ROUNDS: usize = 10;
const PAGE: &str = "<!DOCTYPE html><html><head><title>Local page</title></head>\
                    <body style=\"margin:0;background:#336699\"><h1>Local page</h1></body></html>";

fn serve_local_page() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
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

/// Polls the engine until `done` returns true, and returns the time it took.
fn wait_for(
    engine: &mut dyn WebEngine,
    what: &str,
    mut done: impl FnMut(&mut dyn WebEngine) -> bool,
) -> Duration {
    let start = Instant::now();
    loop {
        engine.poll();
        if done(engine) {
            return start.elapsed();
        }
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn main() {
    let url = std::env::args().nth(1).unwrap_or_else(serve_local_page);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("build profile : {profile}");
    println!("url           : {url}");

    let started = Instant::now();
    let mut engine = ServoEngine::new().expect("engine should start");
    println!("engine startup: {:8.1} ms", ms(started.elapsed()));

    engine.resize(1280, 800);
    let load_start = Instant::now();
    engine.load_url(&url).expect("load_url");

    let mut seen_loading = false;
    wait_for(&mut engine, "page load", |e| {
        let state = e.state();
        seen_loading |= state.loading;
        seen_loading && !state.loading
    });
    println!("load complete : {:8.1} ms", ms(load_start.elapsed()));

    let title = engine.state().title;
    println!("page title    : {title:?}");

    let first_frame = wait_for(&mut engine, "first frame", |e| {
        e.request_frame();
        e.take_frame().is_some()
    });
    println!(
        "first frame   : {:8.1} ms after load complete",
        ms(first_frame)
    );
    println!("total         : {:8.1} ms", ms(load_start.elapsed()));

    // Resize latency models dragging the window edge: every resize needs a new frame.
    let mut samples: Vec<f64> = Vec::new();
    for round in 0..RESIZE_ROUNDS {
        let (width, height) = if round % 2 == 0 {
            (1000, 700)
        } else {
            (1280, 800)
        };
        engine.resize(width, height);
        let elapsed = wait_for(&mut engine, "frame after resize", |e| {
            e.request_frame();
            e.take_frame().is_some()
        });
        samples.push(ms(elapsed));
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    println!(
        "resize->frame : min {:.1} / median {:.1} / max {:.1} ms ({RESIZE_ROUNDS} samples)",
        samples[0],
        samples[samples.len() / 2],
        samples[samples.len() - 1]
    );
}
