mod app;
mod cmdline;
mod commands;
mod config;
mod copy;
mod details;
mod dialog;
mod entry;
mod help;
mod job;
mod keys;
mod ops;
mod panel;
mod rename;
mod shell;
mod ui;

use std::path::PathBuf;

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};

use crate::app::{App, Message, home_dir};

fn main() -> Result<()> {
    color_eyre::install()?;

    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.iter().any(|a| a == "--default-config") {
        println!("{}", config::default_config_json());
        return Ok(());
    }
    if args.len() > 2 {
        bail!("usage: mfm [LEFT_DIR] [RIGHT_DIR]\n       mfm --default-config");
    }
    let cwd = std::env::current_dir()?;
    let home = home_dir();
    let (config, config_path) = config::load(home.as_deref(), config::xdg_config_home().as_deref())
        .map_err(|e| eyre!("config {e}"))?;

    // Command-line arguments win over the config file. A configured directory
    // that doesn't exist is reported in the status line instead of stopping
    // startup.
    let mut problems = Vec::new();
    let mut configured = |dir: &Option<String>, name: &str| {
        let path = config::expand(dir.as_deref()?, home.as_deref(), &cwd);
        if path.is_dir() {
            Some(path)
        } else {
            let file = config_path
                .as_deref()
                .map(ui::display_path)
                .unwrap_or_default();
            problems.push(format!(
                "{file}: {name} {} is not a directory",
                path.display()
            ));
            None
        }
    };
    let left_conf = configured(&config.left_dir, "left_dir");
    let right_conf = configured(&config.right_dir, "right_dir");
    let left = args
        .first()
        .cloned()
        .or(left_conf)
        .unwrap_or_else(|| cwd.clone());
    let right = args
        .get(1)
        .cloned()
        .or(right_conf)
        .unwrap_or_else(|| left.clone());

    // Load directories before touching the terminal so errors print normally.
    let mut app = App::new(&left, &right)?;
    app.confirm_commands = config.confirm_commands.unwrap_or(true);
    app.confirm_shortcuts = config.confirm_shortcuts.unwrap_or(true);
    let config_error = |e: String| {
        let file = config_path
            .as_deref()
            .map(ui::display_path)
            .unwrap_or_default();
        eyre!("config {file}: {e}")
    };
    app.commands = config::custom_commands(&config).map_err(config_error)?;
    app.key_bindings = config::key_bindings(&config).map_err(config_error)?;
    config::validate(&app.commands, &app.key_bindings).map_err(config_error)?;
    if !problems.is_empty() {
        app.message = Some(Message::Error(problems.join("; ")));
    }

    let mut terminal = ratatui::init();
    let result = app.run(&mut terminal);
    ratatui::restore();
    result
}
