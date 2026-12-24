use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use color_eyre::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::cmdline::{CmdLine, split_args};
use crate::commands::{self, BUILTIN_PREFIX, Cmd};
use crate::config;
use crate::copy::{self, Report};
use crate::dialog::{Confirm, DetailsView, Dialog, HelpView, Outcome, Pending, RenameDialog};
use crate::entry::{Entry, EntryKind, format_size};
use crate::job::{CopyJob, Decision, JobEvent, JobKind};
use crate::keys::Key;
use crate::ops::{self, DeleteTarget};
use crate::panel::Panel;
use crate::rename::{self, Glob};
use crate::shell;
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Command,
    /// A modal dialog is shown (see `App::dialog`).
    Dialog,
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
    /// The open dialog in `Mode::Dialog`.
    pub dialog: Option<Dialog>,
    /// The running copy, if any.
    pub job: Option<CopyJob>,
    /// Conflict list waiting to be shown once the user is back in normal mode.
    pending_conflicts: Option<Vec<String>>,
    /// Ask OK/Cancel before `:cp`, `:mv` and `:rm` typed on the command line.
    pub confirm_commands: bool,
    /// Ask OK/Cancel before the `c`, `m`, `d` and Delete shortcuts.
    pub confirm_shortcuts: bool,
    /// Whether the command being executed came from a shortcut key.
    via_shortcut: bool,
    /// Custom commands from the config file: name → command line.
    pub commands: BTreeMap<String, String>,
    /// Keys bound to command lines in the config file.
    pub key_bindings: BTreeMap<Key, String>,
    /// An expanded `:!` command for the event loop to run, with the active
    /// and other panel's directories.
    shell_request: Option<ShellRequest>,
    /// The last `:!` command as typed, for `:!!`.
    last_shell: Option<String>,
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
            dialog: None,
            job: None,
            pending_conflicts: None,
            confirm_commands: true,
            confirm_shortcuts: true,
            via_shortcut: false,
            commands: BTreeMap::new(),
            key_bindings: config::key_bindings(&config::Config::default())
                .expect("the default keymap is valid"),
            shell_request: None,
            last_shell: None,
            quit: false,
        })
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.quit {
            terminal.draw(|frame| ui::render(frame, &mut self))?;
            // While a copy runs, wake up regularly to show its progress.
            if (self.job.is_none() || event::poll(Duration::from_millis(100))?)
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                self.handle_key(key);
            }
            if let Some(request) = self.shell_request.take() {
                self.run_shell(terminal, &request)?;
            }
            self.tick();
        }
        self.cancel_job_and_wait();
        Ok(())
    }

    /// Process events from the running copy job.
    pub fn tick(&mut self) {
        if let Some(job) = &mut self.job {
            for event in job.poll() {
                match event {
                    JobEvent::Scanned { conflicts } if !conflicts.is_empty() => {
                        let names = conflicts
                            .iter()
                            .map(|p| {
                                p.strip_prefix(&job.target)
                                    .unwrap_or(p)
                                    .display()
                                    .to_string()
                            })
                            .collect();
                        self.pending_conflicts = Some(names);
                    }
                    JobEvent::Scanned { .. } | JobEvent::Progress(_) => {}
                    JobEvent::Done(report) => {
                        let job = self.job.take().expect("job is running");
                        self.pending_conflicts = None;
                        self.finish_copy(&job, &report);
                        break;
                    }
                }
            }
        }
        if self.mode == Mode::Normal
            && let Some(conflicts) = self.pending_conflicts.take()
            && let Some(job) = &self.job
        {
            let target = ui::display_path(&job.target);
            self.open_dialog(Dialog::CopyConflicts { conflicts, target });
        }
    }

    /// On exit: stop a running copy and let it remove its temporary file.
    fn cancel_job_and_wait(&mut self) {
        let Some(job) = &mut self.job else { return };
        job.cancel();
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.job.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            self.tick();
        }
    }

    /// Refuse file operations while a copy runs. Returns true if busy.
    fn busy(&mut self) -> bool {
        if self.job.is_some() {
            self.message = Some(Message::Error(
                "A copy is in progress (Esc cancels it)".into(),
            ));
        }
        self.job.is_some()
    }

    fn request_quit(&mut self) {
        if self.job.is_some() {
            self.message = Some(Message::Error(
                "A copy is in progress: Esc cancels it, Ctrl-C cancels and quits".into(),
            ));
        } else {
            self.quit = true;
        }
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
            Mode::Dialog => self.handle_dialog_key(key),
        }
    }

    fn open_dialog(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.mode = Mode::Dialog;
    }

    /// Keys go to the open dialog; it is put back unless it was closed.
    fn handle_dialog_key(&mut self, key: KeyEvent) {
        let Some(dialog) = self.dialog.take() else {
            self.mode = Mode::Normal;
            return;
        };
        self.mode = Mode::Normal;
        match dialog {
            Dialog::Confirm(mut c) => match c.handle_key(key) {
                Outcome::Continue => self.open_dialog(Dialog::Confirm(c)),
                Outcome::Cancel => {
                    self.message = Some(Message::Info(format!("{} cancelled", c.title())));
                }
                Outcome::Apply => self.run_pending(c.pending),
            },
            Dialog::RenameMany(mut d) => match d.handle_key(key) {
                Outcome::Continue => self.open_dialog(Dialog::RenameMany(d)),
                Outcome::Cancel => self.message = Some(Message::Info("Rename cancelled".into())),
                Outcome::Apply => self.apply_rename_many(&d),
            },
            Dialog::Help(mut h) => {
                if h.handle_key(key) == Outcome::Continue {
                    self.open_dialog(Dialog::Help(h));
                }
            }
            Dialog::Details(mut d) => {
                if d.handle_key(key) == Outcome::Continue {
                    self.open_dialog(Dialog::Details(d));
                }
            }
            Dialog::CopyConflicts { conflicts, target } => {
                let decision = match key.code {
                    KeyCode::Char('o' | 'O') => Decision::Overwrite,
                    KeyCode::Char('s' | 'S') => Decision::Skip,
                    KeyCode::Char('c' | 'C' | 'n' | 'N' | 'q') | KeyCode::Esc => Decision::Cancel,
                    _ => return self.open_dialog(Dialog::CopyConflicts { conflicts, target }),
                };
                if let Some(job) = &mut self.job {
                    job.decide(decision);
                }
            }
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        // Ctrl-C always force-quits, whatever the keymap says, so a broken
        // configuration can't lock you in. A running copy is cancelled.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        // Everything else comes from the keymap; bound keys run as shortcuts.
        if let Some(line) = Key::from_event(&key).and_then(|k| self.key_bindings.get(&k)) {
            let line = line.clone();
            self.shortcut(&line);
        }
    }

    /// The actions that move around in or change the active panel.
    fn panel_action(&mut self, cmd: Cmd) {
        let panel = self.active_panel_mut();
        let result = match cmd {
            Cmd::Enter => panel.enter(),
            Cmd::Parent => panel.go_parent(),
            Cmd::ToggleHidden => panel.toggle_hidden(),
            Cmd::Refresh => panel.refresh(),
            _ => {
                match cmd {
                    Cmd::ToggleMark => panel.toggle_mark(),
                    Cmd::CursorDown => panel.move_by(1),
                    Cmd::CursorUp => panel.move_by(-1),
                    Cmd::PageDown => panel.page_down(),
                    Cmd::PageUp => panel.page_up(),
                    Cmd::First => panel.home(),
                    Cmd::Last => panel.end(),
                    _ => unreachable!("{cmd:?} is not a panel action"),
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
            KeyCode::Enter => {
                let line = self.cmdline.take();
                self.mode = Mode::Normal;
                self.execute(line.trim());
            }
            // Like Vim: backspace on an empty command line leaves command mode.
            KeyCode::Backspace if self.cmdline.text().is_empty() => self.leave_command_mode(),
            _ => {
                self.cmdline.edit(&key);
            }
        }
    }

    fn leave_command_mode(&mut self) {
        self.cmdline.clear();
        self.mode = Mode::Normal;
    }

    /// `:!cmd` – expand `%` and queue the command for the event loop, which
    /// owns the terminal. `:!!` repeats the last command.
    fn shell(&mut self, cmd: &str) {
        let raw = if cmd == "!" {
            match &self.last_shell {
                Some(last) => last.clone(),
                None => {
                    self.message = Some(Message::Error("No previous shell command".into()));
                    return;
                }
            }
        } else {
            cmd.to_string()
        };
        if raw.is_empty() {
            self.message = Some(Message::Error("No shell command".into()));
            return;
        }
        let names: Vec<String> = self
            .active_panel()
            .targets()
            .iter()
            .map(|e| e.name.clone())
            .collect();
        match shell::expand(&raw, &names) {
            Ok(command) => {
                self.shell_request = Some(ShellRequest {
                    command,
                    dir: self.active_panel().cwd.clone(),
                    other_dir: self.panels[1 - self.active].cwd.clone(),
                });
                self.last_shell = Some(raw);
            }
            Err(e) => self.message = Some(Message::Error(format!("!: {e}"))),
        }
    }

    /// Leave the TUI, run a shell command on the terminal, wait for Enter and
    /// come back, like Vim's `:!`.
    fn run_shell(&mut self, terminal: &mut DefaultTerminal, req: &ShellRequest) -> Result<()> {
        use ratatui::crossterm::{cursor, execute, terminal as term};
        use std::io::Write;

        let mut stdout = std::io::stdout();
        term::disable_raw_mode()?;
        execute!(stdout, term::LeaveAlternateScreen, cursor::Show)?;
        println!(":!{}", req.command);
        let failure = match shell::run_interactive(&req.command, &req.dir, &req.other_dir) {
            Ok(status) => shell::describe_failure(status),
            Err(e) => Some(format!("cannot run shell: {e}")),
        };
        if let Some(f) = &failure {
            println!("\n{f}");
        }
        print!("\nPress ENTER to continue");
        stdout.flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        execute!(stdout, term::EnterAlternateScreen)?;
        term::enable_raw_mode()?;
        terminal.clear()?;

        self.reload_panels();
        if let Some(f) = failure {
            self.message = Some(Message::Error(format!("!{}: {f}", req.command)));
        }
        Ok(())
    }

    /// Run a command for a shortcut key, which may be confirmed differently.
    fn shortcut(&mut self, line: &str) {
        self.via_shortcut = true;
        self.execute(line);
        self.via_shortcut = false;
    }

    /// Ask OK/Cancel before running `pending`, unless confirmations are turned
    /// off for where the command came from (shortcut or command line).
    fn confirm(&mut self, pending: Pending, names: Vec<String>) {
        let ask = if self.via_shortcut {
            self.confirm_shortcuts
        } else {
            self.confirm_commands
        };
        if ask {
            self.open_dialog(Dialog::Confirm(Confirm::new(pending, names)));
        } else {
            self.run_pending(pending);
        }
    }

    fn open_help(&mut self) {
        let len = crate::help::lines(&self.commands, &self.key_bindings).len();
        self.open_dialog(Dialog::Help(HelpView::new(len)));
    }

    /// Show the details of the marked/selected entries; with only `..`
    /// selected, of the parent directory.
    fn open_details(&mut self) {
        let panel = self.active_panel();
        let mut paths: Vec<PathBuf> = panel.targets().iter().map(|e| e.path.clone()).collect();
        if paths.is_empty() {
            match panel.selected() {
                Some(e) => paths.push(e.path.clone()),
                None => {
                    self.message = Some(Message::Info("Nothing to show".into()));
                    return;
                }
            }
        }
        let details = crate::details::of_paths(&panel.cwd, &paths);
        self.open_dialog(Dialog::Details(DetailsView::new(details)));
    }

    /// Execute an ex-style command (without the leading `:`).
    /// Custom commands from the config file are expanded here: `:name args`
    /// runs the definition with ` args` appended. `:builtin name args` skips
    /// custom commands, reaching a built-in one even if it's overridden.
    fn execute(&mut self, line: &str) {
        let (cmd, arg) = match line.split_once(char::is_whitespace) {
            Some((cmd, arg)) => (cmd, arg.trim()),
            None => (line, ""),
        };
        if cmd == BUILTIN_PREFIX {
            return self.execute_builtin(line[BUILTIN_PREFIX.len()..].trim_start());
        }
        match self.commands.get(cmd) {
            Some(definition) => {
                let mut expanded = definition.clone();
                if !arg.is_empty() {
                    expanded.push(' ');
                    expanded.push_str(arg);
                }
                // Definitions run built-ins only; `builtin` is allowed there too.
                let expanded = expanded.trim_start();
                let expanded = expanded
                    .strip_prefix(BUILTIN_PREFIX)
                    .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
                    .map_or(expanded, str::trim_start);
                self.execute_builtin(expanded);
            }
            None => self.execute_builtin(line),
        }
    }

    /// Execute a built-in command; custom commands are not looked up again,
    /// so they can't loop.
    fn execute_builtin(&mut self, line: &str) {
        if let Some(cmd) = line.trim_start().strip_prefix('!') {
            return self.shell(cmd.trim());
        }
        let (name, raw_arg) = match line.split_once(char::is_whitespace) {
            Some((name, arg)) => (name, arg),
            None => (line, ""),
        };
        let arg = raw_arg.trim();
        if name.is_empty() {
            return;
        }
        let Some(builtin) = commands::lookup(name) else {
            self.message = Some(Message::Error(format!("Not a command: {name}")));
            return;
        };
        match builtin.cmd {
            Cmd::Quit => self.request_quit(),
            Cmd::ForceQuit => self.quit = true,
            Cmd::Cd => {
                let target = self.resolve_path(arg);
                if let Err(e) = self.active_panel_mut().change_dir(&target, None) {
                    self.message = Some(Message::Error(format!("cd {}: {e}", target.display())));
                }
            }
            Cmd::Mkdir => self.mkdir(arg),
            Cmd::Cp => {
                if !self.busy()
                    && let Err(e) = self.start_copy(arg)
                {
                    self.message = Some(Message::Error(format!("cp: {e}")));
                }
            }
            Cmd::Mv => self.mv(arg),
            Cmd::Help => self.open_help(),
            Cmd::Details => self.open_details(),
            Cmd::RenameMany => {
                // `:mmv [MATCH [TEMPLATE]]` – the template may contain spaces.
                let (pattern, template) = arg.split_once(' ').unwrap_or((arg, ""));
                let pattern = if pattern.is_empty() { "*" } else { pattern };
                self.open_rename_many(pattern, template.trim_start());
            }
            Cmd::Rm => {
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
            Cmd::SwitchPanel => self.active = 1 - self.active,
            Cmd::Cancel => {
                if let Some(job) = &mut self.job {
                    job.cancel();
                    self.message = Some(Message::Info("Cancelling copy…".into()));
                }
            }
            Cmd::CommandMode => {
                // The text is used as is, so `command-mode cp ` keeps its space.
                self.cmdline.set(raw_arg);
                self.mode = Mode::Command;
            }
            Cmd::CursorDown
            | Cmd::CursorUp
            | Cmd::PageDown
            | Cmd::PageUp
            | Cmd::First
            | Cmd::Last
            | Cmd::Enter
            | Cmd::Parent
            | Cmd::ToggleMark
            | Cmd::ToggleHidden
            | Cmd::Refresh => self.panel_action(builtin.cmd),
        }
    }

    /// `:cp [PATTERN…] [TARGET]` or `:cp [PATTERN…] -t DIR` – copy in the
    /// background. Sources are the marked entries (filtered by the patterns,
    /// if any), otherwise the entries matching the patterns, otherwise the
    /// entry under the cursor. Like the shell's `cp`, the last argument is the
    /// target: an existing directory to copy into, or a new name for a single
    /// entry. Without one, the entries go to the other panel's directory.
    fn start_copy(&mut self, arg: &str) -> std::result::Result<(), String> {
        let mut patterns = Vec::new();
        let mut target_dir = None;
        let mut options = true;
        let mut args = split_args(arg)?.into_iter();
        while let Some(a) = args.next() {
            match a.as_str() {
                "-t" if options => {
                    if target_dir.is_some() {
                        return Err("-t given twice".into());
                    }
                    let t = args.next().filter(|t| !t.is_empty());
                    target_dir = Some(t.ok_or("-t needs a target directory")?);
                }
                "--" if options => options = false,
                s if options && s.starts_with('-') && s.len() > 1 => {
                    return Err(format!(
                        "unknown option {s} (put -- before patterns that start with -)"
                    ));
                }
                _ => patterns.push(a),
            }
        }
        // Without -t, the last argument is the target.
        let target_arg = match target_dir {
            Some(dir) => Some((dir, true)),
            None => patterns.pop().map(|t| (t, false)),
        };
        let globs = patterns
            .iter()
            .map(|p| Glob::new(p))
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let panel = self.active_panel();
        let candidates: Vec<&Entry> = if panel.marked_count() > 0 {
            panel.marked_entries().collect()
        } else if !globs.is_empty() {
            panel
                .entries
                .iter()
                .filter(|e| e.kind != EntryKind::Parent)
                .collect()
        } else {
            panel.targets()
        };
        let sources: Vec<PathBuf> = candidates
            .into_iter()
            .filter(|e| globs.is_empty() || globs.iter().any(|g| g.is_match(&e.name)))
            .map(|e| e.path.clone())
            .collect();
        if sources.is_empty() {
            return Err(if globs.is_empty() {
                "nothing to copy".into()
            } else {
                format!("no entries match {}", patterns.join(" "))
            });
        }

        let (target, new_name) = match target_arg {
            None => (self.panels[1 - self.active].cwd.clone(), None),
            Some((t, dir_only)) => {
                let path = self.resolve_path(&t);
                if path.is_dir() || dir_only {
                    (path, None)
                } else if t.ends_with('/') {
                    return Err(format!("{t}: no such directory"));
                } else if t.contains(['*', '?', '[']) {
                    // A lone pattern (`:cp *.txt`) is not a new name.
                    return Err(format!(
                        "{t}: no such directory (the last argument is the target: :cp PATTERN… DIR)"
                    ));
                } else if let [src] = sources.as_slice() {
                    copy::check_copy_to(src, &path)?;
                    let name = path.file_name().map(|n| n.to_os_string());
                    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
                    let parent = std::fs::canonicalize(&parent).map_err(|e| e.to_string())?;
                    self.confirm_job(JobKind::Copy, sources, parent, name);
                    return Ok(());
                } else {
                    return Err(format!(
                        "{t} is not a directory (needed to copy {} entries)",
                        sources.len()
                    ));
                }
            }
        };
        copy::check_sources(&sources, &target)?;
        let target = std::fs::canonicalize(&target).map_err(|e| e.to_string())?;
        self.confirm_job(JobKind::Copy, sources, target, new_name);
        Ok(())
    }

    fn finish_copy(&mut self, job: &CopyJob, report: &Report) {
        self.reload_panels();
        let files = plural(report.files, "file");
        let (verb, done) = match job.kind {
            JobKind::Copy => ("Copy", "Copied"),
            JobKind::Move => ("Move", "Moved"),
        };
        self.message = Some(if report.cancelled {
            Message::Info(format!("{verb} cancelled after {files}"))
        } else if report.errors.is_empty() {
            for panel in &mut self.panels {
                if panel.cwd == job.source_dir {
                    panel.clear_marks();
                }
            }
            let skipped = if report.skipped > 0 {
                format!(", {} skipped", report.skipped)
            } else {
                String::new()
            };
            Message::Info(format!(
                "{done} {files} ({}) to {}{skipped}",
                format_size(report.bytes),
                ui::display_path(&job.destination())
            ))
        } else {
            let shown: Vec<&str> = report.errors.iter().take(3).map(String::as_str).collect();
            let more = if report.errors.len() > 3 { "; …" } else { "" };
            Message::Error(format!(
                "{done} {files}, {} failed: {}{more}",
                report.errors.len(),
                shown.join("; ")
            ))
        });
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

    /// `:mv` without arguments – move the marked or selected entries to the
    /// other panel's directory, in the background like `:cp`.
    fn start_move(&mut self) -> std::result::Result<(), String> {
        let sources: Vec<PathBuf> = self
            .active_panel()
            .targets()
            .iter()
            .map(|e| e.path.clone())
            .collect();
        if sources.is_empty() {
            return Err("nothing to move".into());
        }
        let target = self.panels[1 - self.active].cwd.clone();
        copy::check_sources(&sources, &target)?;
        self.confirm_job(JobKind::Move, sources, target, None);
        Ok(())
    }

    /// `:mv <new name>` – rename the marked/selected entry. The new name is
    /// relative to the active panel's directory, so `sub/name` moves it there.
    fn mv(&mut self, arg: &str) {
        if self.busy() {
            return;
        }
        if arg.is_empty() {
            if let Err(e) = self.start_move() {
                self.message = Some(Message::Error(format!("mv: {e}")));
            }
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
        // Report a taken name now rather than after the dialog.
        if to.symlink_metadata().is_ok() {
            self.message = Some(Message::Error(format!("mv {name}: {arg} already exists")));
            return;
        }
        let names = names_of(std::slice::from_ref(&from));
        let pending = Pending::Rename {
            from,
            to,
            name,
            new_name: arg.to_string(),
        };
        self.confirm(pending, names);
    }

    /// Rename `from` to `to` after `:mv <name>` was confirmed.
    fn rename(&mut self, from: &Path, to: &Path, name: &str, new_name: &str) {
        let arg = new_name;
        if let Err(e) = ops::rename(from, to) {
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

    /// `:rm` – delete the marked entries, or the selected one if none are
    /// marked, after an OK/Cancel dialog. The dialog warns about non-empty
    /// directories, which are deleted recursively.
    fn rm(&mut self) {
        if let Some(targets) = self.delete_targets() {
            let paths: Vec<PathBuf> = targets.iter().map(|t| t.path.clone()).collect();
            let names = names_of(&paths);
            self.confirm(Pending::Delete(targets), names);
        }
    }

    /// The marked or selected entries as delete targets, or `None` (with a
    /// message) if there is nothing to delete or a job is running.
    fn delete_targets(&mut self) -> Option<Vec<DeleteTarget>> {
        if self.busy() {
            return None;
        }
        let mut targets = Vec::new();
        for entry in self.active_panel().targets() {
            match DeleteTarget::new(entry.path.clone(), entry.name.clone()) {
                Ok(t) => targets.push(t),
                Err(e) => {
                    self.message = Some(Message::Error(format!("rm {}: {e}", entry.name)));
                    return None;
                }
            }
        }
        if targets.is_empty() {
            self.message = Some(Message::Error("Nothing to delete".into()));
            return None;
        }
        Some(targets)
    }

    /// Ask before copying or moving `sources` (from the active panel) to `target`.
    fn confirm_job(
        &mut self,
        kind: JobKind,
        sources: Vec<PathBuf>,
        target: PathBuf,
        new_name: Option<std::ffi::OsString>,
    ) {
        let names = names_of(&sources);
        let pending = Pending::Job {
            kind,
            sources,
            source_dir: self.active_panel().cwd.clone(),
            target,
            new_name,
        };
        self.confirm(pending, names);
    }

    /// Run a command's action after its dialog was confirmed.
    fn run_pending(&mut self, pending: Pending) {
        match pending {
            Pending::Job {
                kind,
                sources,
                source_dir,
                target,
                new_name,
            } => self.job = Some(CopyJob::start(kind, sources, source_dir, target, new_name)),
            Pending::Delete(targets) => self.delete(&targets),
            Pending::Rename {
                from,
                to,
                name,
                new_name,
            } => self.rename(&from, &to, &name, &new_name),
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

    /// Open the mass-rename dialog for the marked entries, or for every entry
    /// in the active panel if none are marked.
    fn open_rename_many(&mut self, pattern: &str, template: &str) {
        if self.busy() {
            return;
        }
        let panel = self.active_panel();
        let sources: Vec<String> = if panel.marked_count() > 0 {
            panel.marked_entries().map(|e| e.name.clone()).collect()
        } else {
            panel
                .entries
                .iter()
                .filter(|e| e.kind != EntryKind::Parent)
                .map(|e| e.name.clone())
                .collect()
        };
        if sources.is_empty() {
            self.message = Some(Message::Error("Nothing to rename".into()));
            return;
        }
        let dialog = RenameDialog::new(panel.cwd.clone(), sources, pattern, template);
        self.open_dialog(Dialog::RenameMany(dialog));
    }

    fn apply_rename_many(&mut self, dialog: &RenameDialog) {
        let result = rename::apply(&dialog.dir, &dialog.plan);
        if result.is_ok() {
            self.active_panel_mut().clear_marks();
        }
        self.reload_panels();
        match result {
            Ok(n) => {
                let plural = if n == 1 { "y" } else { "ies" };
                self.message
                    .get_or_insert_with(|| Message::Info(format!("Renamed {n} entr{plural}")));
            }
            Err(e) => self.message = Some(Message::Error(format!("Rename failed: {e}"))),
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

/// A `:!` command waiting to be run by the event loop.
#[derive(Debug, PartialEq)]
struct ShellRequest {
    command: String,
    dir: PathBuf,
    other_dir: PathBuf,
}

/// File names as shown in dialogs, directories (not symlinks to them) with a
/// trailing `/`.
fn names_of(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            let name = p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            if p.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                format!("{name}/")
            } else {
                name
            }
        })
        .collect()
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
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

    /// Type a command and press OK in its confirmation dialog, if one opens.
    fn run_command(app: &mut App, text: &str) {
        type_command(app, text);
        if matches!(app.dialog, Some(Dialog::Confirm(_))) {
            app.handle_key(key(KeyCode::Char('y')));
        }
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
        run_command(&mut app, "rm");
        assert_eq!(app.mode, Mode::Normal);
        assert!(!tmp.path().join("f").exists());
        select(&mut app, "d");
        run_command(&mut app, "rm");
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
        assert!(tmp.path().join("f").exists()); // waits for OK
        app.handle_key(key(KeyCode::Char('y')));
        assert!(!tmp.path().join("f").exists());
        select(&mut app, "full");
        app.handle_key(key(KeyCode::Delete));
        app.handle_key(key(KeyCode::Char('y')));
        assert!(!tmp.path().join("full").exists());
    }

    #[test]
    fn rm_on_parent_entry_does_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app_in(&tmp);
        run_command(&mut app, "rm");
        assert!(matches!(app.message, Some(Message::Error(_))));
        assert!(tmp.path().exists());
    }

    #[test]
    fn rm_with_argument_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::File::create(tmp.path().join("f")).unwrap();
        let mut app = app_in(&tmp);
        select(&mut app, "f");
        run_command(&mut app, "rm other");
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
        assert_eq!(app.mode, Mode::Dialog);
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(app.mode, Mode::Normal);
        assert!(p.join("full/sub").exists() && p.join("a").exists());
        assert_eq!(app.active_panel().marked_count(), 2);

        type_command(&mut app, "rm");
        app.handle_key(key(KeyCode::Char('x'))); // ignored
        assert_eq!(app.mode, Mode::Dialog);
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
        run_command(&mut app, "mv new name.txt");
        assert!(!p.join("old.txt").exists() && p.join("new name.txt").exists());
        assert_eq!(app.active_panel().selected().unwrap().name, "new name.txt");

        run_command(&mut app, "mv taken");
        assert!(matches!(app.message, Some(Message::Error(_))));
        assert_eq!(std::fs::read_to_string(p.join("taken")).unwrap(), "keep");

        select(&mut app, "dir");
        run_command(&mut app, "mv renamed");
        assert!(p.join("renamed").is_dir());
    }

    #[test]
    fn mv_needs_exactly_one_target() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::write(p.join("a"), "").unwrap();
        std::fs::write(p.join("b"), "").unwrap();
        let mut app = app_in(&tmp);
        run_command(&mut app, "mv x"); // cursor on ".."
        assert!(matches!(app.message, Some(Message::Error(_))));

        select(&mut app, "a");
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char(' ')));
        run_command(&mut app, "mv x");
        assert!(matches!(app.message, Some(Message::Error(_))));
        assert!(p.join("a").exists() && p.join("b").exists());

        // With exactly one marked, that one is renamed even if the cursor is elsewhere.
        select(&mut app, "a");
        app.handle_key(key(KeyCode::Char(' '))); // unmark a; only b stays marked
        select(&mut app, "a");
        run_command(&mut app, "mv x");
        assert!(p.join("a").exists() && p.join("x").exists() && !p.join("b").exists());
    }

    #[test]
    fn m_key_moves_to_other_panel() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        select(&mut app, "a.txt");
        app.handle_key(key(KeyCode::Char('m')));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm(c)) if c.title() == "Move"));
        assert!(app.job.is_none());
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(app.mode, Mode::Normal);
        assert!(matches!(&app.job, Some(j) if j.kind == JobKind::Move));
        wait_done(&mut app);
        assert!(!src.join("a.txt").exists());
        assert!(dst.join("a.txt").exists());

        // On "..": nothing to move.
        app.active_panel_mut().state.select(Some(0));
        app.handle_key(key(KeyCode::Char('m')));
        assert!(app.dialog.is_none() && app.job.is_none());
        assert!(matches!(app.message, Some(Message::Error(_))));
    }

    fn rename_dialog(app: &App) -> &RenameDialog {
        match &app.dialog {
            Some(Dialog::RenameMany(d)) => d,
            other => panic!("expected rename dialog, got {other:?}"),
        }
    }

    fn type_keys(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn shift_m_renames_marked_entries() {
        let tmp = tempfile::tempdir().unwrap();
        for n in ["image1.jpg", "image2.jpg", "image10.jpg", "other.txt"] {
            std::fs::write(tmp.path().join(n), n).unwrap();
        }
        let mut app = app_in(&tmp);
        for n in ["image10.jpg", "image2.jpg"] {
            select(&mut app, n);
            app.handle_key(key(KeyCode::Char(' ')));
        }
        app.handle_key(key(KeyCode::Char('M')));
        assert_eq!(app.mode, Mode::Dialog);
        let froms: Vec<_> = rename_dialog(&app)
            .plan
            .items
            .iter()
            .map(|i| i.from.as_str())
            .collect();
        assert_eq!(froms, ["image2.jpg", "image10.jpg"]); // marked only, natural order

        type_keys(&mut app, "photo_{n:3}.{ext}");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.mode, Mode::Normal);
        let p = tmp.path();
        assert_eq!(
            std::fs::read_to_string(p.join("photo_001.jpg")).unwrap(),
            "image2.jpg"
        );
        assert_eq!(
            std::fs::read_to_string(p.join("photo_002.jpg")).unwrap(),
            "image10.jpg"
        );
        assert!(p.join("image1.jpg").exists() && p.join("other.txt").exists());
        assert_eq!(app.active_panel().marked_count(), 0);
        assert!(matches!(app.message, Some(Message::Info(_))));
    }

    #[test]
    fn mmv_command_prefills_and_applies() {
        let tmp = tempfile::tempdir().unwrap();
        for n in ["image1.jpg", "image2.jpg", "notes.txt"] {
            std::fs::write(tmp.path().join(n), "").unwrap();
        }
        let mut app = app_in(&tmp);
        type_command(&mut app, "mmv image*.jpg holiday {1}.jpg");
        let d = rename_dialog(&app);
        assert_eq!(d.fields[0].text(), "image*.jpg");
        assert_eq!(d.fields[1].text(), "holiday {1}.jpg");
        app.handle_key(key(KeyCode::Enter));
        assert!(tmp.path().join("holiday 1.jpg").exists());
        assert!(tmp.path().join("holiday 2.jpg").exists());
        assert!(tmp.path().join("notes.txt").exists());
    }

    #[test]
    fn rename_many_blocked_by_problems_and_cancellable() {
        let tmp = tempfile::tempdir().unwrap();
        for n in ["a", "b"] {
            std::fs::write(tmp.path().join(n), "").unwrap();
        }
        let mut app = app_in(&tmp);
        type_command(&mut app, "mmv * same");
        app.handle_key(key(KeyCode::Enter)); // duplicate names: ignored
        assert_eq!(app.mode, Mode::Dialog);
        assert_eq!(rename_dialog(&app).plan.problems, 2);
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.mode, Mode::Normal);
        assert!(app.dialog.is_none());
        assert!(tmp.path().join("a").exists() && tmp.path().join("b").exists());
    }

    #[test]
    fn help_opens_and_closes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app_in(&tmp);
        for open in [
            vec![key(KeyCode::Char('?'))],
            vec![key(KeyCode::F(1))],
            ":help\r"
                .chars()
                .map(|c| {
                    key(if c == '\r' {
                        KeyCode::Enter
                    } else {
                        KeyCode::Char(c)
                    })
                })
                .collect(),
        ] {
            for k in open {
                app.handle_key(k);
            }
            assert!(matches!(app.dialog, Some(Dialog::Help(_))));
            app.handle_key(key(KeyCode::Char('j'))); // scrolls, stays open
            assert_eq!(app.mode, Mode::Dialog);
            app.handle_key(key(KeyCode::Char('q'))); // closes help, doesn't quit
            assert_eq!(app.mode, Mode::Normal);
            assert!(app.dialog.is_none() && !app.quit);
        }
    }

    /// Call `tick()` until `cond` holds (the copy runs on a worker thread).
    fn wait_for(app: &mut App, cond: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            app.tick();
            if cond(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for the copy");
    }

    fn wait_done(app: &mut App) {
        wait_for(app, |a| a.job.is_none());
    }

    /// src/ with a.txt, b.txt, c.log and dir/inner.txt; dst/ empty. The left
    /// panel shows src, the right one dst.
    fn copy_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, App) {
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        std::fs::create_dir_all(src.join("dir")).unwrap();
        std::fs::create_dir(&dst).unwrap();
        for n in ["a.txt", "b.txt", "c.log", "dir/inner.txt"] {
            std::fs::write(src.join(n), n).unwrap();
        }
        let app = App::new(&src, &dst).unwrap();
        (tmp, src, dst, app)
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn cp_copies_cursor_entry_to_other_panel() {
        let (_tmp, _src, dst, mut app) = copy_fixture();
        select(&mut app, "dir");
        run_command(&mut app, "cp");
        assert!(app.job.is_some());
        wait_done(&mut app);
        assert_eq!(
            std::fs::read_to_string(dst.join("dir/inner.txt")).unwrap(),
            "dir/inner.txt"
        );
        assert!(matches!(&app.message, Some(Message::Info(m)) if m.starts_with("Copied 1 file")));
        // The other panel shows the new entry.
        assert!(app.panels[1].entries.iter().any(|e| e.name == "dir"));
    }

    #[test]
    fn cp_marked_and_patterns() {
        let (_tmp, _src, dst, mut app) = copy_fixture();
        for n in ["a.txt", "c.log"] {
            select(&mut app, n);
            app.handle_key(key(KeyCode::Char(' ')));
        }
        // With marks, the pattern filters the marked set.
        run_command(&mut app, "copy *.txt ../dst");
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["a.txt"]);
        assert_eq!(app.active_panel().marked_count(), 0); // cleared on success

        // Without marks, the pattern picks from the whole listing.
        run_command(&mut app, "cp *.txt *.log ../dst");
        wait_for(&mut app, |a| a.dialog.is_some()); // a.txt exists now
        app.handle_key(key(KeyCode::Char('s')));
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["a.txt", "b.txt", "c.log"]);
        assert!(matches!(&app.message, Some(Message::Info(m)) if m.contains("1 skipped")));

        for bad in ["cp *.zip ../dst", "cp *.txt"] {
            run_command(&mut app, bad);
            assert!(app.job.is_none(), "{bad}");
            assert!(matches!(app.message, Some(Message::Error(_))), "{bad}");
        }
    }

    #[test]
    fn cp_single_argument_is_the_target() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        select(&mut app, "a.txt");

        // An existing directory: copy into it.
        run_command(&mut app, "cp dir");
        wait_done(&mut app);
        assert!(src.join("dir/a.txt").exists());
        run_command(&mut app, "cp ../dst");
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["a.txt"]);

        // Anything else: a new name for the selected entry.
        select(&mut app, "a.txt");
        run_command(&mut app, "cp a.bak");
        wait_done(&mut app);
        assert_eq!(std::fs::read_to_string(src.join("a.bak")).unwrap(), "a.txt");
        assert!(matches!(&app.message, Some(Message::Info(m)) if m.contains("a.bak")));
        select(&mut app, "dir");
        run_command(&mut app, "cp ../dst/dir2");
        wait_done(&mut app);
        assert!(dst.join("dir2/inner.txt").exists());

        // A taken name asks before overwriting.
        select(&mut app, "a.txt");
        run_command(&mut app, "cp b.txt");
        wait_for(&mut app, |a| a.dialog.is_some());
        app.handle_key(key(KeyCode::Char('o')));
        wait_done(&mut app);
        assert_eq!(std::fs::read_to_string(src.join("b.txt")).unwrap(), "a.txt");

        for bad in ["cp a.txt", "cp missing/", "cp nowhere/x", "cp a*"] {
            select(&mut app, "a.txt");
            type_command(&mut app, bad);
            assert!(app.dialog.is_none() && app.job.is_none(), "{bad}");
            assert!(matches!(app.message, Some(Message::Error(_))), "{bad}");
        }
        select(&mut app, "dir");
        type_command(&mut app, "cp dir/sub");
        assert!(matches!(&app.message, Some(Message::Error(m)) if m.contains("into itself")));

        // Several entries need a directory.
        for n in ["a.txt", "c.log"] {
            select(&mut app, n);
            app.handle_key(key(KeyCode::Char(' ')));
        }
        type_command(&mut app, "cp new");
        assert!(matches!(&app.message, Some(Message::Error(m)) if m.contains("not a directory")));
    }

    #[test]
    fn cp_target_option() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        select(&mut app, "a.txt");
        run_command(&mut app, "cp -t dir");
        wait_done(&mut app);
        assert!(src.join("dir/a.txt").exists());
        assert!(listing(&dst).is_empty());

        run_command(&mut app, r#"cp b.txt -t "../dst""#);
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["b.txt"]);

        for bad in [
            "cp -t",
            "cp -t a -t b",
            "cp -x",
            "cp 'open",
            "cp -t .",
            "cp -t missing",
        ] {
            type_command(&mut app, bad);
            assert!(app.job.is_none(), "{bad}");
            assert!(matches!(app.message, Some(Message::Error(_))), "{bad}");
        }
        // `--` allows patterns that start with a dash.
        std::fs::write(src.join("-odd"), "").unwrap();
        app.panels[0].refresh().unwrap();
        run_command(&mut app, "cp -- -odd ../dst");
        wait_done(&mut app);
        assert!(dst.join("-odd").exists());
    }

    #[test]
    fn cp_conflict_dialog() {
        let (_tmp, _src, dst, mut app) = copy_fixture();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        select(&mut app, "a.txt");

        run_command(&mut app, "cp");
        wait_for(&mut app, |a| a.dialog.is_some());
        assert!(
            matches!(&app.dialog, Some(Dialog::CopyConflicts { conflicts, .. }) if conflicts == &["a.txt"])
        );
        app.handle_key(key(KeyCode::Esc));
        wait_done(&mut app);
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "old");

        run_command(&mut app, "cp");
        wait_for(&mut app, |a| a.dialog.is_some());
        app.handle_key(key(KeyCode::Char('x'))); // ignored, dialog stays
        assert_eq!(app.mode, Mode::Dialog);
        app.handle_key(key(KeyCode::Char('o')));
        wait_done(&mut app);
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "a.txt");
    }

    #[test]
    fn busy_while_copying() {
        let (_tmp, src, _dst, mut app) = copy_fixture();
        select(&mut app, "a.txt");
        run_command(&mut app, "cp");
        // The job stays registered until tick() sees it finish.
        assert!(app.job.is_some());
        for cmd in ["cp", "rm", "mv x", "mmv * x"] {
            type_command(&mut app, cmd);
            assert!(
                matches!(&app.message, Some(Message::Error(m)) if m.contains("in progress")),
                "{cmd}"
            );
        }
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.quit);
        wait_done(&mut app);
        assert!(src.join("a.txt").exists());
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.quit);
    }

    #[test]
    fn cp_refuses_same_directory() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("f"), "").unwrap();
        let mut app = app_in(&tmp); // both panels show the same directory
        select(&mut app, "f");
        run_command(&mut app, "cp");
        assert!(app.job.is_none());
        assert!(matches!(&app.message, Some(Message::Error(m)) if m.contains("same directory")));
    }

    #[test]
    fn d_key_confirms_then_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("f"), "").unwrap();
        std::fs::create_dir(tmp.path().join("full")).unwrap();
        std::fs::write(tmp.path().join("full/x"), "").unwrap();
        let mut app = app_in(&tmp);
        select(&mut app, "f");
        app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm(c)) if !c.ok && c.names == ["f"]));
        // Cancel is selected: move to OK, then Enter.
        app.handle_key(key(KeyCode::Left));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.mode, Mode::Normal);
        assert!(!tmp.path().join("f").exists());

        // Non-empty directories: the same dialog, no second prompt.
        select(&mut app, "full");
        app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm(c)) if c.names == ["full/"]));
        app.handle_key(key(KeyCode::Char('y')));
        assert!(app.dialog.is_none());
        assert!(!tmp.path().join("full").exists());
    }

    #[test]
    fn shortcut_dialog_cancels() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        select(&mut app, "a.txt");
        // Cancel is the default, so Enter right away cancels.
        app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm(c)) if !c.ok));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.dialog.is_none());
        assert!(src.join("a.txt").exists());
        assert!(matches!(&app.message, Some(Message::Info(m)) if m == "Delete cancelled"));
        // Tab toggles to OK; Esc and n cancel regardless.
        app.handle_key(key(KeyCode::Char('c')));
        app.handle_key(key(KeyCode::Tab));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm(c)) if c.ok));
        app.handle_key(key(KeyCode::Esc));
        app.handle_key(key(KeyCode::Char('m')));
        app.handle_key(key(KeyCode::Char('n')));
        assert!(app.dialog.is_none() && app.job.is_none());
        assert!(listing(&dst).is_empty());
        // Problems are reported without a dialog.
        app.panels[1].change_dir(&src, None).unwrap();
        app.handle_key(key(KeyCode::Char('c')));
        assert!(app.dialog.is_none());
        assert!(matches!(&app.message, Some(Message::Error(m)) if m.contains("same directory")));
    }

    #[test]
    fn commands_wait_for_confirmation() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        select(&mut app, "a.txt");
        for (cmd, title) in [
            ("cp", "Copy"),
            ("copy *.log ../dst", "Copy"),
            ("cp a.bak", "Copy"),
            ("mv", "Move"),
            ("mv z.txt", "Rename"),
            ("move", "Move"),
            ("rm", "Delete"),
        ] {
            type_command(&mut app, cmd);
            assert!(
                matches!(&app.dialog, Some(Dialog::Confirm(c)) if c.title() == title && !c.ok),
                "{cmd}"
            );
            app.handle_key(key(KeyCode::Enter)); // Cancel is the default
            assert!(app.dialog.is_none() && app.job.is_none(), "{cmd}");
            assert!(
                matches!(&app.message, Some(Message::Info(m)) if m == &format!("{title} cancelled")),
                "{cmd}"
            );
        }
        assert_eq!(listing(&src), ["a.txt", "b.txt", "c.log", "dir"]);
        assert!(listing(&dst).is_empty());
    }

    #[test]
    fn confirmations_can_be_turned_off() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        // Commands run right away; shortcuts still ask.
        app.confirm_commands = false;
        select(&mut app, "a.txt");
        type_command(&mut app, "rm");
        assert!(app.dialog.is_none());
        assert!(!src.join("a.txt").exists());
        select(&mut app, "b.txt");
        app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(app.dialog, Some(Dialog::Confirm(_))));
        app.handle_key(key(KeyCode::Esc));

        // Shortcuts run right away; commands ask again.
        app.confirm_commands = true;
        app.confirm_shortcuts = false;
        app.handle_key(key(KeyCode::Char('c')));
        assert!(app.dialog.is_none());
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["b.txt"]);
        select(&mut app, "c.log");
        type_command(&mut app, "mv");
        assert!(matches!(app.dialog, Some(Dialog::Confirm(_))));
        app.handle_key(key(KeyCode::Esc));
        type_command(&mut app, "mv c.txt");
        assert!(matches!(app.dialog, Some(Dialog::Confirm(_))));
        app.handle_key(key(KeyCode::Esc));
        assert!(src.join("c.log").exists());
    }

    #[test]
    fn shell_commands_are_expanded_and_queued() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        let (src, dst) = (canon(&src), canon(&dst));
        type_command(&mut app, "!!");
        assert!(matches!(&app.message, Some(Message::Error(m)) if m.contains("No previous")));
        type_command(&mut app, "!");
        assert!(matches!(&app.message, Some(Message::Error(m)) if m == "No shell command"));
        type_command(&mut app, "!ls %"); // cursor on ".."
        assert!(app.shell_request.is_none());
        assert!(matches!(&app.message, Some(Message::Error(_))));

        for n in ["a.txt", "dir"] {
            select(&mut app, n);
            app.handle_key(key(KeyCode::Char(' ')));
        }
        type_command(&mut app, "!du -sh % | sort");
        let expected = ShellRequest {
            command: "du -sh 'dir' 'a.txt' | sort".into(), // listing order
            dir: src.clone(),
            other_dir: dst.clone(),
        };
        assert_eq!(app.shell_request.take(), Some(expected));

        // `:!!` repeats it, re-expanding `%` for the current selection.
        app.active_panel_mut().clear_marks();
        select(&mut app, "b.txt");
        type_command(&mut app, "!!");
        let request = app.shell_request.take().unwrap();
        assert_eq!(request.command, "du -sh 'b.txt' | sort");
        assert_eq!(app.last_shell.as_deref(), Some("du -sh % | sort"));
    }

    fn canon(p: &Path) -> PathBuf {
        std::fs::canonicalize(p).unwrap()
    }

    #[test]
    fn keymap_can_rebind_and_unbind() {
        let (_tmp, _src, _dst, mut app) = copy_fixture();
        select(&mut app, "b.txt");
        app.key_bindings.insert(Key::Char('j'), "cursor-up".into());
        app.key_bindings.remove(&Key::Char('d'));
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(app.active_panel().selected().unwrap().name, "a.txt");
        app.handle_key(key(KeyCode::Char('d'))); // unbound: nothing happens
        assert!(app.dialog.is_none() && app.message.is_none());

        // Actions can be typed too.
        type_command(&mut app, "cursor-down");
        assert_eq!(app.active_panel().selected().unwrap().name, "b.txt");

        // command-mode pre-fills the command line, trailing space included.
        app.key_bindings
            .insert(Key::Char('c'), "command-mode cp ".into());
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.mode, Mode::Command);
        assert_eq!(app.cmdline.text(), "cp ");
        app.handle_key(key(KeyCode::Esc));

        // Ctrl-C quits even with an empty keymap.
        app.key_bindings.clear();
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.quit);
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.quit);
    }

    #[test]
    fn overriding_builtin_commands() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        std::fs::create_dir(src.join("sub")).unwrap();
        app.active_panel_mut().refresh().unwrap();
        app.commands.insert("cp".into(), "cp -t sub".into());
        app.confirm_commands = false;
        app.confirm_shortcuts = false;

        // `:cp` and the `c` key both use the override, without looping.
        select(&mut app, "a.txt");
        type_command(&mut app, "cp");
        wait_done(&mut app);
        assert!(src.join("sub/a.txt").exists());
        select(&mut app, "b.txt");
        app.handle_key(key(KeyCode::Char('c')));
        wait_done(&mut app);
        assert!(src.join("sub/b.txt").exists());
        assert!(listing(&dst).is_empty());

        // `:builtin cp` reaches the original, copying to the other panel.
        type_command(&mut app, "builtin cp");
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["b.txt"]);
    }

    #[test]
    fn custom_commands_expand_with_arguments() {
        let (_tmp, src, _dst, mut app) = copy_fixture();
        app.commands = [("nvim", "!nvim %"), ("up", "cd .."), ("again", "nvim")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        select(&mut app, "a.txt");
        type_command(&mut app, "nvim");
        assert_eq!(app.shell_request.take().unwrap().command, "nvim 'a.txt'");
        type_command(&mut app, "nvim -O");
        assert_eq!(app.shell_request.take().unwrap().command, "nvim 'a.txt' -O");
        assert_eq!(app.last_shell.as_deref(), Some("nvim % -O"));

        // A custom command can't call another one.
        type_command(&mut app, "again");
        assert!(app.shell_request.is_none());
        assert!(matches!(&app.message, Some(Message::Error(m)) if m == "Not a command: nvim"));
        type_command(&mut app, "nope");
        assert!(matches!(&app.message, Some(Message::Error(m)) if m == "Not a command: nope"));

        type_command(&mut app, "up");
        assert_eq!(app.active_panel().cwd, canon(src.parent().unwrap()));
    }

    #[test]
    fn bound_keys_run_commands() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        app.commands.insert("nvim".into(), "!nvim %".into());
        for (k, v) in [
            (Key::Char('e'), "nvim"),
            (Key::F(5), "cp"),
            (Key::Ctrl('u'), "cd .."),
        ] {
            app.key_bindings.insert(k, v.to_string());
        }
        select(&mut app, "a.txt");
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.shell_request.take().unwrap().command, "nvim 'a.txt'");

        // Bound keys are shortcuts, so confirm_shortcuts applies.
        app.handle_key(key(KeyCode::F(5)));
        assert!(matches!(app.dialog, Some(Dialog::Confirm(_))));
        app.handle_key(key(KeyCode::Esc));
        app.confirm_shortcuts = false;
        app.handle_key(key(KeyCode::F(5)));
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["a.txt"]);

        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.active_panel().cwd, canon(src.parent().unwrap()));
        // Unbound keys still do their usual thing.
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(app.active_panel().selected_index(), 1);
    }

    #[test]
    fn mv_without_args_moves_to_other_panel() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        // Cursor entry.
        select(&mut app, "dir");
        run_command(&mut app, "mv");
        assert!(matches!(&app.job, Some(j) if j.kind == JobKind::Move));
        wait_done(&mut app);
        assert!(!src.join("dir").exists());
        assert!(dst.join("dir/inner.txt").exists());
        assert!(matches!(&app.message, Some(Message::Info(m)) if m.starts_with("Moved 1 file")));
        assert!(!app.panels[0].entries.iter().any(|e| e.name == "dir"));

        // Marked entries, via the `m` shortcut.
        for n in ["a.txt", "c.log"] {
            select(&mut app, n);
            app.handle_key(key(KeyCode::Char(' ')));
        }
        app.handle_key(key(KeyCode::Char('m')));
        app.handle_key(key(KeyCode::Char('y')));
        wait_done(&mut app);
        assert_eq!(listing(&src), ["b.txt"]);
        assert_eq!(listing(&dst), ["a.txt", "c.log", "dir"]);
    }

    #[test]
    fn mv_conflicts_and_same_dir() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        select(&mut app, "a.txt");
        run_command(&mut app, "mv");
        wait_for(&mut app, |a| a.dialog.is_some());
        app.handle_key(key(KeyCode::Char('s')));
        wait_done(&mut app);
        assert!(src.join("a.txt").exists()); // skipped, so not moved
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "old");

        run_command(&mut app, "mv");
        wait_for(&mut app, |a| a.dialog.is_some());
        app.handle_key(key(KeyCode::Char('o')));
        wait_done(&mut app);
        assert!(!src.join("a.txt").exists());
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "a.txt");

        // Both panels in the same directory.
        app.panels[1].change_dir(&src, None).unwrap();
        select(&mut app, "b.txt");
        run_command(&mut app, "mv");
        assert!(app.job.is_none());
        assert!(matches!(&app.message, Some(Message::Error(m)) if m.contains("same directory")));
    }

    #[test]
    fn c_key_copies_marked_to_other_panel() {
        let (_tmp, src, dst, mut app) = copy_fixture();
        for n in ["a.txt", "b.txt"] {
            select(&mut app, n);
            app.handle_key(key(KeyCode::Char(' ')));
        }
        app.handle_key(key(KeyCode::Char('c')));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm(c)) if c.names == ["a.txt", "b.txt"]));
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(app.mode, Mode::Normal);
        assert!(matches!(&app.job, Some(j) if j.kind == JobKind::Copy));
        wait_done(&mut app);
        assert_eq!(listing(&dst), ["a.txt", "b.txt"]);
        assert!(src.join("a.txt").exists());
        assert_eq!(app.panels[0].marked_count(), 0);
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

    #[test]
    fn details_view() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), "hello").unwrap();
        std::fs::write(tmp.path().join("b.txt"), "").unwrap();
        let mut app = App::new(tmp.path(), tmp.path()).unwrap();
        let details = |app: &App| match &app.dialog {
            Some(Dialog::Details(d)) => d.details.clone(),
            other => panic!("no details view: {other:?}"),
        };

        // `..` is selected first: the parent directory is shown.
        app.handle_key(key(KeyCode::Char('i')));
        let parent = tmp.path().parent().unwrap();
        assert_eq!(details(&app).get("Type"), Some("Directory"));
        assert_eq!(
            details(&app).get("Name").unwrap().trim_end_matches('/'),
            parent.file_name().unwrap().to_str().unwrap()
        );
        app.handle_key(key(KeyCode::Esc));
        assert!(app.dialog.is_none());
        assert_eq!(app.mode, Mode::Normal);

        app.active_panel_mut().select_name("a.txt");
        type_command(&mut app, "details");
        assert_eq!(details(&app).title, "a.txt");
        assert_eq!(details(&app).get("Size"), Some("5 bytes"));
        app.handle_key(key(KeyCode::Char('i')));
        assert!(app.dialog.is_none());

        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char(' ')));
        type_command(&mut app, "info");
        assert_eq!(details(&app).get("Name"), Some("2 entries (2 files)"));
        assert_eq!(details(&app).get("Modified"), Some(crate::details::NA));
    }
}
