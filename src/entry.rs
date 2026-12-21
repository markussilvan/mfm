use std::cmp::Ordering;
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

/// "Natural" name order: runs of digits compare by numeric value
/// (`img2` < `img10`), everything else case-insensitively. Ties are broken
/// by plain byte order so the result is a total order.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let n = take_digits(&mut x);
                let m = take_digits(&mut y);
                let (nt, mt) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let ord = nt.len().cmp(&mt.len()).then_with(|| nt.cmp(mt));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                let ord = c.to_lowercase().cmp(d.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut s = String::new();
    while let Some(c) = it.next_if(char::is_ascii_digit) {
        s.push(c);
    }
    s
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
    fn natural_order() {
        let mut names = vec![
            "img10.jpg",
            "img2.jpg",
            "Img1.jpg",
            "img02.jpg",
            "b",
            "A",
            "img",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            [
                "A",
                "b",
                "img",
                "Img1.jpg",
                "img02.jpg",
                "img2.jpg",
                "img10.jpg"
            ]
        );
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
        assert_eq!(
            natural_cmp("a99999999999999999999999", "a100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0");
        assert_eq!(format_size(1023), "1023");
        assert_eq!(format_size(1536), "1.5K");
        assert_eq!(format_size(20 * 1024 * 1024), "20M");
    }
}
