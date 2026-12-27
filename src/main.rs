use brisane::address;
use brisane::engine::{ServoEngine, ServoOptions, WebEngine};
use brisane::launch::Options;
use brisane::ui::{BrowserUi, EguiUi};

fn main() {
    brisane::engine::run_content_process_if_asked();
    if let Err(error) = run() {
        eprintln!("brisane: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse(std::env::args().skip(1))
        .map_err(|error| format!("{error}\nusage: brisane [--private] [--single-process] [URL]"))?;
    let cache = brisane::storage::cache_dir().filter(|_| !options.private);
    let mut engine = ServoEngine::with_options(&ServoOptions {
        cache,
        isolated: !options.single_process,
    })?;
    if let Some(url) = &options.url {
        engine.load_url(&address::resolve(url))?;
    }
    let ui = EguiUi {
        private: options.private,
        single_process: options.single_process,
    };
    Box::new(ui).run(Box::new(engine))?;
    Ok(())
}
