//! Integration test of the Servo adapter, against a page served from localhost.
//!
//! Servo can only be started once per process, so everything lives in a single program.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use brisane::engine::{
    ContextAction, ContextMenu, ContextMenuItem, Cursor, DialogAnswer, DialogKind, EngineError,
    Frame, InputEvent, Key, Modifiers, MouseButton, Point, SelectItem, ServoEngine, ServoOptions,
    WebEngine, run_content_process_if_asked,
};

const TITLE: &str = "Brisane test page";
const PAGE: &str = "<!DOCTYPE html><html><head><title>Brisane test page</title></head>\
                    <body style=\"margin:0;background:#ff0000\"></body></html>";
/// Reports what it receives through its title.
const INPUT_PAGE: &str = r#"<!DOCTYPE html><html><head><title>input</title></head>
<body style="margin:0;height:5000px">
<input id="field" style="position:absolute;left:0;top:0;width:200px;height:40px">
<a href="file:///etc/passwd" style="position:absolute;left:0;top:50px;width:200px;height:40px">file</a>
<a href="/" style="position:absolute;left:0;top:100px;width:200px;height:40px">home</a>
<img src="data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==" style="position:absolute;left:250px;top:0;width:40px;height:40px">
<a target="_blank" onclick="window.open('/')" href="/" style="position:absolute;left:0;top:200px;width:200px;height:40px">tab</a>
<select id="list" style="position:absolute;left:0;top:150px;width:200px;height:40px">
<option>first</option><optgroup label="group"><option disabled>second</option><option>third</option></optgroup>
</select>
<script>
document.getElementById("list").addEventListener("change", event => {
    document.title = "chose " + event.target.value;
});
const field = document.getElementById("field");
field.addEventListener("focus", () => document.title = "focused");
field.addEventListener("input", () => document.title = "typed " + field.value);
document.links[0].addEventListener("click", () => document.title = "file clicked");
// Cancelled, so that running the tests never changes the clipboard of the machine.
for (const type of ["copy", "cut", "paste"]) {
    addEventListener(type, event => { event.preventDefault(); document.title = type; });
}
addEventListener("scroll", () => document.title = "scrolled " + (scrollY > 0));
</script></body></html>"#;
/// Squares of 40 pixels: icons made with masks, then colors multiplied with each other.
const DRAWING_PAGE: &str = r#"<!DOCTYPE html><html><head><title>drawing</title><style>
body { margin: 0; background: white }
div { position: absolute; top: 0; width: 40px; height: 40px; background-color: #0000ff }
.half { mask-image: url('data:image/svg+xml,<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M0 0h10v20H0z"/></svg>');
  mask-size: 40px; mask-repeat: no-repeat }
.prefixed { -webkit-mask: url('data:image/svg+xml,<svg xmlns="http://www.w3.org/2000/svg" width="20" height="40"><path fill="red" d="M0 0h20v40H0z"/></svg>') right / 20px 40px no-repeat }
.gradient { mask: linear-gradient(black, black) 0 0 / 20px 40px no-repeat }
.missing { mask-image: url("/missing.png") }
</style></head><body>
<div class="half"></div>
<div class="prefixed" style="left:40px"></div>
<div class="gradient" style="left:80px;background-color:#00ff0080"></div>
<div class="missing" style="left:120px"></div>
<div style="left:160px;background-color:#ffff00">
<div style="background-color:#00ffff;mix-blend-mode:multiply"></div></div>
</body></html>"#;
const TIMEOUT: Duration = Duration::from_secs(60);

/// Serves `INPUT_PAGE` on `/input` and `PAGE` elsewhere, on a free local port. Returns the URL
/// of the root.
fn serve_page() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            // One thread per connection: browsers may open idle connections.
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).unwrap_or(0);
                if read == 0 {
                    return;
                }
                if buf[..read].starts_with(b"GET /never") {
                    // Like a server that hangs, until the browser gives up.
                    let _ = stream.read(&mut buf);
                    return;
                }
                if buf[..read].starts_with(b"GET /late ") {
                    thread::sleep(Duration::from_secs(1));
                }
                let page = if buf[..read].starts_with(b"GET /input ") {
                    INPUT_PAGE
                } else if buf[..read].starts_with(b"GET /preferences ") {
                    PREFERENCES_PAGE
                } else if buf[..read].starts_with(b"GET /fonts ") {
                    FONT_PAGE
                } else if buf[..read].starts_with(b"GET /drawing ") {
                    DRAWING_PAGE
                } else if buf[..read].starts_with(b"GET /fullscreen ") {
                    FULLSCREEN_PAGE
                } else if buf[..read].starts_with(b"GET /late ") {
                    "<!DOCTYPE html><title>late</title>"
                } else if buf[..read].starts_with(b"GET /two-links ") {
                    TWO_LINKS_PAGE
                } else if buf[..read].starts_with(b"GET /stubborn ") {
                    STUBBORN_PAGE
                } else if buf[..read].starts_with(b"GET /dialogs ") {
                    DIALOG_PAGE
                } else {
                    PAGE
                };
                // Without optimizations, the script thread needs more stack for each level on
                // macOS and Windows.
                // This is still more than the 400 levels that used to be too many.
                let levels = if cfg!(all(any(target_os = "macos", windows), debug_assertions)) {
                    500
                } else {
                    1000
                };
                let deep = format!(
                    "<!DOCTYPE html><title>deep</title>{}",
                    "<div>".repeat(levels)
                );
                let page = if buf[..read].starts_with(b"GET /deep ") {
                    &deep
                } else {
                    page
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{page}",
                    page.len()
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

fn wait_for_title(engine: &mut ServoEngine, title: &str) {
    wait_until(engine, title, |e| {
        // Hit testing relies on the last painted frame.
        e.request_frame();
        let state = e.state();
        !state.loading && state.title.as_deref() == Some(title)
    });
}

/// Clicks again from time to time: the first click is lost if nothing was painted yet.
fn click_for_fullscreen(engine: &mut ServoEngine) {
    let mut clicked: Option<Instant> = None;
    let start = Instant::now();
    while !engine.is_fullscreen() {
        assert!(start.elapsed() < TIMEOUT, "no full screen");
        if clicked.is_none_or(|clicked| clicked.elapsed() > Duration::from_secs(2)) {
            clicked = Some(Instant::now());
            click(engine, 50.0, 50.0);
        }
        engine.request_frame();
        engine.poll();
        thread::sleep(Duration::from_millis(5));
    }
}

fn click(engine: &mut ServoEngine, x: f32, y: f32) {
    click_with(engine, MouseButton::Left, x, y);
}

fn click_with(engine: &mut ServoEngine, button: MouseButton, x: f32, y: f32) {
    let position = Point { x, y };
    engine.send_input(InputEvent::MouseMoved(position));
    for pressed in [true, false] {
        engine.send_input(InputEvent::MouseButton {
            button,
            pressed,
            position,
        });
    }
}

fn press(engine: &mut ServoEngine, key: Key) {
    press_with(engine, key, Modifiers::default());
}

fn press_with(engine: &mut ServoEngine, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        engine.send_input(InputEvent::Key {
            key: key.clone(),
            pressed,
            repeat: false,
            modifiers,
        });
    }
}

fn check_cursor(engine: &mut ServoEngine, x: f32, y: f32, cursor: Cursor) {
    engine.send_input(InputEvent::MouseMoved(Point { x, y }));
    wait_until(engine, &format!("{cursor:?} cursor"), |e| {
        e.cursor() == cursor
    });
}

/// Tells the preferences it receives.
const PREFERENCES_PAGE: &str = r#"<!DOCTYPE html><title>preferences</title><script>
const dark = matchMedia("(prefers-color-scheme: dark)");
const show = () => document.title = devicePixelRatio + " " + dark.matches;
show();
onresize = show;
dark.addEventListener("change", show);
</script>"#;

/// Expects a scale factor of 2, and leaves a single tab.
fn check_preferences(engine: &mut ServoEngine, root: &str) {
    let url = format!("{root}preferences");
    engine.load_url(&url).expect("load_url");
    wait_for_title(engine, "2 false");
    assert_eq!(engine.zoom(), 1.0);

    // The pages that are already open follow, and so do the next ones.
    engine.set_default_zoom(1.5);
    engine.set_dark(true);
    wait_for_title(engine, "3 true");
    let first = engine.active_tab();
    engine.open_tab();
    engine.load_url(&url).expect("load_url");
    wait_for_title(engine, "3 true");

    // Each tab can then have its own zoom.
    engine.set_zoom(0.5);
    wait_for_title(engine, "1 true");
    engine.close_tab(engine.active_tab());
    assert_eq!(engine.active_tab(), first);
    assert_eq!(engine.zoom(), 1.5);
    engine.set_default_zoom(1.0);
    engine.set_dark(false);
    wait_for_title(engine, "2 false");
}

/// Sites wait for this answer before drawing in a canvas.
const FONT_PAGE: &str = r#"<!DOCTYPE html><title>fonts</title><script>
document.fonts.load("10px sans-serif").then(() => document.title = "fonts ready");
</script>"#;

/// Asks for the whole screen by itself, then for each click.
const FULLSCREEN_PAGE: &str = r#"<!DOCTYPE html><title>loading</title><body>
<div style="width: 200px; height: 100px"></div><script>
const box = document.querySelector("div");
document.onfullscreenchange = () => {
    document.title = document.fullscreenElement ? "full" : "normal";
};
onclick = () => box.requestFullscreen();
box.requestFullscreen().then(() => {}, () => document.title = "refused");
</script>"#;
/// Follows a link to a server that hangs, then another one.
const TWO_LINKS_PAGE: &str = r#"<!DOCTYPE html><title>two links</title><script>
onload = () => setTimeout(() => {
    location.href = "/never";
    setTimeout(() => location.href = "/late", 300);
}, 0);
</script>"#;
/// Keeps going elsewhere, to prevent the user from leaving.
const STUBBORN_PAGE: &str = r#"<!DOCTYPE html><title>stubborn</title><script>
let count = 0;
setInterval(() => location.href = "/never" + count++, 20);
</script>"#;

/// The last address wins, even if the page before it did not arrive yet.
fn check_changing_address(engine: &mut ServoEngine, root: &str) {
    let keep_polling = |engine: &mut ServoEngine| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            engine.poll();
            thread::sleep(Duration::from_millis(5));
        }
    };
    let load = |engine: &mut ServoEngine, page: &str| {
        engine.load_url(&format!("{root}{page}")).expect("load_url");
    };
    load(engine, "never");
    keep_polling(engine);
    load(engine, "late");
    wait_for_title(engine, "late");

    // Without any delay either.
    for page in ["", "never", "late", "never", ""] {
        load(engine, page);
    }
    wait_for_title(engine, TITLE);

    load(engine, "two-links");
    wait_for_title(engine, "late");

    load(engine, "stubborn");
    wait_until(engine, "the stubborn page", |e| {
        e.state().title.as_deref() == Some("stubborn")
    });
    keep_polling(engine);
    load(engine, "late");
    wait_for_title(engine, "late");
}

/// The page runs each step in turn, and puts the answers in its title.
const DIALOG_PAGE: &str = r#"<!DOCTYPE html><title>dialogs</title><script>
setTimeout(() => {
    alert("one");
    const answers = [confirm("two"), confirm("three"), prompt("four", "default"), prompt("five")];
    document.title = "answers " + JSON.stringify(answers);
    alert("blocked from here");
    document.title = "done " + confirm("blocked too");
}, 0);
</script>"#;

fn check_dialogs(engine: &mut ServoEngine, root: &str) {
    engine
        .load_url(&format!("{root}dialogs"))
        .expect("load_url");
    let accept = |text: &str| DialogAnswer::Accepted(text.to_owned());
    let steps = [
        ("one", accept(""), false),
        ("two", accept(""), false),
        ("three", DialogAnswer::Cancelled, false),
        ("four", accept("typed"), false),
        ("five", DialogAnswer::Cancelled, false),
        ("blocked from here", accept(""), true),
    ];
    for (index, (message, answer, block_next)) in steps.into_iter().enumerate() {
        wait_until(engine, message, |e| {
            // The name of the site may come right after.
            e.dialog()
                .is_some_and(|dialog| dialog.message == message && dialog.site == "127.0.0.1")
        });
        let dialog = engine.dialog().expect("dialog");
        assert_eq!(dialog.repeated, index > 0);
        if message == "four" {
            let default = "default".to_owned();
            assert_eq!(dialog.kind, DialogKind::Prompt { default });
        }
        if message == "blocked from here" {
            let answers = r#"answers [true,false,"typed",null]"#;
            assert_eq!(engine.state().title.as_deref(), Some(answers));
        }
        engine.answer_dialog(answer, block_next);
    }
    wait_for_title(engine, "done false");

    // Leaving a page that waits for an answer must work, and the next page can open dialogs again.
    engine.reload();
    wait_until(engine, "the first dialog again", |e| e.dialog().is_some());
    engine.load_url(root).expect("load_url");
    wait_for_title(engine, TITLE);
    assert!(engine.dialog().is_none());
}

/// Center pixel of the next frame.
fn center_pixel(engine: &mut dyn WebEngine) -> Option<[u8; 4]> {
    engine.request_frame();
    let frame = engine.take_frame()?;
    let center = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
    frame.rgba[center..center + 4].try_into().ok()
}

/// Used to display squares instead of icons, and to crash some Intel drivers when multiplying.
fn check_drawing(engine: &mut ServoEngine, root: &str) {
    const WHITE: [u8; 3] = [255; 3];
    const BLUE: [u8; 3] = [0, 0, 255];
    engine
        .load_url(&format!("{root}drawing"))
        .expect("load_url");
    wait_for_title(engine, "drawing");
    wait_until(engine, "the drawings", |engine| {
        engine.request_frame();
        let Some(frame) = engine.take_frame() else {
            return false;
        };
        let colors = [10, 30, 50, 70, 90, 110, 140, 180].map(|x| {
            let pixel = (20 * frame.width as usize + x) * 4;
            [0, 1, 2].map(|part| frame.rgba[pixel + part])
        });
        // Half transparent, rounded in a way or the other.
        let light = [
            colors[4][0].clamp(126, 128),
            255,
            colors[4][2].clamp(126, 128),
        ];
        colors == [BLUE, WHITE, WHITE, BLUE, light, WHITE, WHITE, [0, 255, 0]]
    });
}

/// Ends with a single tab.
fn check_fullscreen(engine: &mut ServoEngine, root: &str) {
    let url = format!("{root}fullscreen");
    engine.load_url(&url).expect("load_url");
    wait_for_title(engine, "refused");
    assert!(!engine.is_fullscreen());

    click_for_fullscreen(engine);
    wait_for_title(engine, "full");
    engine.exit_fullscreen();
    assert!(!engine.is_fullscreen());
    wait_for_title(engine, "normal");

    // Neither another tab nor another page inherits it.
    click_for_fullscreen(engine);
    let first = engine.active_tab();
    engine.open_tab();
    assert!(!engine.is_fullscreen());
    engine.close_tab(engine.active_tab());
    assert_eq!(engine.active_tab(), first);
    assert!(!engine.is_fullscreen());
    wait_for_title(engine, "normal");
    click_for_fullscreen(engine);
    wait_for_title(engine, "full");
    engine.load_url(root).expect("load_url");
    wait_for_title(engine, TITLE);
    assert!(!engine.is_fullscreen());
}

/// Expects `INPUT_PAGE` in the only tab. Ends with a single blank tab.
fn check_tabs(engine: &mut ServoEngine, root: &str) {
    const RED: [u8; 4] = [255, 0, 0, 255];
    let first = engine.active_tab();
    let title = engine.state().title;

    // Loading right after opening must work, even if the blank page is not ready.
    engine.open_tab();
    engine.load_url(root).expect("load_url");
    let second = engine.active_tab();
    assert_ne!(first, second);
    wait_for_title(engine, TITLE);
    wait_until(engine, "the red tab", |e| center_pixel(e) == Some(RED));

    // Each tab keeps its own page, and only the active one is displayed.
    engine.select_tab(first);
    assert_eq!(engine.state().title, title);
    wait_until(engine, "the first tab", |e| {
        center_pixel(e).is_some_and(|pixel| pixel != RED)
    });
    engine.select_tab(second);
    wait_until(engine, "the red tab again", |e| {
        center_pixel(e) == Some(RED)
    });
    engine.close_tab(second);
    assert_eq!(engine.active_tab(), first);
    assert_eq!(engine.tabs().len(), 1);

    // This link asks for two tabs in a single click: the second one is refused.
    wait_until(engine, "the first tab", |e| center_pixel(e).is_some());
    click(engine, 20.0, 440.0);
    wait_until(engine, "the tab of the link", |e| e.tabs().len() > 1);
    wait_for_title(engine, TITLE);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        engine.poll();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(engine.tabs().len(), 2);
    assert_ne!(engine.active_tab(), first);

    // Closing the last tab leaves a blank one.
    engine.close_tab(first);
    let last = engine.active_tab();
    engine.close_tab(last);
    assert_eq!(engine.tabs().len(), 1);
    assert_ne!(engine.active_tab(), last);
}

/// Right clicks on a link of `INPUT_PAGE`, then on an empty area.
fn check_context_menu(engine: &mut ServoEngine) {
    let open = |engine: &mut ServoEngine, x, y| {
        click_with(engine, MouseButton::Right, x, y);
        wait_until(engine, "the menu", |e| e.context_menu().is_some());
        engine.context_menu().expect("menu")
    };
    let enabled = |menu: &ContextMenu| -> Vec<ContextAction> {
        let items = menu.groups.iter().flatten();
        items
            .filter(|item| item.enabled)
            .map(|item| item.action)
            .collect()
    };

    let menu = open(engine, 700.0, 500.0);
    let actions = enabled(&menu);
    assert!(actions.contains(&ContextAction::Back), "{menu:?}");
    assert!(actions.contains(&ContextAction::Reload), "{menu:?}");
    assert!(!actions.contains(&ContextAction::Forward), "{menu:?}");
    engine.close_context_menu(None);
    assert!(engine.context_menu().is_none());

    let groups = |menu: &ContextMenu| -> Vec<Vec<ContextAction>> {
        let actions = |group: &Vec<ContextMenuItem>| group.iter().map(|item| item.action).collect();
        menu.groups.iter().map(actions).collect()
    };
    let field = open(engine, 100.0, 40.0);
    assert_eq!(
        groups(&field),
        [
            vec![
                ContextAction::Cut,
                ContextAction::Copy,
                ContextAction::Paste
            ],
            vec![ContextAction::SelectAll]
        ]
    );
    assert!(enabled(&field).contains(&ContextAction::Paste));
    engine.close_context_menu(None);

    let image = open(engine, 540.0, 40.0);
    // Its address holds the image itself: there is nothing to download.
    let expected = [ContextAction::OpenImage, ContextAction::CopyImageLink];
    assert_eq!(enabled(&image), expected);
    engine.close_context_menu(None);

    let menu = open(engine, 20.0, 220.0);
    let expected = [
        ContextAction::OpenLink,
        ContextAction::OpenLinkInWindow,
        ContextAction::OpenLinkInPrivateWindow,
        ContextAction::SaveLink,
        ContextAction::CopyLink,
    ];
    assert_eq!(enabled(&menu), expected);
    let first = engine.active_tab();
    engine.close_context_menu(Some(ContextAction::OpenLink));
    wait_until(engine, "the tab of the menu", |e| e.tabs().len() > 1);
    let opened = engine.active_tab();
    assert_ne!(opened, first);
    wait_for_title(engine, TITLE);
    engine.close_tab(opened);
    assert_eq!(engine.active_tab(), first);
}

/// Opens the list of `INPUT_PAGE`, dismisses it, then opens it again to choose an option.
fn check_select(engine: &mut ServoEngine) {
    let open = |engine: &mut ServoEngine| {
        click(engine, 100.0, 340.0);
        // A single click must be enough, and the list must stay open.
        let mut open_since = None;
        wait_until(engine, "a list that stays open", |e| {
            if e.select_menu().is_none() {
                open_since = None;
                return false;
            }
            open_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(300)
        });
        engine.select_menu().expect("list")
    };

    let menu = open(engine);
    assert_eq!((menu.x, menu.y), (0, 300));
    assert_eq!((menu.width, menu.height), (400, 80));
    assert!(!menu.multiple);
    let [
        SelectItem::Option(first),
        SelectItem::Group { label, options },
    ] = &menu.items[..]
    else {
        panic!("unexpected items: {:?}", menu.items);
    };
    assert_eq!(first.label, "first");
    assert_eq!(menu.selected, [first.id]);
    assert_eq!(label, "group");
    assert!(options[0].disabled && !options[1].disabled);
    engine.close_select_menu(None);
    assert!(engine.select_menu().is_none());

    open(engine);
    engine.close_select_menu(Some(vec![options[1].id]));
    wait_for_title(engine, "chose third");
}

/// Exercises `INPUT_PAGE` with a scale factor of 2: CSS positions are doubled.
fn check_input(engine: &mut ServoEngine, root: &str) {
    engine.set_scale_factor(2.0);
    engine.resize(800, 600);
    engine.set_focused(true);
    engine.load_url(&format!("{root}input")).expect("load_url");
    wait_for_title(engine, "input");

    check_cursor(engine, 100.0, 40.0, Cursor::Text);
    check_cursor(engine, 20.0, 120.0, Cursor::Pointer);
    check_cursor(engine, 700.0, 500.0, Cursor::Default);

    click(engine, 100.0, 40.0);
    wait_for_title(engine, "focused");
    press(engine, Key::Character("é".into()));
    wait_for_title(engine, "typed é");
    press(engine, Key::Character("a".into()));
    wait_for_title(engine, "typed éa");
    press(engine, Key::Backspace);
    wait_for_title(engine, "typed é");

    let command = Modifiers {
        ctrl: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        ..Modifiers::default()
    };
    for (key, action) in [("c", "copy"), ("x", "cut"), ("v", "paste")] {
        press_with(engine, Key::Character(key.into()), command);
        wait_for_title(engine, action);
    }
    // Servo tracks the modifiers from key events: release it, or the clicks below would open
    // links in a new tab.
    let command_key = if command.meta {
        Key::Meta
    } else {
        Key::Control
    };
    engine.send_input(InputEvent::Key {
        key: command_key,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::default(),
    });

    check_select(engine);

    // The click reaches the page but the navigation is refused.
    click(engine, 20.0, 120.0);
    wait_for_title(engine, "file clicked");
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        engine.poll();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(engine.state().url, Some(format!("{root}input")));

    engine.send_input(InputEvent::Wheel {
        delta_x: 0.0,
        delta_y: -40.0,
        position: Point { x: 400.0, y: 300.0 },
        modifiers: Modifiers::default(),
    });
    wait_for_title(engine, "scrolled true");

    // The page moved up by 40 physical pixels, and so did the link.
    click(engine, 20.0, 180.0);
    wait_for_title(engine, TITLE);
    let state = engine.state();
    assert_eq!(state.url.as_deref(), Some(root));
    assert!(state.can_go_back);
}

fn main() {
    run_content_process_if_asked();

    let url = serve_page();
    let mut engine = ServoEngine::with_options(&ServoOptions {
        isolated: true,
        ..ServoOptions::default()
    })
    .expect("engine should start");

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

    // The page background is pure red. The first frames may still show the blank page that
    // precedes it, so keep asking until the center pixel has the right color.
    wait_until(&mut engine, "a red frame", |e| {
        e.request_frame();
        let Some(Frame {
            width,
            height,
            rgba,
        }) = e.take_frame()
        else {
            return false;
        };
        assert!(width > 0 && height > 0);
        assert_eq!(rgba.len(), width as usize * height as usize * 4);
        let center = ((height / 2 * width + width / 2) * 4) as usize;
        rgba[center..center + 4] == [255, 0, 0, 255]
    });

    check_drawing(&mut engine, &url);
    engine.load_url(&url).expect("load_url");
    wait_for_title(&mut engine, TITLE);
    check_input(&mut engine, &url);

    engine.load_url(&format!("{url}input")).expect("load_url");
    wait_for_title(&mut engine, "input");
    check_context_menu(&mut engine);
    check_tabs(&mut engine, &url);
    check_dialogs(&mut engine, &url);
    check_preferences(&mut engine, &url);
    check_fullscreen(&mut engine, &url);
    check_changing_address(&mut engine, &url);

    engine.load_url(&format!("{url}fonts")).expect("load_url");
    wait_for_title(&mut engine, "fonts ready");

    // Used to overflow a stack, which kills the whole process.
    engine.load_url(&format!("{url}deep")).expect("load_url");
    wait_until(&mut engine, "the deep page", |e| {
        e.state().title.as_deref() == Some("deep")
    });
    println!("loads_and_renders_a_local_page: ok");
}
