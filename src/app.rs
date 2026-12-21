use std::path::{Path, PathBuf};

use color_eyre::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::cmdline::CmdLine;
use crate::ops::{self, DeleteKind, DeleteTarget};
use crate::panel::Panel;
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Command,
    /// A yes/no confirmation dialog is shown (see `App::pending_delete`).
    Confirm,
}

/// A one-shot message shown in the status line until the next key press.
#[derive(Debug, Clone)]
pub enum Message {
    Info(String),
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
    pub cmdline: CmdLine,
    /// Deletion waiting for confirmation in `Mode::Confirm`.
    pub pending_delete: Vec<DeleteTarget>,
    quit: bool,
}

impl App {
    pub fn new(left: &Path, right: &Path) -> Result<Self> {
        Ok(Self {
            panels: [Panel::new(left)?, Panel::new(right)?],
            active: 0,
            mode: Mode::Normal,
            message: None,
            cmdline: CmdLine::default(),
            pending_delete: Vec::new(),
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
            Mode::Confirm => self.handle_confirm_key(key),
        }
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                let targets = std::mem::take(&mut self.pending_delete);
                self.mode = Mode::Normal;
                self.delete(&targets);
            }
            KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc => {
                self.pending_delete.clear();
                self.mode = Mode::Normal;
                self.message = Some(Message::Info("Deletion cancelled".into()));
            }
            _ => {}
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
            KeyCode::Delete => self.rm(),
            KeyCode::Char('m') => self.start_rename(),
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
            KeyCode::Char('u') if ctrl => self.cmdline.delete_to_start(),
            KeyCode::Char('w') if ctrl => self.cmdline.delete_word(),
            KeyCode::Char('a') if ctrl => self.cmdline.home(),
            KeyCode::Char('e') if ctrl => self.cmdline.end(),
            KeyCode::Enter => {
                let line = self.cmdline.take();
                self.mode = Mode::Normal;
                self.execute(line.trim());
            }
            KeyCode::Backspace => {
                // Like Vim: backspace on an empty command line leaves command mode.
                if !self.cmdline.backspace() {
                    self.leave_command_mode();
                }
            }
            KeyCode::Delete => self.cmdline.delete(),
            KeyCode::Left => self.cmdline.left(),
            KeyCode::Right => self.cmdline.right(),
            KeyCode::Home => self.cmdline.home(),
            KeyCode::End => self.cmdline.end(),
            KeyCode::Char(c) if !ctrl => self.cmdline.insert(c),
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
            "mkdir" | "md" => self.mkdir(arg),
            "mv" | "rename" => self.mv(arg),
            "rm" | "delete" | "del" => {
                // Refuse arguments so `:rm foo` can't silently delete the
                // selection instead of `foo`.
                if arg.is_empty() {
                    self.rm();
                } else {
                    self.message = Some(Message::Error(
                        "rm takes no arguments: it deletes the marked or selected entries".into(),
                    ));
                }
            }
            _ => self.message = Some(Message::Error(format!("Not a command: {cmd}"))),
        }
    }

    /// `:mkdir <name>` – create a directory in the active panel's directory.
    fn mkdir(&mut self, arg: &str) {
        if arg.is_empty() {
            self.message = Some(Message::Error("Usage: mkdir <name>".into()));
            return;
        }
        let path = self.resolve_path(arg);
        if let Err(e) = ops::mkdir(&path) {
            self.message = Some(Message::Error(format!("mkdir {arg}: {e}")));
            return;
        }
        self.reload_panels();
        // Put the cursor on the new directory when it is in the current listing.
        let panel = self.active_panel_mut();
        if path.parent() == Some(panel.cwd.as_path())
            && let Some(name) = path.file_name()
        {
            panel.select_name(&name.to_string_lossy());
        }
        // Keep a reload error visible rather than the success note.
        self.message
            .get_or_insert_with(|| Message::Info(format!("Created {arg}")));
    }

    /// The single entry `:mv` acts on: the marked one, or the one under the
    /// cursor if nothing is marked.
    fn rename_source(&self) -> Result<(PathBuf, String), String> {
        match self.active_panel().targets().as_slice() {
            [entry] => Ok((entry.path.clone(), entry.name.clone())),
            [] => Err("Nothing to rename".into()),
            many => Err(format!(
                "mv renames a single entry, but {} are marked",
                many.len()
            )),
        }
    }

    /// `m` – open the command line prefilled with `mv `. Reports right away
    /// if there is no single entry to rename.
    fn start_rename(&mut self) {
        match self.rename_source() {
            Ok(_) => {
                self.cmdline.set("mv ");
                self.mode = Mode::Command;
            }
            Err(e) => self.message = Some(Message::Error(e)),
        }
    }

    /// `:mv <new name>` – rename the marked/selected entry. The new name is
    /// relative to the active panel's directory, so `sub/name` moves it there.
    fn mv(&mut self, arg: &str) {
        if arg.is_empty() {
            self.message = Some(Message::Error("Usage: mv <new name>".into()));
            return;
        }
        let (from, name) = match self.rename_source() {
            Ok(source) => source,
            Err(e) => {
                self.message = Some(Message::Error(e));
                return;
            }
        };
        let to = self.resolve_path(arg);
        if to == from {
            return;
        }
        if let Err(e) = ops::rename(&from, &to) {
            self.message = Some(Message::Error(format!("mv {name}: {e}")));
            return;
        }
        self.reload_panels();
        let panel = self.active_panel_mut();
        if to.parent() == Some(panel.cwd.as_path())
            && let Some(new_name) = to.file_name()
        {
            panel.select_name(&new_name.to_string_lossy());
        }
        self.message
            .get_or_insert_with(|| Message::Info(format!("Renamed {name} to {arg}")));
    }

    /// `:rm` – delete the marked entries, or the selected one if none are marked.
    /// Non-empty directories need confirmation first.
    fn rm(&mut self) {
        let mut targets = Vec::new();
        for entry in self.active_panel().targets() {
            match DeleteTarget::new(entry.path.clone(), entry.name.clone()) {
                Ok(t) => targets.push(t),
                Err(e) => {
                    self.message = Some(Message::Error(format!("rm {}: {e}", entry.name)));
                    return;
                }
            }
        }
        if targets.is_empty() {
            self.message = Some(Message::Error("Nothing to delete".into()));
        } else if targets.iter().any(|t| t.kind == DeleteKind::Recursive) {
            self.pending_delete = targets;
            self.mode = Mode::Confirm;
        } else {
            self.delete(&targets);
        }
    }

    fn delete(&mut self, targets: &[DeleteTarget]) {
        let (deleted, errors) = ops::delete_all(targets);
        self.reload_panels();
        let plural = if deleted == 1 { "" } else { "s" };
        if errors.is_empty() {
            self.message
                .get_or_insert_with(|| Message::Info(format!("Deleted {deleted} item{plural}")));
        } else {
            self.message = Some(Message::Error(format!(
                "Deleted {deleted} item{plural}, {} failed: {}",
                errors.len(),
                errors.join("; ")
            )));
        }
    }

    /// Re-read both panels after a file system change (they may show the same
    /// directory, or the inactive one may be inside a deleted directory).
    fn reload_panels(&mut self) {
        for panel in &mut self.panels {
            if let Err(e) = panel.reload() {
                self.message = Some(Message::Error(e.to_string()));
            }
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

    fn app_in(tmp: &tempfile::TempDir) -> App {
        App::new(tmp.path(), tmp.path()).unwrap()
    }

    fn select(app: &mut App, name: &str) {
        app.panels[app.active].select_name(name);
        assert_eq!(app.active_panel().selected().unwrap().name, name);
    }

    #[test]
    fn mkdir_creates_and_selects() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app_in(&tmp);
        type_command(&mut app, "mkdir new dir");
        assert!(tmp.path().join("new dir").is_dir());
        assert_eq!(app.active_panel().selected().unwrap().name, "new dir");
        // The other panel shows the same directory and is refreshed too.
        assert!(app.panels[1].entries.iter().any(|e| e.name == "new dir"));
        assert!(matches!(app.message, Some(Message::Info(_))));

        type_command(&mut app, "mkdir new dir");
        assert!(matches!(app.message, Some(Message::Error(_))));
        type_command(&mut app, "mkdir");
        assert!(matches!(app.message, Some(Message::Error(_))));
    }

    #[test]
    fn rm_file_and_empty_dir_without_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::File::create(tmp.path().join("f")).unwrap();
        std::fs::create_dir(tmp.path().join("d")).unwrap();
        let mut app = app_in(&tmp);
        select(&mut app, "f");
        type_command(&mut app, "rm");
        assert_eq!(app.mode, Mode::Normal);
        assert!(!tmp.path().join("f").exists());
        select(&mut app, "d");
        type_command(&mut app, "rm");
        assert!(!tmp.path().join("d").exists());
        assert_eq!(app.active_panel().entries.len(), 1); // only ".."
    }

    #[test]
    fn delete_key_acts_like_rm() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::File::create(tmp.path().join("f")).unwrap();
        std::fs::create_dir_all(tmp.path().join("full/sub")).unwrap();
        let mut app = app_in(&tmp);
        select(&mut app, "f");
        app.handle_key(key(KeyCode::Delete));
        assert!(!tmp.path().join("f").exists());
        select(&mut app, "full");
        app.handle_key(key(KeyCode::Delete));
        assert_eq!(app.mode, Mode::Confirm);
        app.handle_key(key(KeyCode::Char('y')));
        assert!(!tmp.path().join("full").exists());
    }

    #[test]
    fn rm_on_parent_entry_does_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app_in(&tmp);
        type_command(&mut app, "rm");
        assert!(matches!(app.message, Some(Message::Error(_))));
        assert!(tmp.path().exists());
    }

    #[test]
    fn rm_with_argument_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::File::create(tmp.path().join("f")).unwrap();
        let mut app = app_in(&tmp);
        select(&mut app, "f");
        type_command(&mut app, "rm other");
        assert!(tmp.path().join("f").exists());
        assert!(matches!(app.message, Some(Message::Error(_))));
    }

    #[test]
    fn rm_marked_with_nonempty_dir_asks_first() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::create_dir_all(p.join("full/sub")).unwrap();
        std::fs::File::create(p.join("a")).unwrap();
        std::fs::File::create(p.join("b")).unwrap();
        let mut app = app_in(&tmp);
        for name in ["full", "a"] {
            select(&mut app, name);
            app.handle_key(key(KeyCode::Char(' ')));
        }

        type_command(&mut app, "rm");
        assert_eq!(app.mode, Mode::Confirm);
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(app.mode, Mode::Normal);
        assert!(p.join("full/sub").exists() && p.join("a").exists());
        assert_eq!(app.active_panel().marked_count(), 2);

        type_command(&mut app, "rm");
        app.handle_key(key(KeyCode::Char('x'))); // ignored
        assert_eq!(app.mode, Mode::Confirm);
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(app.mode, Mode::Normal);
        assert!(!p.join("full").exists() && !p.join("a").exists());
        assert!(p.join("b").exists());
        assert_eq!(app.active_panel().marked_count(), 0);
    }

    #[test]
    fn other_panel_inside_deleted_dir_moves_up() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::create_dir_all(p.join("full/deep")).unwrap();
        let mut app = App::new(p, &p.join("full/deep")).unwrap();
        select(&mut app, "full");
        type_command(&mut app, "rm");
        app.handle_key(key(KeyCode::Char('y')));
        assert!(!p.join("full").exists());
        assert_eq!(app.panels[1].cwd, std::fs::canonicalize(p).unwrap());
    }

    #[test]
    fn mv_renames_selected_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::write(p.join("old.txt"), "x").unwrap();
        std::fs::write(p.join("taken"), "keep").unwrap();
        std::fs::create_dir(p.join("dir")).unwrap();
        let mut app = app_in(&tmp);

        select(&mut app, "old.txt");
        type_command(&mut app, "mv new name.txt");
        assert!(!p.join("old.txt").exists() && p.join("new name.txt").exists());
        assert_eq!(app.active_panel().selected().unwrap().name, "new name.txt");

        type_command(&mut app, "mv taken");
        assert!(matches!(app.message, Some(Message::Error(_))));
        assert_eq!(std::fs::read_to_string(p.join("taken")).unwrap(), "keep");

        select(&mut app, "dir");
        type_command(&mut app, "mv renamed");
        assert!(p.join("renamed").is_dir());
    }

    #[test]
    fn mv_needs_exactly_one_target() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::write(p.join("a"), "").unwrap();
        std::fs::write(p.join("b"), "").unwrap();
        let mut app = app_in(&tmp);
        type_command(&mut app, "mv x"); // cursor on ".."
        assert!(matches!(app.message, Some(Message::Error(_))));

        select(&mut app, "a");
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char(' ')));
        type_command(&mut app, "mv x");
        assert!(matches!(app.message, Some(Message::Error(_))));
        assert!(p.join("a").exists() && p.join("b").exists());

        // With exactly one marked, that one is renamed even if the cursor is elsewhere.
        select(&mut app, "a");
        app.handle_key(key(KeyCode::Char(' '))); // unmark a; only b stays marked
        select(&mut app, "a");
        type_command(&mut app, "mv x");
        assert!(p.join("a").exists() && p.join("x").exists() && !p.join("b").exists());
    }

    #[test]
    fn m_key_prefills_rename() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("file.txt"), "").unwrap();
        let mut app = app_in(&tmp);
        app.handle_key(key(KeyCode::Char('m'))); // on ".."
        assert_eq!(app.mode, Mode::Normal);
        assert!(matches!(app.message, Some(Message::Error(_))));

        select(&mut app, "file.txt");
        app.handle_key(key(KeyCode::Char('m')));
        assert_eq!(app.mode, Mode::Command);
        assert_eq!(app.cmdline.text(), "mv ");
        for c in "file2.txt".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert!(tmp.path().join("file2.txt").exists());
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
        assert!(app.cmdline.text().is_empty());
    }
}
