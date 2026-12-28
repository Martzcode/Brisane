// Windows would otherwise open a console next to the window. Kept in debug builds, for the logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use brisane::address;
use brisane::engine::{ServoEngine, ServoOptions, WebEngine};
use brisane::launch::Options;
use brisane::library::Library;
use brisane::settings::SettingsStore;
use brisane::ui::{BrowserUi, EguiUi};

fn main() {
    brisane::engine::run_content_process_if_asked();
    if let Err(error) = run() {
        eprintln!("brisane: {error}");
        show_error(&error.to_string());
        std::process::exit(1);
    }
}

/// Without a console, the message above would be lost and nothing would seem to happen.
fn show_error(message: &str) {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        use std::ptr::null_mut;
        const MB_ICONERROR: u32 = 0x10;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(
                owner: *mut std::ffi::c_void,
                text: *const u16,
                title: *const u16,
                kind: u32,
            ) -> i32;
        }
        let encode = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
        let (text, title) = (encode(message), encode("Brisane"));
        // SAFETY: both texts end with a zero and outlive the call, and no owner is required.
        unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
    }
    #[cfg(not(all(windows, not(debug_assertions))))]
    let _ = message;
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse(std::env::args().skip(1))
        .map_err(|error| format!("{error}\nusage: brisane [--private] [--single-process] [URL]"))?;
    // Adding a favorite is a choice of the user: private windows can do it too.
    let library = brisane::storage::data_dir()
        .map(|directory| Library::open(&directory, !options.private))
        .unwrap_or_default();
    let cache = brisane::storage::cache_dir().filter(|_| !options.private);
    let data = brisane::storage::data_dir().filter(|_| !options.private);
    let mut engine = ServoEngine::with_options(&ServoOptions {
        cache,
        cookies: data,
        isolated: !options.single_process,
    })?;
    let store = SettingsStore {
        directory: brisane::storage::config_dir(),
    };
    let settings = store.load();
    if let Some(url) = &options.url {
        engine.load_url(&address::resolve(url, settings.search_engine))?;
    } else if let Some(url) = address::parse(&settings.start_page) {
        // A mistake in the settings must not prevent from fixing them.
        if let Err(error) = engine.load_url(&url) {
            eprintln!("brisane: cannot open the start page: {error}");
        }
    }
    let ui = EguiUi {
        private: options.private,
        single_process: options.single_process,
        settings: store,
        library,
    };
    Box::new(ui).run(Box::new(engine))?;
    Ok(())
}
