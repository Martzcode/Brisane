//! Checks that visited pages end up in the persistent cache. In its own file because Servo can only
//! be started once per process.

use std::io::{Read, Write};
use std::time::{Duration, Instant};
use std::{fs, net, thread};

use brisane::engine::{ServoEngine, ServoOptions, WebEngine};

const TITLE: &str = "Cached page";
const RESPONSE: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 47\r\n\
                        Cache-Control: max-age=3600\r\nConnection: close\r\n\r\n\
                        <!DOCTYPE html><title>Cached page</title>cached";

#[test]
fn visited_pages_are_saved_on_exit() {
    let listener = net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/page", listener.local_addr().expect("address"));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                if stream.read(&mut [0; 4096]).unwrap_or(0) > 0 {
                    let _ = stream.write_all(RESPONSE.as_bytes());
                }
            });
        }
    });

    let directory = std::env::temp_dir().join(format!("brisane-http-{}", std::process::id()));
    let options = ServoOptions {
        cache: Some(directory.clone()),
        ..ServoOptions::default()
    };
    let mut engine = ServoEngine::with_options(&options).expect("engine should start");
    engine.load_url(&url).expect("load_url");
    let start = Instant::now();
    while engine.state().loading || engine.state().title.as_deref() != Some(TITLE) {
        assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        engine.poll_until(Instant::now() + Duration::from_millis(50));
    }
    drop(engine);

    // SQLite may still have the page in its journal, next to the database.
    let saved = fs::read_dir(&directory)
        .expect("cache directory")
        .flatten()
        .filter_map(|file| fs::read(file.path()).ok())
        .any(|content| {
            content
                .windows(url.len())
                .any(|part| part == url.as_bytes())
        });
    let _ = fs::remove_dir_all(&directory);
    assert!(saved);
}
