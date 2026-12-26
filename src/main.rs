use brisane::engine::{ServoEngine, WebEngine};
use brisane::launch::Options;
use brisane::ui::{BrowserUi, EguiUi, normalize_address};

fn main() {
    brisane::engine::run_content_process_if_asked();
    if let Err(error) = run() {
        eprintln!("brisane: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse(std::env::args().skip(1))
        .map_err(|error| format!("{error}\nusage: brisane [--private] [URL]"))?;
    let cache = brisane::storage::cache_dir().filter(|_| !options.private);
    let mut engine = match cache {
        Some(directory) => ServoEngine::with_cache(&directory)?,
        None => ServoEngine::new()?,
    };
    if let Some(url) = &options.url {
        engine.load_url(&normalize_address(url))?;
    }
    let ui = EguiUi {
        private: options.private,
    };
    Box::new(ui).run(Box::new(engine))?;
    Ok(())
}
