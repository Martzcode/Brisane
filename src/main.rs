use brisane::engine::ServoEngine;
use brisane::ui::{BrowserUi, EguiUi};

fn main() {
    if let Err(error) = run() {
        eprintln!("brisane: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let engine = match brisane::storage::cache_dir() {
        Some(directory) => ServoEngine::with_cache(&directory)?,
        None => ServoEngine::new()?,
    };
    Box::new(EguiUi).run(Box::new(engine))?;
    Ok(())
}
