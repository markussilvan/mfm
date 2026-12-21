use std::path::{Path, PathBuf};

use color_eyre::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::panel::Panel;
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Command,
}

/// A one-shot message shown in the status line until the next key press.
#[derive(Debug, Clone)]
pub enum Message {
    Error(String),
}

#[derive(Debug)]
pub struct App {
    pub panels: [Panel; 2],
    /// Index of the active panel (the "source" for future file operations).
    pub active: usize,
    pub mode: Mode,
    pub message: Option<Message>,
    /// Text typed in command mode, without the leading `:`.
    pub cmdline: String,
    quit: bool,
}

impl App {
    pub fn new(left: &Path, right: &Path) -> Result<Self> {
        Ok(Self {
            panels: [Panel::new(left)?, Panel::new(right)?],
            active: 0,
            mode: Mode::Normal,
            message: None,
            cmdline: String::new(),
            quit: false,
        })
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.quit {
            terminal.draw(|frame| ui::render(frame, &mut self))?;
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                self.handle_key(key);
            }
        }
        Ok(())
    }

    pub fn active_panel(&self) -> &Panel {
        &self.panels[self.active]
    }

    fn active_panel_mut(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        match self.mode {
            Mode::Normal => {
                self.message = None;
                self.handle_normal_key(key);
            }
            Mode::Command => self.handle_command_key(key),
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('c') {
                self.quit = true;
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char(':') => {
                self.mode = Mode::Command;
                self.cmdline.clear();
            }
            KeyCode::Tab | KeyCode::BackTab => self.active = 1 - self.active,
            _ => self.handle_panel_key(key.code),
        }
    }

    /// Keys that act on the active panel.
    fn handle_panel_key(&mut self, code: KeyCode) {
        let panel = self.active_panel_mut();
        let result = match code {
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => panel.enter(),
            KeyCode::Backspace | KeyCode::Char('h') | KeyCode::Left => panel.go_parent(),
            KeyCode::Char('.') => panel.toggle_hidden(),
            KeyCode::Char('r') => panel.refresh(),
            KeyCode::Char(' ') => {
                panel.toggle_mark();
                Ok(())
            }
            _ => {
                match code {
                    KeyCode::Char('j') | KeyCode::Down => panel.move_by(1),
                    KeyCode::Char('k') | KeyCode::Up => panel.move_by(-1),
                    KeyCode::PageDown => panel.page_down(),
                    KeyCode::PageUp => panel.page_up(),
                    KeyCode::Char('g') | KeyCode::Home => panel.home(),
                    KeyCode::Char('G') | KeyCode::End => panel.end(),
                    _ => {}
                }
                Ok(())
            }
        };
        if let Err(e) = result {
            self.message = Some(Message::Error(e.to_string()));
        }
    }

    fn handle_command_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.leave_command_mode(),
            KeyCode::Char('c') if ctrl => self.leave_command_mode(),
            KeyCode::Char('u') if ctrl => self.cmdline.clear(),
            KeyCode::Enter => {
                let line = std::mem::take(&mut self.cmdline);
                self.mode = Mode::Normal;
                self.execute(line.trim());
            }
            KeyCode::Backspace => {
                // Like Vim: backspace on an empty command line leaves command mode.
                if self.cmdline.pop().is_none() {
                    self.leave_command_mode();
                }
            }
            KeyCode::Char(c) if !ctrl => self.cmdline.push(c),
            _ => {}
        }
    }

    fn leave_command_mode(&mut self) {
        self.cmdline.clear();
        self.mode = Mode::Normal;
    }

    /// Execute an ex-style command (without the leading `:`).
    fn execute(&mut self, line: &str) {
        let (cmd, arg) = match line.split_once(char::is_whitespace) {
            Some((cmd, arg)) => (cmd, arg.trim()),
            None => (line, ""),
        };
        match cmd {
            "" => {}
            "q" | "q!" | "qa" | "qa!" | "quit" => self.quit = true,
            "cd" => {
                let target = self.resolve_path(arg);
                if let Err(e) = self.active_panel_mut().change_dir(&target, None) {
                    self.message = Some(Message::Error(format!("cd {}: {e}", target.display())));
                }
            }
            _ => self.message = Some(Message::Error(format!("Not a command: {cmd}"))),
        }
    }

    /// Resolve a user-typed path: `~` expands to home, relative paths are
    /// relative to the active panel, empty means home.
    fn resolve_path(&self, arg: &str) -> PathBuf {
        let home = home_dir();
        if arg.is_empty() || arg == "~" {
            return home.unwrap_or_else(|| self.active_panel().cwd.clone());
        }
        if let (Some(rest), Some(home)) = (arg.strip_prefix("~/"), home) {
            return home.join(rest);
        }
        self.active_panel().cwd.join(arg)
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_command(app: &mut App, text: &str) {
        app.handle_key(key(KeyCode::Char(':')));
        for c in text.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));
    }

    #[test]
    fn tab_switches_and_cd_affects_active_panel_only() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        let mut app = App::new(tmp.path(), tmp.path()).unwrap();

        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.active, 1);
        type_command(&mut app, "cd sub");
        assert_eq!(app.mode, Mode::Normal);
        assert!(app.panels[1].cwd.ends_with("sub"));
        assert!(!app.panels[0].cwd.ends_with("sub"));
        assert!(app.message.is_none());
    }

    #[test]
    fn bad_commands_report_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::new(tmp.path(), tmp.path()).unwrap();
        type_command(&mut app, "bogus");
        assert!(matches!(app.message, Some(Message::Error(_))));
        type_command(&mut app, "cd does-not-exist");
        assert!(matches!(app.message, Some(Message::Error(_))));
        type_command(&mut app, "q");
        assert!(app.quit);
    }

    #[test]
    fn escape_cancels_command() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::new(tmp.path(), tmp.path()).unwrap();
        app.handle_key(key(KeyCode::Char(':')));
        app.handle_key(key(KeyCode::Char('q')));
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.mode, Mode::Normal);
        assert!(!app.quit);
        assert!(app.cmdline.is_empty());
    }
}
