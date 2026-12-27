//! Compares one process for everything with one process for each site.
//!
//! Usage: `cargo run --release --example measure_isolation URL...`, with `BRISANE_ISOLATION` set to
//! isolate sites. Opens each address in its own tab, prints how long it took, then waits so that
//! the memory can be measured from outside.

use std::time::{Duration, Instant};

use brisane::engine::{ServoEngine, ServoOptions, WebEngine, run_content_process_if_asked};

fn run_for(engine: &mut ServoEngine, duration: Duration) {
    let start = Instant::now();
    while start.elapsed() < duration {
        engine.poll_until(Instant::now() + Duration::from_millis(16));
        engine.request_frame();
        engine.take_frame();
    }
}

fn main() {
    run_content_process_if_asked();
    let options = ServoOptions {
        cache: None,
        cookies: None,
        isolated: std::env::var_os("BRISANE_ISOLATION").is_some(),
    };
    let start = Instant::now();
    let mut engine = ServoEngine::with_options(&options).expect("engine should start");
    engine.resize(1280, 800);
    println!("start: {} ms", start.elapsed().as_millis());
    for (index, url) in std::env::args().skip(1).enumerate() {
        if index > 0 {
            engine.open_tab();
        }
        engine.load_url(&url).expect("load_url");
        let start = Instant::now();
        let (mut title, mut complete, mut seen) = (None, None, false);
        while start.elapsed() < Duration::from_secs(20) && complete.is_none() {
            run_for(&mut engine, Duration::from_millis(1));
            let state = engine.state();
            // A new tab starts with a blank page, which loads right away.
            if state.url.is_none_or(|url| url == "about:blank") {
                continue;
            }
            seen |= state.loading;
            if title.is_none() && state.title.is_some() {
                title = Some(start.elapsed().as_millis());
            }
            if seen && !state.loading {
                complete = Some(start.elapsed().as_millis());
            }
        }
        println!("{url}: title {title:?} ms, complete {complete:?} ms");
    }
    run_for(&mut engine, Duration::from_secs(6));
    println!("ready");
    run_for(&mut engine, Duration::from_secs(6));
    for tab in engine.tabs() {
        engine.select_tab(tab.id);
        engine.reload();
        run_for(&mut engine, Duration::from_secs(3));
        let state = engine.state();
        println!("after reload: {:?} {:?}", state.url, state.title);
    }
}
