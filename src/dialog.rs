//! Modal dialogs shown over the panels.

use std::ffi::OsString;
use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::cmdline::CmdLine;
use crate::details::Details;
use crate::job::JobKind;
use crate::ops::DeleteTarget;
use crate::rename::{self, Glob, RenamePlan, Template};

#[derive(Debug)]
pub enum Dialog {
    /// OK/Cancel before `:cp`, `:mv` or `:rm` (and their shortcuts) run.
    Confirm(Confirm),
    RenameMany(RenameDialog),
    Help(HelpView),
    /// The `:details` view of the marked/selected entries.
    Details(DetailsView),
    /// Files that already exist in the copy target (relative to `target`).
    CopyConflicts {
        conflicts: Vec<String>,
        target: String,
    },
}

/// What a confirmed command does.
#[derive(Debug)]
pub enum Pending {
    /// Copy or move `sources` from `source_dir` into `target`, or copy the
    /// one source to `target/new_name`.
    Job {
        kind: JobKind,
        sources: Vec<PathBuf>,
        source_dir: PathBuf,
        target: PathBuf,
        new_name: Option<OsString>,
    },
    Delete(Vec<DeleteTarget>),
    /// `:mv <new_name>`: rename the entry `name` at `from` to `to`.
    Rename {
        from: PathBuf,
        to: PathBuf,
        name: String,
        new_name: String,
    },
}

/// OK/Cancel dialog showing a command's action, sources and target.
#[derive(Debug)]
pub struct Confirm {
    pub pending: Pending,
    /// Source names as shown, directories with a trailing `/`.
    pub names: Vec<String>,
    /// Whether the OK button is selected. Cancel is the default, so a stray
    /// Enter never runs anything.
    pub ok: bool,
}

impl Confirm {
    pub fn new(pending: Pending, names: Vec<String>) -> Self {
        Self {
            pending,
            names,
            ok: false,
        }
    }

    pub fn title(&self) -> &'static str {
        match &self.pending {
            Pending::Job { kind, .. } => kind.verb(),
            Pending::Delete(_) => "Delete",
            Pending::Rename { .. } => "Rename",
        }
    }

    /// Enter presses the selected button; arrows, Tab and h/l switch buttons;
    /// y/o mean OK and n/c/q/Esc Cancel.
    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Enter if self.ok => Outcome::Apply,
            KeyCode::Enter => Outcome::Cancel,
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Char('h' | 'l') => {
                self.ok = !self.ok;
                Outcome::Continue
            }
            KeyCode::Char('y' | 'Y' | 'o' | 'O') => Outcome::Apply,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Outcome::Cancel,
            KeyCode::Char('n' | 'N' | 'c' | 'C' | 'q') | KeyCode::Esc => Outcome::Cancel,
            _ => Outcome::Continue,
        }
    }
}

/// Scroll state of the help overlay.
#[derive(Debug, Default)]
pub struct HelpView {
    pub scroll: usize,
    /// Visible rows, updated on every render.
    pub page: usize,
    /// Total number of help lines.
    pub len: usize,
}

impl HelpView {
    /// A help view of `len` lines (corrected on every render).
    pub fn new(len: usize) -> Self {
        Self {
            scroll: 0,
            page: 10,
            len,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        let page = self.page.max(1) as isize;
        let delta = match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::F(1) | KeyCode::Char('q' | '?') => {
                return Outcome::Cancel;
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Outcome::Cancel;
            }
            KeyCode::Char('j') | KeyCode::Down => 1,
            KeyCode::Char('k') | KeyCode::Up => -1,
            KeyCode::PageDown | KeyCode::Char(' ') => page,
            KeyCode::PageUp => -page,
            KeyCode::Char('g') | KeyCode::Home => isize::MIN,
            KeyCode::Char('G') | KeyCode::End => isize::MAX,
            _ => 0,
        };
        self.scroll_by(delta);
        Outcome::Continue
    }

    /// Scroll, keeping the last page filled.
    pub fn scroll_by(&mut self, delta: isize) {
        let max = self.len.saturating_sub(self.page);
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
    }
}

/// The details view: read-only rows that scroll like the help view.
#[derive(Debug)]
pub struct DetailsView {
    pub details: Details,
    pub scroll: HelpView,
}

impl DetailsView {
    pub fn new(details: Details) -> Self {
        let len = details.rows.len();
        Self {
            details,
            scroll: HelpView::new(len),
        }
    }

    /// Closes on Esc, Enter, q and i (and whatever closes the help view);
    /// other keys scroll.
    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if key.code == KeyCode::Char('i') {
            return Outcome::Cancel;
        }
        self.scroll.handle_key(key)
    }
}

/// What the app should do after a dialog handled a key.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Cancel,
    Apply,
}

pub const FIELD_MATCH: usize = 0;
pub const FIELD_TEMPLATE: usize = 1;
pub const FIELD_START: usize = 2;
pub const FIELD_LABELS: [&str; 3] = ["Match:", "Rename to:", "Start at:"];

/// State of the mass-rename dialog: three input fields and a live preview.
#[derive(Debug)]
pub struct RenameDialog {
    pub fields: [CmdLine; 3],
    pub focus: usize,
    /// Directory the sources live in.
    pub dir: PathBuf,
    /// Names the Match pattern is applied to.
    sources: Vec<String>,
    pub plan: RenamePlan,
    /// Pattern/template/start error; blocks applying.
    pub error: Option<String>,
    /// First visible preview row.
    pub scroll: usize,
    /// Visible preview rows, updated on every render.
    pub page: usize,
}

impl RenameDialog {
    pub fn new(dir: PathBuf, sources: Vec<String>, pattern: &str, template: &str) -> Self {
        let mut fields: [CmdLine; 3] = Default::default();
        fields[FIELD_MATCH].set(pattern);
        fields[FIELD_TEMPLATE].set(template);
        fields[FIELD_START].set("1");
        let mut dialog = Self {
            fields,
            focus: FIELD_TEMPLATE,
            dir,
            sources,
            plan: RenamePlan::default(),
            error: None,
            scroll: 0,
            page: 10,
        };
        dialog.recompute();
        dialog
    }

    /// True when Enter would rename something without problems.
    pub fn can_apply(&self) -> bool {
        self.error.is_none() && self.plan.problems == 0 && self.plan.changes() > 0
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::Char('c') if ctrl => return Outcome::Cancel,
            KeyCode::Enter if self.can_apply() => return Outcome::Apply,
            KeyCode::Enter => {}
            KeyCode::Tab => self.focus = (self.focus + 1) % self.fields.len(),
            KeyCode::BackTab => {
                self.focus = (self.focus + self.fields.len() - 1) % self.fields.len()
            }
            KeyCode::Up => self.scroll_by(-1),
            KeyCode::Down => self.scroll_by(1),
            KeyCode::PageUp => self.scroll_by(-(self.page.max(1) as isize)),
            KeyCode::PageDown => self.scroll_by(self.page.max(1) as isize),
            _ => {
                if self.fields[self.focus].edit(&key) {
                    self.recompute();
                }
            }
        }
        Outcome::Continue
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.plan.items.len().saturating_sub(self.page);
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
    }

    /// Rebuild the preview from the current field values.
    fn recompute(&mut self) {
        match self.build_plan() {
            Ok(plan) => {
                self.plan = plan;
                self.error = None;
            }
            Err(e) => {
                // Keep showing the last good preview under the error.
                self.error = Some(e);
            }
        }
        self.scroll_by(0);
    }

    fn build_plan(&self) -> Result<RenamePlan, String> {
        let pattern = self.fields[FIELD_MATCH].text();
        let glob = Glob::new(if pattern.is_empty() { "*" } else { pattern })?;
        // An empty template previews every name unchanged.
        let template = self.fields[FIELD_TEMPLATE].text();
        let template = Template::parse(if template.is_empty() {
            "{file}"
        } else {
            template
        })?;
        let start = self.fields[FIELD_START]
            .text()
            .trim()
            .parse::<u64>()
            .map_err(|_| "Start at must be a non-negative number".to_string())?;
        rename::plan(&self.dir, &self.sources, &glob, &template, start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(d: &mut RenameDialog, text: &str) {
        for c in text.chars() {
            d.handle_key(key(KeyCode::Char(c)));
        }
    }

    fn dialog(names: &[&str]) -> (tempfile::TempDir, RenameDialog) {
        let tmp = tempfile::tempdir().unwrap();
        for n in names {
            std::fs::write(tmp.path().join(n), "").unwrap();
        }
        let sources = names.iter().map(|s| s.to_string()).collect();
        let d = RenameDialog::new(tmp.path().to_path_buf(), sources, "*", "");
        (tmp, d)
    }

    #[test]
    fn help_scrolls_and_closes() {
        let mut h =
            HelpView::new(crate::help::lines(&Default::default(), &Default::default()).len());
        h.page = 5;
        assert!(h.len > 5);
        h.handle_key(key(KeyCode::Char('k')));
        assert_eq!(h.scroll, 0);
        h.handle_key(key(KeyCode::Char('j')));
        assert_eq!(h.scroll, 1);
        h.handle_key(key(KeyCode::Char('G')));
        assert_eq!(h.scroll, h.len - 5);
        h.handle_key(key(KeyCode::PageDown));
        assert_eq!(h.scroll, h.len - 5);
        h.handle_key(key(KeyCode::Char('g')));
        assert_eq!(h.scroll, 0);
        assert_eq!(h.handle_key(key(KeyCode::Char('x'))), Outcome::Continue);
        assert_eq!(h.handle_key(key(KeyCode::Char('?'))), Outcome::Cancel);
        assert_eq!(h.handle_key(key(KeyCode::Esc)), Outcome::Cancel);
    }

    #[test]
    fn preview_updates_while_typing() {
        let (_tmp, mut d) = dialog(&["b.jpg", "a.jpg", "notes.txt"]);
        assert_eq!(d.plan.items.len(), 3);
        assert!(!d.can_apply()); // empty template: nothing changes
        assert_eq!(d.handle_key(key(KeyCode::Enter)), Outcome::Continue);

        type_text(&mut d, "p{n}.{ext}");
        assert!(d.can_apply());
        d.handle_key(key(KeyCode::BackTab)); // to Match
        assert_eq!(d.focus, FIELD_MATCH);
        d.handle_key(key(KeyCode::Backspace));
        type_text(&mut d, "*.jpg");
        let to: Vec<_> = d.plan.items.iter().map(|i| i.to.as_str()).collect();
        assert_eq!(to, ["p1.jpg", "p2.jpg"]);
        assert_eq!(d.handle_key(key(KeyCode::Enter)), Outcome::Apply);
    }

    #[test]
    fn errors_block_apply() {
        let (_tmp, mut d) = dialog(&["a", "b"]);
        type_text(&mut d, "x{oops");
        assert!(d.error.is_some() && !d.can_apply());
        d.handle_key(key(KeyCode::Backspace));
        d.handle_key(key(KeyCode::Backspace));
        d.handle_key(key(KeyCode::Backspace));
        d.handle_key(key(KeyCode::Backspace));
        d.handle_key(key(KeyCode::Backspace)); // "x"
        assert!(d.error.is_none());
        assert_eq!(d.plan.problems, 2); // both become "x"
        assert!(!d.can_apply());

        type_text(&mut d, "{n}");
        assert!(d.can_apply());
        d.handle_key(key(KeyCode::Tab)); // to Start
        d.handle_key(key(KeyCode::Backspace));
        type_text(&mut d, "z");
        assert!(d.error.is_some() && !d.can_apply());
        assert_eq!(d.handle_key(key(KeyCode::Esc)), Outcome::Cancel);
    }
}
