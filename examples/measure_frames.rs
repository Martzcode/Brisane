//! Measures what the user feels: how long a page takes to show up, what each frame costs, and how
//! long the page takes to follow a window resize. Polls like the interface does.
//!
//! Usage: `cargo run --release --example measure_frames URL [POLL_MS]`
//!
//! With `POLL_MS` set to 0, reacts to the engine as the interface does. Otherwise polls it at that
//! interval.

use std::time::{Duration, Instant};

use brisane::engine::{ServoEngine, WebEngine};

const LOAD_LIMIT: Duration = Duration::from_secs(25);
/// The page is considered settled after this long without a new frame.
const QUIET: Duration = Duration::from_secs(2);

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().expect("missing URL");
    let poll_ms = args.next().map_or(0, |arg| arg.parse().expect("POLL_MS"));
    let pause = Duration::from_millis(poll_ms);
    let step_engine = |engine: &mut ServoEngine| {
        if poll_ms == 0 {
            engine.poll_until(Instant::now() + Duration::from_millis(16));
        } else {
            engine.poll();
        }
    };

    let mut engine = ServoEngine::new().expect("engine should start");
    engine.resize(1280, 800);
    engine.load_url(&url).expect("load_url");

    let start = Instant::now();
    let (mut first_paint, mut complete, mut last_frame) = (None, None, None);
    let mut seen_loading = false;
    let (mut polls, mut frames) = (Vec::new(), Vec::new());
    while start.elapsed() < LOAD_LIMIT {
        let step = Instant::now();
        step_engine(&mut engine);
        polls.push(ms(step.elapsed()));
        let step = Instant::now();
        engine.request_frame();
        if let Some(frame) = engine.take_frame() {
            frames.push(ms(step.elapsed()));
            last_frame = Some(start.elapsed());
            let blank = frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[..] == frame.rgba[..4]);
            if first_paint.is_none() && !blank {
                first_paint = last_frame;
            }
        }
        let loading = engine.state().loading;
        seen_loading |= loading;
        if seen_loading && !loading && complete.is_none() {
            complete = Some(start.elapsed());
        }
        if complete.is_some_and(|at| start.elapsed() > at + QUIET) {
            break;
        }
        std::thread::sleep(pause);
    }
    let show =
        |at: Option<Duration>| at.map_or("never".to_owned(), |at| format!("{:.0} ms", ms(at)));
    let summary = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        let at = |ratio: f64| {
            values
                .get(((values.len() as f64 - 1.0) * ratio) as usize)
                .copied()
        };
        format!(
            "n={} median={:.1} p95={:.1} total={:.0} ms",
            values.len(),
            at(0.5).unwrap_or(0.0),
            at(0.95).unwrap_or(0.0),
            values.iter().sum::<f64>()
        )
    };
    println!("first content : {}", show(first_paint));
    println!("load complete : {}", show(complete));
    println!("last frame    : {}", show(last_frame));
    println!("poll          : {}", summary(&mut polls));
    println!("frame         : {}", summary(&mut frames));

    // Dragging the edge of the window: a new size at every interface frame.
    let mut delays = Vec::new();
    for round in 0..12 {
        let width = 1280 - round * 20;
        engine.resize(width, 800);
        let resized = Instant::now();
        while resized.elapsed() < Duration::from_secs(5) {
            step_engine(&mut engine);
            engine.request_frame();
            if engine
                .take_frame()
                .is_some_and(|frame| frame.width == width)
            {
                break;
            }
            std::thread::sleep(pause);
        }
        delays.push(ms(resized.elapsed()));
    }
    println!("resize->frame : {}", summary(&mut delays));
}
