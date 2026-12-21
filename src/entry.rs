use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What kind of file system object an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// The `..` pseudo entry pointing to the parent directory.
    Parent,
    Dir,
    File,
    /// A symbolic link; `to_dir` tells whether it resolves to a directory.
    Symlink {
        to_dir: bool,
    },
    Other,
}

/// One row in a panel listing.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Entry {
    /// Build an entry from a path, without following symlinks for the entry itself.
    pub fn from_path(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());

        let (kind, size, modified) = match fs::symlink_metadata(&path) {
            Ok(meta) => {
                let ft = meta.file_type();
                let kind = if ft.is_symlink() {
                    EntryKind::Symlink {
                        to_dir: fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false),
                    }
                } else if ft.is_dir() {
                    EntryKind::Dir
                } else if ft.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                };
                (kind, meta.len(), meta.modified().ok())
            }
            Err(_) => (EntryKind::Other, 0, None),
        };

        Self {
            name,
            path,
            kind,
            size,
            modified,
        }
    }

    /// The `..` entry for the given parent directory.
    pub fn parent(parent: &Path) -> Self {
        Self {
            name: "..".to_string(),
            path: parent.to_path_buf(),
            kind: EntryKind::Parent,
            size: 0,
            modified: fs::metadata(parent).and_then(|m| m.modified()).ok(),
        }
    }

    /// True if the entry can be entered as a directory (incl. symlinks to directories).
    pub fn is_dir(&self) -> bool {
        matches!(
            self.kind,
            EntryKind::Parent | EntryKind::Dir | EntryKind::Symlink { to_dir: true }
        )
    }

    pub fn is_hidden(&self) -> bool {
        self.kind != EntryKind::Parent && self.name.starts_with('.')
    }
}

/// Human readable size, e.g. `512`, `1.5K`, `23M`.
pub fn format_size(size: u64) -> String {
    const UNITS: [&str; 6] = ["K", "M", "G", "T", "P", "E"];
    if size < 1024 {
        return size.to_string();
    }
    let mut value = size as f64;
    let mut unit = "";
    for u in UNITS {
        value /= 1024.0;
        unit = u;
        if value < 1024.0 {
            break;
        }
    }
    if value < 10.0 {
        format!("{value:.1}{unit}")
    } else {
        format!("{value:.0}{unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0");
        assert_eq!(format_size(1023), "1023");
        assert_eq!(format_size(1536), "1.5K");
        assert_eq!(format_size(20 * 1024 * 1024), "20M");
    }
}
