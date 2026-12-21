use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ratatui::widgets::TableState;

use crate::entry::{Entry, EntryKind, natural_cmp};

/// One file browser panel: a directory and the selection within its listing.
#[derive(Debug)]
pub struct Panel {
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    pub state: TableState,
    pub show_hidden: bool,
    /// Number of visible rows, updated on every render; used for paging.
    pub page_size: usize,
    /// Names of the marked (multi-selected) entries in the current directory.
    marked: HashSet<String>,
}

impl Panel {
    pub fn new(dir: impl AsRef<Path>) -> io::Result<Self> {
        let cwd = fs::canonicalize(dir)?;
        let entries = read_entries(&cwd, false)?;
        let mut panel = Self {
            cwd,
            entries,
            state: TableState::default(),
            show_hidden: false,
            page_size: 10,
            marked: HashSet::new(),
        };
        panel.select_index(0);
        Ok(panel)
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.state.selected().and_then(|i| self.entries.get(i))
    }

    pub fn selected_index(&self) -> usize {
        self.state.selected().unwrap_or(0)
    }

    /// Change to `dir`, selecting the entry named `select` if present.
    /// On error the panel is left unchanged.
    pub fn change_dir(&mut self, dir: &Path, select: Option<&str>) -> io::Result<()> {
        let dir = fs::canonicalize(dir)?;
        let entries = read_entries(&dir, self.show_hidden)?;
        self.cwd = dir;
        self.entries = entries;
        self.marked.clear();
        *self.state.offset_mut() = 0;
        self.select_name_or(select, 0);
        Ok(())
    }

    /// Enter the selected entry if it is a directory (or `..`).
    pub fn enter(&mut self) -> io::Result<()> {
        let Some(entry) = self.selected() else {
            return Ok(());
        };
        if entry.kind == EntryKind::Parent {
            return self.go_parent();
        }
        if entry.is_dir() {
            // Note: paths are canonicalized, so entering a symlinked directory
            // shows its real location and `..` goes to the real parent.
            let path = entry.path.clone();
            return self.change_dir(&path, None);
        }
        Ok(())
    }

    /// Go to the parent directory, keeping the directory we came from selected.
    pub fn go_parent(&mut self) -> io::Result<()> {
        let Some(parent) = self.cwd.parent().map(Path::to_path_buf) else {
            return Ok(());
        };
        let came_from = self
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        self.change_dir(&parent, came_from.as_deref())
    }

    /// Re-read the current directory, keeping the selection by name if possible.
    pub fn refresh(&mut self) -> io::Result<()> {
        let name = self.selected().map(|e| e.name.clone());
        let index = self.selected_index();
        self.entries = read_entries(&self.cwd, self.show_hidden)?;
        // Drop marks of entries that disappeared (deleted, or now hidden).
        let names: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        self.marked.retain(|n| names.contains(n.as_str()));
        self.select_name_or(name.as_deref(), index);
        Ok(())
    }

    /// Toggle the mark of the entry under the cursor and move to the next one.
    /// The `..` entry cannot be marked.
    pub fn toggle_mark(&mut self) {
        if let Some(entry) = self.selected()
            && entry.kind != EntryKind::Parent
        {
            let name = entry.name.clone();
            if !self.marked.remove(&name) {
                self.marked.insert(name);
            }
        }
        self.move_by(1);
    }

    pub fn is_marked(&self, entry: &Entry) -> bool {
        self.marked.contains(&entry.name)
    }

    /// Marked entries in listing order.
    pub fn marked_entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| self.is_marked(e))
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
    }

    pub fn marked_count(&self) -> usize {
        self.marked.len()
    }

    /// Entries an operation should act on: the marked entries, or if none are
    /// marked, the entry under the cursor. The `..` entry is never included.
    pub fn targets(&self) -> Vec<&Entry> {
        if self.marked.is_empty() {
            self.selected()
                .filter(|e| e.kind != EntryKind::Parent)
                .into_iter()
                .collect()
        } else {
            self.marked_entries().collect()
        }
    }

    /// Move the cursor to the entry with the given name, if it exists.
    pub fn select_name(&mut self, name: &str) {
        let index = self.selected_index();
        self.select_name_or(Some(name), index);
    }

    /// Re-read after the file system changed. If the current directory itself
    /// no longer exists, move up to the nearest existing ancestor.
    pub fn reload(&mut self) -> io::Result<()> {
        let err = match self.refresh() {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        let mut dir = self.cwd.clone();
        while !dir.is_dir() {
            if !dir.pop() {
                return Err(err);
            }
        }
        if dir == self.cwd {
            return Err(err);
        }
        self.change_dir(&dir, None)
    }

    pub fn toggle_hidden(&mut self) -> io::Result<()> {
        self.show_hidden = !self.show_hidden;
        if let Err(e) = self.refresh() {
            self.show_hidden = !self.show_hidden;
            return Err(e);
        }
        Ok(())
    }

    pub fn move_by(&mut self, delta: isize) {
        let index = self.selected_index().saturating_add_signed(delta);
        self.select_index(index);
    }

    pub fn page_down(&mut self) {
        self.move_by(self.page_size.max(1) as isize);
    }

    pub fn page_up(&mut self) {
        self.move_by(-(self.page_size.max(1) as isize));
    }

    pub fn home(&mut self) {
        self.select_index(0);
    }

    pub fn end(&mut self) {
        self.select_index(usize::MAX);
    }

    fn select_index(&mut self, index: usize) {
        if self.entries.is_empty() {
            self.state.select(None);
        } else {
            self.state.select(Some(index.min(self.entries.len() - 1)));
        }
    }

    fn select_name_or(&mut self, name: Option<&str>, fallback: usize) {
        let index = name
            .and_then(|n| self.entries.iter().position(|e| e.name == n))
            .unwrap_or(fallback);
        self.select_index(index);
    }
}

/// Read and sort a directory: `..` first, then directories, then other entries,
/// each group in natural order (case-insensitive, `img2` before `img10`).
fn read_entries(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|de| Entry::from_path(de.path()))
        .filter(|e| show_hidden || !e.is_hidden())
        .collect();

    entries.sort_by(|a, b| {
        b.is_dir()
            .cmp(&a.is_dir())
            .then_with(|| natural_cmp(&a.name, &b.name))
    });

    if let Some(parent) = dir.parent() {
        entries.insert(0, Entry::parent(parent));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, create_dir};

    fn names(panel: &Panel) -> Vec<&str> {
        panel.entries.iter().map(|e| e.name.as_str()).collect()
    }

    fn fixture() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        create_dir(p.join("beta")).unwrap();
        create_dir(p.join("Alpha")).unwrap();
        create_dir(p.join(".hidden_dir")).unwrap();
        File::create(p.join("zeta.txt")).unwrap();
        File::create(p.join("Apple.txt")).unwrap();
        File::create(p.join(".dotfile")).unwrap();
        tmp
    }

    #[test]
    fn sorts_parent_dirs_then_files() {
        let tmp = fixture();
        let panel = Panel::new(tmp.path()).unwrap();
        assert_eq!(
            names(&panel),
            ["..", "Alpha", "beta", "Apple.txt", "zeta.txt"]
        );
        assert_eq!(panel.selected_index(), 0);
    }

    #[test]
    fn numbers_sort_naturally() {
        let tmp = tempfile::tempdir().unwrap();
        for n in ["img10", "img2", "img1"] {
            File::create(tmp.path().join(n)).unwrap();
        }
        let panel = Panel::new(tmp.path()).unwrap();
        assert_eq!(names(&panel), ["..", "img1", "img2", "img10"]);
    }

    #[test]
    fn hidden_toggle() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.toggle_hidden().unwrap();
        assert_eq!(
            names(&panel),
            [
                "..",
                ".hidden_dir",
                "Alpha",
                "beta",
                ".dotfile",
                "Apple.txt",
                "zeta.txt"
            ]
        );
        panel.toggle_hidden().unwrap();
        assert_eq!(names(&panel).len(), 5);
    }

    #[test]
    fn enter_and_parent_reselects_origin() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.move_by(2); // "beta"
        assert_eq!(panel.selected().unwrap().name, "beta");
        panel.enter().unwrap();
        assert!(panel.cwd.ends_with("beta"));
        assert_eq!(names(&panel), [".."]);
        panel.enter().unwrap(); // ".." goes back up
        assert_eq!(panel.cwd, fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(panel.selected().unwrap().name, "beta");
    }

    #[test]
    fn entering_a_file_does_nothing() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.end();
        assert_eq!(panel.selected().unwrap().name, "zeta.txt");
        panel.enter().unwrap();
        assert_eq!(panel.cwd, fs::canonicalize(tmp.path()).unwrap());
    }

    #[test]
    fn movement_is_clamped() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.move_by(-5);
        assert_eq!(panel.selected_index(), 0);
        panel.move_by(100);
        assert_eq!(panel.selected_index(), 4);
        panel.page_size = 3;
        panel.page_up();
        assert_eq!(panel.selected_index(), 1);
    }

    #[test]
    fn failed_change_dir_keeps_state() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.move_by(1);
        let before = panel.cwd.clone();
        assert!(panel.change_dir(&tmp.path().join("missing"), None).is_err());
        assert!(
            panel
                .change_dir(&tmp.path().join("zeta.txt"), None)
                .is_err()
        );
        assert_eq!(panel.cwd, before);
        assert_eq!(panel.selected_index(), 1);
    }

    fn marked_names(panel: &Panel) -> Vec<&str> {
        panel.marked_entries().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn marking_toggles_and_advances() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.toggle_mark(); // ".." is not markable, but the cursor moves on
        assert_eq!(panel.marked_count(), 0);
        assert_eq!(panel.selected().unwrap().name, "Alpha");
        panel.toggle_mark(); // Alpha
        panel.move_by(1);
        panel.toggle_mark(); // Apple.txt
        assert_eq!(marked_names(&panel), ["Alpha", "Apple.txt"]);
        panel.home();
        panel.move_by(1);
        panel.toggle_mark(); // unmark Alpha
        assert_eq!(marked_names(&panel), ["Apple.txt"]);
        // Toggling the last entry keeps the cursor there.
        panel.end();
        panel.toggle_mark();
        assert_eq!(panel.selected().unwrap().name, "zeta.txt");
        assert_eq!(marked_names(&panel), ["Apple.txt", "zeta.txt"]);
    }

    #[test]
    fn marks_survive_refresh_but_not_dir_change() {
        let tmp = fixture();
        let mut panel = Panel::new(tmp.path()).unwrap();
        panel.toggle_hidden().unwrap();
        panel.move_by(1);
        panel.toggle_mark(); // .hidden_dir
        panel.toggle_mark(); // Alpha
        panel.refresh().unwrap();
        assert_eq!(marked_names(&panel), [".hidden_dir", "Alpha"]);
        panel.toggle_hidden().unwrap(); // hidden entries lose their marks
        assert_eq!(marked_names(&panel), ["Alpha"]);
        assert_eq!(panel.marked_count(), 1);
        panel.home();
        panel.move_by(1);
        panel.enter().unwrap();
        assert_eq!(panel.marked_count(), 0);
        panel.go_parent().unwrap();
        assert_eq!(panel.marked_count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_dir_keeps_state() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = fixture();
        let locked = tmp.path().join("beta");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let mut panel = Panel::new(tmp.path()).unwrap();
        // Root can read anything, so only assert when the read actually fails.
        if fs::read_dir(&locked).is_err() {
            panel.move_by(2);
            assert!(panel.enter().is_err());
            assert_eq!(panel.cwd, fs::canonicalize(tmp.path()).unwrap());
            assert_eq!(panel.selected().unwrap().name, "beta");
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
