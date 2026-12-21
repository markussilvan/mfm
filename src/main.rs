mod app;
mod cmdline;
mod copy;
mod dialog;
mod entry;
mod help;
mod job;
mod ops;
mod panel;
mod rename;
mod ui;

use std::path::PathBuf;

use color_eyre::Result;
use color_eyre::eyre::bail;

use crate::app::App;

fn main() -> Result<()> {
    color_eyre::install()?;

    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() > 2 {
        bail!("usage: mfm [LEFT_DIR] [RIGHT_DIR]");
    }
    let cwd = std::env::current_dir()?;
    let left = args.first().cloned().unwrap_or_else(|| cwd.clone());
    let right = args.get(1).cloned().unwrap_or_else(|| left.clone());

    // Load directories before touching the terminal so errors print normally.
    let app = App::new(&left, &right)?;

    let mut terminal = ratatui::init();
    let result = app.run(&mut terminal);
    ratatui::restore();
    result
}
