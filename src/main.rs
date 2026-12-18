use brisane::engine::ServoEngine;
use brisane::ui::{BrowserUi, EguiUi};

fn main() {
    if let Err(error) = run() {
        eprintln!("brisane: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let engine = ServoEngine::new()?;
    Box::new(EguiUi).run(Box::new(engine))?;
    Ok(())
}
