//! Downloads started by pages and files sent to them, with pages served from localhost. In its own
//! file because Servo can only be started once per process.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{
    Content, Cursor, EngineRequest, InputEvent, MouseButton, Point, ServoEngine, ServoOptions,
    WebEngine, run_content_process_if_asked,
};

const TIMEOUT: Duration = Duration::from_secs(60);
/// Larger than the pieces read from a page.
const BLOB_SIZE: usize = 9_000_000;
const SECRET: &str = "content of the file to send";

const PAGE: &str = r#"<!DOCTYPE html><html><head><title>files</title><style>
body { margin: 0 } a, input, button { position: absolute; left: 0; width: 200px; height: 20px }
</style></head><body>
<a style="top:0" href="/archive.zip">archive</a>
<a style="top:20px" href="/attachment">page sent as an attachment</a>
<a style="top:40px" href="/redirect">other site</a>
<a style="top:60px" href="/text" download="notes.txt">text</a>
<a style="top:80px" href="/archive.zip" target="_blank">new tab</a>
<form method="post" action="/form"><button style="top:100px">form</button></form>
<button style="top:120px" onclick="saveBlob()">blob</button>
<a style="top:140px" href="data:text/plain;base64,aGVsbG8=" download>data</a>
<button style="top:160px" onclick="for (let i = 0; i < 8; i++) saveText(i)">many</button>
<a style="top:180px" href="/endless">endless</a>
<a style="top:200px" href="/cut">cut</a>
<input style="top:220px" id="file" type="file" accept=".txt,.PNG,.a*b" multiple>
<script>
function saveBlob() {
    const bytes = new Uint8Array(9000000);
    for (let i = 0; i < bytes.length; i++) bytes[i] = i % 251;
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([bytes]));
    link.download = "../made here.bin";
    link.click();
    URL.revokeObjectURL(link.href);
}
function saveText(i) {
    const link = document.createElement("a");
    link.href = "data:,text";
    link.download = i + ".txt";
    link.dispatchEvent(new MouseEvent("click"));
}
file.onchange = async () => {
    const texts = await Promise.all([...file.files].map(item => item.text()));
    document.title = [...file.files].map(item => item.name).join() + "=" + texts.join();
};
</script></body></html>"#;

#[derive(Default)]
struct Log {
    requests: Mutex<Vec<String>>,
    /// Bytes sent for the file that never ends.
    sent: AtomicUsize,
    interrupted: AtomicUsize,
}

fn answer(mut stream: TcpStream, other: Option<&str>, log: &Log) {
    let mut request = [0; 4096];
    let read = stream.read(&mut request).unwrap_or(0);
    let request = String::from_utf8_lossy(&request[..read]);
    let mut words = request.split(' ');
    let (Some(method), Some(path)) = (words.next(), words.next()) else {
        return;
    };
    log.requests
        .lock()
        .expect("log")
        .push(format!("{method} {path}"));
    let zip = "Content-Type: application/zip";
    let (status, headers, body) = match (method, path) {
        (_, "/") => ("200 OK", "Content-Type: text/html", PAGE),
        (_, "/archive.zip") => ("200 OK", zip, "zipped"),
        (_, "/attachment") => (
            "200 OK",
            "Content-Type: text/html\r\nContent-Disposition: attachment; filename=\"a page.html\"",
            "<script>document.title = 'ran'</script>",
        ),
        (_, "/redirect") => {
            let location = format!("Location: {}archive.zip", other.unwrap_or_default());
            let _ = write!(
                stream,
                "HTTP/1.1 302 Found\r\n{location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return;
        }
        (_, "/text") => ("200 OK", "Content-Type: text/plain", "some text"),
        ("POST", "/form") => ("200 OK", zip, "posted"),
        (_, "/cut") => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n{zip}\r\nContent-Length: 100\r\nConnection: close\r\n\r\nabc"
            );
            return;
        }
        (_, "/endless") => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n{zip}\r\nConnection: close\r\n\r\n"
            );
            while stream.write_all(&[0; 65536]).is_ok() {
                log.sent.fetch_add(65536, Ordering::Relaxed);
            }
            log.interrupted.fetch_add(1, Ordering::Relaxed);
            return;
        }
        _ => ("404 Not Found", "Content-Type: text/plain", ""),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn serve(other: Option<String>, log: Arc<Log>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (other, log) = (other.clone(), log.clone());
            thread::spawn(move || answer(stream, other.as_deref(), &log));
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

fn click(engine: &mut ServoEngine, y: f32) {
    let position = Point { x: 50.0, y };
    engine.send_input(InputEvent::MouseMoved(position));
    for pressed in [true, false] {
        engine.send_input(InputEvent::MouseButton {
            button: MouseButton::Left,
            pressed,
            position,
        });
    }
}

struct Saved {
    name: String,
    size: Option<u64>,
    content: Content,
}

/// Clicks, and returns the file it saves.
fn download(engine: &mut ServoEngine, y: f32) -> Saved {
    click(engine, y);
    next_file(engine)
}

fn next_file(engine: &mut ServoEngine) -> Saved {
    match wait(engine, "file", |engine| engine.take_request()) {
        EngineRequest::Save {
            name,
            size,
            content,
        } => Saved {
            name,
            size,
            content,
        },
        other => panic!("{other:?}"),
    }
}

/// The engine has to keep running: it reads the files made by the pages.
fn read(engine: &mut ServoEngine, mut content: Content) -> std::io::Result<Vec<u8>> {
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buffer = [0; 65536];
        loop {
            match content.0.read(&mut buffer) {
                Ok(0) => return Ok(bytes),
                Ok(read) => bytes.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
    });
    wait(engine, "content", |_| reader.is_finished().then_some(()));
    reader.join().expect("reader")
}

fn main() {
    run_content_process_if_asked();

    let log = Arc::new(Log::default());
    let other = serve(None, log.clone());
    let url = serve(Some(other), log.clone());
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
        (!state.loading && state.title.as_deref() == Some("files")).then_some(())
    });

    // Clicks are lost until the page is drawn.
    wait(&mut engine, "link", |engine| {
        engine.send_input(InputEvent::MouseMoved(Point { x: 50.0, y: 10.0 }));
        (engine.cursor() == Cursor::Pointer).then_some(())
    });

    // From the network. Twice the first one: the cache must not get in the way.
    for (y, name, content) in [
        (10.0, "archive.zip", "zipped"),
        (10.0, "archive.zip", "zipped"),
        (
            30.0,
            "a page.html",
            "<script>document.title = 'ran'</script>",
        ),
        (50.0, "archive.zip", "zipped"),
        (70.0, "notes.txt", "some text"),
        (90.0, "archive.zip", "zipped"),
        (110.0, "form.zip", "posted"),
        (150.0, "download.txt", "hello"),
    ] {
        let file = download(&mut engine, y);
        assert_eq!(file.name, name);
        assert_eq!(file.size, Some(content.len() as u64));
        let received = read(&mut engine, file.content).expect("content");
        assert_eq!(received, content.as_bytes(), "{name}");
        // The page is still there, and the tab opened for the file is not.
        let state = engine.state();
        assert_eq!(state.url.as_ref(), Some(&url));
        assert_eq!(state.title.as_deref(), Some("files"));
        assert!(!state.loading && !state.can_go_forward, "{state:?}");
        assert_eq!(engine.tabs().len(), 1);
    }
    let count = |request: &str| {
        let requests = log.requests.lock().expect("log");
        requests.iter().filter(|item| *item == request).count()
    };
    assert_eq!(count("GET /archive.zip"), 4, "no file is received twice");
    assert_eq!(count("POST /form"), 1);

    // An address typed by the user.
    engine
        .load_url(&format!("{url}archive.zip"))
        .expect("load_url");
    assert_eq!(next_file(&mut engine).name, "archive.zip");
    assert!(!engine.state().loading);

    // Made by the page, which does not wait to forget it.
    let file = download(&mut engine, 130.0);
    assert_eq!(file.name, "../made here.bin");
    assert_eq!(file.size, Some(BLOB_SIZE as u64));
    let received = read(&mut engine, file.content).expect("content");
    let expected: Vec<u8> = (0..BLOB_SIZE).map(|i| (i % 251) as u8).collect();
    assert!(received == expected, "{} bytes", received.len());

    // Too many at once.
    click(&mut engine, 170.0);
    for i in 0..5 {
        assert_eq!(next_file(&mut engine).name, format!("{i}.txt"));
    }
    let refused = wait(&mut engine, "report", |engine| engine.take_request());
    assert!(matches!(refused, EngineRequest::Report(_)), "{refused:?}");
    wait(&mut engine, "end", |engine| {
        let request = engine.take_request();
        assert!(!matches!(request, Some(EngineRequest::Save { .. })));
        engine.poll();
        request.is_none().then_some(())
    });

    // A file nobody reads is not kept in memory, and one nobody wants is interrupted.
    let file = download(&mut engine, 190.0);
    assert_eq!(file.size, None);
    thread::sleep(Duration::from_millis(500));
    let sent = log.sent.load(Ordering::Relaxed);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(log.sent.load(Ordering::Relaxed), sent, "the server waits");
    drop(file);
    wait(&mut engine, "interruption", |_| {
        (log.interrupted.load(Ordering::Relaxed) == 1).then_some(())
    });
    let file = download(&mut engine, 210.0);
    assert!(read(&mut engine, file.content).is_err());

    // Files to send. Their content goes through the sandbox of the page.
    let directory = std::env::temp_dir().join(format!("brisane-files-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("directory");
    let path = directory.join("to send.txt");
    std::fs::write(&path, SECRET).expect("file");
    click(&mut engine, 230.0);
    let request = wait(&mut engine, "picker", |engine| engine.file_request());
    assert!(request.multiple);
    assert_eq!(request.extensions, ["txt", "png"]);
    engine.answer_file_request(None);
    assert!(engine.file_request().is_none());
    click(&mut engine, 230.0);
    wait(&mut engine, "picker", |engine| engine.file_request());
    engine.answer_file_request(Some(vec![path]));
    let expected = format!("to send.txt={SECRET}");
    wait(&mut engine, "content", |engine| {
        (engine.state().title.as_ref() == Some(&expected)).then_some(())
    });
    std::fs::remove_dir_all(directory).expect("clean up");
    println!("files_work: ok");
}
