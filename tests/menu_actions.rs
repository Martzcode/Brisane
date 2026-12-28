//! Runs the actions of the context menu that Servo does not provide, against a page served from
//! localhost. In its own file because Servo can only be started once per process.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{
    ContextAction, ContextMenu, EngineRequest, InputEvent, MouseButton, Point, ServoEngine,
    ServoOptions, WebEngine, run_content_process_if_asked,
};

const TIMEOUT: Duration = Duration::from_secs(60);
/// A red pixel followed by a blue one.
const IMAGE: &[u8] = include_bytes!("two_pixels.png");
const PAGE: &str = r#"<!DOCTYPE html><html><head><title>Menu page</title></head>
<body style="margin:0">
<img src="/photo" style="position:absolute;left:0;top:0;width:100px;height:40px">
<a href="/files/data%20one.bin" style="position:absolute;left:0;top:50px;width:100px;height:40px">file</a>
<input id="field" value="two words" style="position:absolute;left:0;top:100px;width:200px;height:40px">
<a href="/missing" style="position:absolute;left:0;top:150px;width:100px;height:40px">missing</a>
<script>
document.title = "ran " + location.pathname;
onload = () => { field.focus(); field.select(); };
</script></body></html>"#;

fn binary() -> Vec<u8> {
    (0..=255).cycle().take(100_000).collect()
}

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]);
                let (status, kind, body) = match request.split(' ').nth(1) {
                    None => return,
                    Some("/") => ("200 OK", "text/html", PAGE.as_bytes().to_vec()),
                    Some("/photo") => ("200 OK", "image/png", IMAGE.to_vec()),
                    Some("/files/data%20one.bin") => {
                        ("200 OK", "application/octet-stream", binary())
                    }
                    _ => ("404 Not Found", "text/plain", vec![]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&[head.as_bytes(), &body].concat());
            });
        }
    });
    format!("http://{address}/")
}

fn wait<T>(
    engine: &mut ServoEngine,
    what: &str,
    mut ready: impl FnMut(&mut ServoEngine) -> Option<T>,
) -> T {
    let start = Instant::now();
    loop {
        engine.poll_until(Instant::now() + Duration::from_millis(5));
        // Hit testing relies on the last painted frame.
        engine.request_frame();
        if let Some(value) = ready(engine) {
            return value;
        }
        let state = engine.state();
        assert!(start.elapsed() < TIMEOUT, "no {what}; state: {state:?}");
    }
}

fn open_menu(engine: &mut ServoEngine, x: f32, y: f32) -> Rc<ContextMenu> {
    let position = Point { x, y };
    engine.send_input(InputEvent::MouseMoved(position));
    for pressed in [true, false] {
        engine.send_input(InputEvent::MouseButton {
            button: MouseButton::Right,
            pressed,
            position,
        });
    }
    wait(engine, "menu", |engine| engine.context_menu())
}

fn request(engine: &mut ServoEngine) -> EngineRequest {
    wait(engine, "request", |engine| engine.take_request())
}

/// Name and content of a file, once it is complete.
fn saved(request: EngineRequest) -> (String, Vec<u8>) {
    let EngineRequest::Save {
        name, mut content, ..
    } = request
    else {
        panic!("a file should be saved, not {request:?}");
    };
    let mut bytes = Vec::new();
    let mut buffer = [0; 65536];
    loop {
        match content.0.read(&mut buffer) {
            Ok(0) => return (name, bytes),
            Ok(read) => bytes.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => panic!("incomplete file: {error}"),
        }
    }
}

fn main() {
    run_content_process_if_asked();

    let url = serve();
    let mut engine = ServoEngine::with_options(&ServoOptions {
        isolated: true,
        ..ServoOptions::default()
    })
    .expect("engine should start");
    engine.resize(600, 400);
    engine.set_focused(true);
    engine.load_url(&url).expect("load_url");
    wait(&mut engine, "page", |engine| {
        let state = engine.state();
        (!state.loading && state.title.as_deref() == Some("ran /")).then_some(())
    });

    // Files.
    let mut choose = |x, y, action| {
        open_menu(&mut engine, x, y);
        engine.close_context_menu(Some(action));
        request(&mut engine)
    };
    let file = saved(choose(20.0, 70.0, ContextAction::SaveLink));
    assert_eq!(file, ("data one.bin".to_owned(), binary()));
    let image = saved(choose(20.0, 20.0, ContextAction::SaveImage));
    assert_eq!(image, ("photo.png".to_owned(), IMAGE.to_vec()));
    let EngineRequest::CopyImage(pixels) = choose(20.0, 20.0, ContextAction::CopyImage) else {
        panic!("the image should be copied");
    };
    assert_eq!((pixels.width, pixels.height), (2, 1));
    assert_eq!(pixels.rgba, [255, 0, 0, 255, 0, 0, 255, 255]);
    let missing = choose(20.0, 170.0, ContextAction::SaveLink);
    assert!(matches!(missing, EngineRequest::Report(_)), "{missing:?}");

    // Windows.
    for (action, private) in [
        (ContextAction::OpenLinkInWindow, false),
        (ContextAction::OpenLinkInPrivateWindow, true),
    ] {
        let url = format!("{url}files/data%20one.bin");
        let request = choose(20.0, 70.0, action);
        assert!(
            matches!(&request, EngineRequest::OpenWindow { url: opened, private: is_private }
                if *opened == url && *is_private == private),
            "{request:?}"
        );
    }

    // The whole page.
    engine.run_page_action(ContextAction::SavePage);
    let page = saved(request(&mut engine));
    assert_eq!(page, ("ran /.html".to_owned(), PAGE.as_bytes().to_vec()));
    engine.run_page_action(ContextAction::Screenshot);
    let (name, content) = saved(request(&mut engine));
    assert_eq!(name, "Screenshot 127.0.0.1.png");
    assert!(content.starts_with(b"\x89PNG"));

    // The selected text.
    let menu = open_menu(&mut engine, 20.0, 120.0);
    assert_eq!(menu.selection.as_deref(), Some("two words"));
    engine.close_context_menu(None);

    // The source is shown as text: its script does not run, so the title is not set.
    let first = engine.active_tab();
    engine.run_page_action(ContextAction::ViewSource);
    wait(&mut engine, "source", |engine| {
        let state = engine.state();
        let is_source = state.url == Some(format!("view-source:{url}"));
        (is_source && !state.loading).then_some(())
    });
    assert_eq!(engine.tabs().len(), 2);
    assert_ne!(engine.active_tab(), first);
    let title = engine.state().title;
    assert_ne!(title.as_deref(), Some("ran /"));
    engine.close_tab(engine.active_tab());
    assert_eq!(engine.state().title.as_deref(), Some("ran /"));
    println!("menu_actions_work: ok");
}
