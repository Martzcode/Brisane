//! Searches in a page served from localhost. In its own file because Servo can only be started once
//! per process.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{
    FindResult, FindStep, ServoEngine, ServoOptions, WebEngine, run_content_process_if_asked,
};

const TIMEOUT: Duration = Duration::from_secs(20);
/// The title follows what is selected, whether it is on screen, and the spying of the page.
const PAGE: &str = r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Needle</title>
<style>.area { height: 100px; overflow: auto }</style></head><body>
<p>First ne<a href="/other">ed</a>le.</p>
<p style="display:none">needle</p><p style="visibility:hidden">needle</p>
<script>/* needle */</script>
<p>nee</p><p>dle</p>
<div style="height:3000px"></div>
<div class="area"><div style="height:900px"></div><p>NÉÉDLE two</p></div>
<div id="host"></div>
<pre id="long" style="line-height:20px"></pre>
<p id="words"></p>
<script>
host.attachShadow({ mode: "open" }).innerHTML = "<p>needle in the shadow</p>";
long.textContent = "line\n".repeat(500) + "last needle\n" + "line\n".repeat(500);
const some = count => Array.from({ length: count }, (_, i) => "word ".repeat(i % 3) + "illimited").join(" ");
words.innerHTML = some(3000) + " <span id=near>here</span> haystack " + some(1500);
setInterval(() => {
    const selection = getSelection();
    if (!selection.rangeCount) { document.title = "Needle"; return; }
    const range = selection.getRangeAt(0);
    const text = range.toString();
    // Servo only gives the position of the elements.
    const { data, parentElement } = range.startContainer;
    let { top, bottom } = (parentElement.id === "words" ? near : parentElement).getBoundingClientRect();
    if (parentElement === long) {
        top += 20 * (data.slice(0, range.startOffset).split("\n").length - 1);
        bottom = top + 20;
    }
    const isVisible = bottom > top && top >= 0 && bottom <= innerHeight;
    document.title = JSON.stringify(text) + " " + isVisible;
}, 20);
</script></body></html>"#;

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{PAGE}",
                PAGE.len()
            );
        }
    });
    format!("http://{address}/")
}

fn wait(engine: &mut ServoEngine, what: &str, ready: impl Fn(&ServoEngine) -> bool) {
    let start = Instant::now();
    while !ready(engine) {
        engine.poll_until(Instant::now() + Duration::from_millis(5));
        engine.request_frame();
        let (state, result) = (engine.state(), engine.find_result());
        assert!(start.elapsed() < TIMEOUT, "no {what}; {state:?} {result:?}");
    }
}

fn main() {
    run_content_process_if_asked();

    let mut engine = ServoEngine::with_options(&ServoOptions {
        isolated: true,
        ..ServoOptions::default()
    })
    .expect("engine should start");
    engine.resize(600, 400);
    engine.load_url(&serve()).expect("load_url");
    wait(&mut engine, "page", |engine| {
        let state = engine.state();
        !state.loading && state.title.as_deref() == Some("Needle")
    });

    for (step, current, selected) in [
        (FindStep::Stay, 1, Some("needle")),
        (FindStep::Next, 2, Some("NÉÉDLE")),
        // What is selected in a shadow tree is not given to the page.
        (FindStep::Next, 3, None),
        (FindStep::Next, 4, Some("needle")),
        (FindStep::Next, 1, Some("needle")),
        (FindStep::Previous, 4, Some("needle")),
    ] {
        engine.find("needle", step);
        let expected = Some(FindResult { current, total: 4 });
        wait(&mut engine, "result", |engine| {
            engine.find_result() == expected
        });
        if let Some(selected) = selected {
            let title = format!("\"{selected}\" true");
            wait(&mut engine, &title, |engine| {
                engine.state().title.as_ref() == Some(&title)
            });
        }
    }

    // Far inside of a long paragraph.
    engine.find("haystack", FindStep::Next);
    let title = "\"haystack\" true";
    wait(&mut engine, title, |engine| {
        engine.state().title.as_deref() == Some(title)
    });

    engine.find("missing", FindStep::Stay);
    let nothing = Some(FindResult::default());
    wait(&mut engine, "answer", |engine| {
        engine.find_result() == nothing
    });
    wait(&mut engine, "deselection", |engine| {
        engine.state().title.as_deref() == Some("Needle")
    });
    engine.stop_finding();
    assert_eq!(engine.find_result(), None);
    println!("find_works: ok");
}
