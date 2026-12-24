//! The details (properties) view: what `:details` shows about entries.

use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local};

use crate::entry::format_size;

/// Shown for fields that don't apply (a directory's size, the dates of
/// several entries, …).
pub const NA: &str = "N/A";
/// Shown when a field applies but the system can't tell.
pub const UNAVAILABLE: &str = "unavailable";

/// The rows of the details view, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub rows: Vec<(&'static str, String)>,
}

impl Details {
    /// The value of the row called `label`, if there is one.
    #[cfg(test)]
    pub fn get(&self, label: &str) -> Option<&str> {
        self.rows
            .iter()
            .find(|(l, _)| *l == label)
            .map(|(_, v)| v.as_str())
    }
}

/// Details of `paths`, which are entries of the directory `dir`: one entry
/// gets all its properties, several get a summary with N/A for the rest.
pub fn of_paths(dir: &Path, paths: &[PathBuf]) -> Details {
    match paths {
        [path] => of_path(path),
        _ => of_many(dir, paths),
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn of_path(path: &Path) -> Details {
    let name = display_name(path);
    let location = path
        .parent()
        .map_or_else(|| NA.to_string(), |p| p.display().to_string());
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) => {
            return Details {
                title: name.clone(),
                rows: vec![
                    ("Name", name),
                    ("Location", location),
                    ("Error", e.to_string()),
                ],
            };
        }
    };
    let ft = meta.file_type();
    let is_dir = ft.is_dir();

    let link_target = if ft.is_symlink() {
        match fs::read_link(path) {
            Ok(target) => {
                let mut s = target.display().to_string();
                match fs::metadata(path) {
                    Ok(m) if m.is_dir() => s.push_str(" (directory)"),
                    Ok(_) => {}
                    Err(_) => s.push_str(" (broken)"),
                }
                s
            }
            Err(e) => format!("unreadable: {e}"),
        }
    } else {
        NA.to_string()
    };
    let contents = if is_dir {
        match fs::read_dir(path) {
            Ok(entries) => plural(entries.count(), "entry", "entries"),
            Err(e) => format!("unreadable: {e}"),
        }
    } else {
        NA.to_string()
    };
    let size = if is_dir {
        NA.to_string()
    } else {
        size_string(meta.len())
    };

    let shown_name = if is_dir { format!("{name}/") } else { name };
    let mut rows = vec![
        ("Name", shown_name.clone()),
        ("Location", location),
        ("Type", type_name(&meta).to_string()),
        ("Link target", link_target),
        ("Size", size),
        ("Contents", contents),
    ];
    rows.extend(unix_rows(&meta));
    rows.extend([
        ("Created", time_string(meta.created())),
        ("Modified", time_string(meta.modified())),
        ("Accessed", time_string(meta.accessed())),
        ("Changed", changed_string(&meta)),
    ]);
    rows.extend(inode_rows(&meta));
    Details {
        title: shown_name,
        rows,
    }
}

fn of_many(dir: &Path, paths: &[PathBuf]) -> Details {
    let (mut files, mut dirs, mut links, mut others) = (0, 0, 0, 0);
    let mut total = Some(0u64);
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() => {
                files += 1;
                total = total.map(|t| t + m.len());
            }
            Ok(m) if m.is_dir() => {
                dirs += 1;
                total = None;
            }
            Ok(m) if m.file_type().is_symlink() => {
                links += 1;
                total = None;
            }
            _ => {
                others += 1;
                total = None;
            }
        }
    }
    let mut parts = Vec::new();
    if files > 0 {
        parts.push(plural(files, "file", "files"));
    }
    if dirs > 0 {
        parts.push(plural(dirs, "dir", "dirs"));
    }
    if links > 0 {
        parts.push(plural(links, "link", "links"));
    }
    if others > 0 {
        parts.push(plural(others, "other", "others"));
    }
    let title = plural(paths.len(), "entry", "entries");
    let name = format!("{title} ({})", parts.join(", "));

    let mut rows = vec![
        ("Name", name),
        ("Location", dir.display().to_string()),
        ("Type", NA.to_string()),
        ("Link target", NA.to_string()),
        ("Size", total.map_or_else(|| NA.to_string(), size_string)),
        ("Contents", NA.to_string()),
    ];
    let na = |label| (label, NA.to_string());
    if cfg!(unix) {
        rows.extend([na("Permissions"), na("Owner"), na("Group")]);
    }
    rows.extend([na("Created"), na("Modified"), na("Accessed"), na("Changed")]);
    if cfg!(unix) {
        rows.extend([na("Inode"), na("Links")]);
    }
    Details { title, rows }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `1.5M (1 572 864 bytes)`, or `512 bytes` for small sizes.
fn size_string(size: u64) -> String {
    let digits = size.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(c);
    }
    let unit = if size == 1 { "byte" } else { "bytes" };
    if size < 1024 {
        format!("{grouped} {unit}")
    } else {
        format!("{} ({grouped} {unit})", format_size(size))
    }
}

fn time_string(time: io::Result<SystemTime>) -> String {
    match time {
        Ok(t) => format_time(t),
        Err(_) => UNAVAILABLE.to_string(),
    }
}

fn format_time(t: SystemTime) -> String {
    DateTime::<Local>::from(t)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

#[cfg(unix)]
fn type_name(meta: &Metadata) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    let ft = meta.file_type();
    if ft.is_symlink() {
        "Symbolic link"
    } else if ft.is_dir() {
        "Directory"
    } else if ft.is_file() {
        "File"
    } else if ft.is_fifo() {
        "Named pipe"
    } else if ft.is_socket() {
        "Socket"
    } else if ft.is_block_device() {
        "Block device"
    } else if ft.is_char_device() {
        "Character device"
    } else {
        "Other"
    }
}

#[cfg(not(unix))]
fn type_name(meta: &Metadata) -> &'static str {
    let ft = meta.file_type();
    if ft.is_symlink() {
        "Symbolic link"
    } else if ft.is_dir() {
        "Directory"
    } else if ft.is_file() {
        "File"
    } else {
        "Other"
    }
}

#[cfg(unix)]
fn unix_rows(meta: &Metadata) -> Vec<(&'static str, String)> {
    use std::os::unix::fs::MetadataExt;
    let mode = meta.mode();
    vec![
        (
            "Permissions",
            format!("{} ({:04o})", permissions_string(mode), mode & 0o7777),
        ),
        ("Owner", user_name(meta.uid())),
        ("Group", group_name(meta.gid())),
    ]
}

#[cfg(not(unix))]
fn unix_rows(meta: &Metadata) -> Vec<(&'static str, String)> {
    let rights = if meta.permissions().readonly() {
        "read-only"
    } else {
        "read-write"
    };
    vec![("Permissions", rights.to_string())]
}

#[cfg(unix)]
fn changed_string(meta: &Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    let Ok(secs) = u64::try_from(meta.ctime()) else {
        return UNAVAILABLE.to_string();
    };
    let t = SystemTime::UNIX_EPOCH
        + std::time::Duration::new(secs, meta.ctime_nsec().clamp(0, 999_999_999) as u32);
    format_time(t)
}

#[cfg(not(unix))]
fn changed_string(_meta: &Metadata) -> String {
    UNAVAILABLE.to_string()
}

#[cfg(unix)]
fn inode_rows(meta: &Metadata) -> Vec<(&'static str, String)> {
    use std::os::unix::fs::MetadataExt;
    vec![
        ("Inode", meta.ino().to_string()),
        ("Links", meta.nlink().to_string()),
    ]
}

#[cfg(not(unix))]
fn inode_rows(_meta: &Metadata) -> Vec<(&'static str, String)> {
    Vec::new()
}

/// `ls -l` style permissions, e.g. `drwxr-xr-x`, with setuid, setgid and
/// sticky bits shown as `s`/`S` and `t`/`T`.
#[cfg(unix)]
pub fn permissions_string(mode: u32) -> String {
    let kind = match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        0o010000 => 'p',
        0o140000 => 's',
        0o060000 => 'b',
        0o020000 => 'c',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    // (read bit, write bit, exec bit, special bit, special char)
    let triples = [
        (0o400, 0o200, 0o100, 0o4000, 's'),
        (0o040, 0o020, 0o010, 0o2000, 's'),
        (0o004, 0o002, 0o001, 0o1000, 't'),
    ];
    for (r, w, x, special, c) in triples {
        s.push(if mode & r != 0 { 'r' } else { '-' });
        s.push(if mode & w != 0 { 'w' } else { '-' });
        s.push(match (mode & x != 0, mode & special != 0) {
            (true, true) => c,
            (false, true) => c.to_ascii_uppercase(),
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    s
}

/// The user name for `uid`, or the number if there is none.
#[cfg(unix)]
fn user_name(uid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: all pointers are valid for the call, and `buf` outlives the
    // use of `pwd.pw_name`, which points into it.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc == 0 && !result.is_null() && !pwd.pw_name.is_null() {
        let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
        format!("{} ({uid})", name.to_string_lossy())
    } else {
        uid.to_string()
    }
}

/// The group name for `gid`, or the number if there is none.
#[cfg(unix)]
fn group_name(gid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::group = std::ptr::null_mut();
    // SAFETY: as in `user_name`.
    let rc = unsafe { libc::getgrgid_r(gid, &mut grp, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc == 0 && !result.is_null() && !grp.gr_name.is_null() {
        let name = unsafe { std::ffi::CStr::from_ptr(grp.gr_name) };
        format!("{} ({gid})", name.to_string_lossy())
    } else {
        gid.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_string(0), "0 bytes");
        assert_eq!(size_string(1), "1 byte");
        assert_eq!(size_string(1023), "1 023 bytes");
        assert_eq!(size_string(1_572_864), "1.5M (1 572 864 bytes)");
    }

    #[cfg(unix)]
    #[test]
    fn permission_strings() {
        assert_eq!(permissions_string(0o100644), "-rw-r--r--");
        assert_eq!(permissions_string(0o040755), "drwxr-xr-x");
        assert_eq!(permissions_string(0o104755), "-rwsr-xr-x");
        assert_eq!(permissions_string(0o102644), "-rw-r-Sr--");
        assert_eq!(permissions_string(0o041777), "drwxrwxrwt");
        assert_eq!(permissions_string(0o041776), "drwxrwxrwT");
        assert_eq!(permissions_string(0o120777), "lrwxrwxrwx");
    }

    #[test]
    fn a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("f.txt");
        fs::write(&path, vec![0u8; 2048]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        }
        let d = of_paths(tmp.path(), std::slice::from_ref(&path));
        assert_eq!(d.title, "f.txt");
        assert_eq!(d.get("Name"), Some("f.txt"));
        assert_eq!(d.get("Location"), Some(tmp.path().to_str().unwrap()));
        assert_eq!(d.get("Type"), Some("File"));
        assert_eq!(d.get("Size"), Some("2.0K (2 048 bytes)"));
        assert_eq!(d.get("Contents"), Some(NA));
        assert_eq!(d.get("Link target"), Some(NA));
        #[cfg(unix)]
        assert_eq!(d.get("Permissions"), Some("-rw-r----- (0640)"));
        let modified = format_time(fs::metadata(&path).unwrap().modified().unwrap());
        assert_eq!(d.get("Modified"), Some(modified.as_str()));
        assert_ne!(d.get("Created"), Some(NA));
    }

    #[test]
    fn a_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sub");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a"), "").unwrap();
        fs::write(dir.join("b"), "").unwrap();
        let d = of_paths(tmp.path(), std::slice::from_ref(&dir));
        assert_eq!(d.title, "sub/");
        assert_eq!(d.get("Type"), Some("Directory"));
        assert_eq!(d.get("Size"), Some(NA));
        assert_eq!(d.get("Contents"), Some("2 entries"));
        #[cfg(unix)]
        assert!(d.get("Permissions").unwrap().starts_with('d'));
    }

    #[test]
    fn several_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("c"),
        );
        fs::write(&a, "12").unwrap();
        fs::write(&b, "345").unwrap();
        fs::create_dir(&c).unwrap();

        let d = of_paths(tmp.path(), &[a.clone(), b.clone(), c]);
        assert_eq!(d.title, "3 entries");
        assert_eq!(d.get("Name"), Some("3 entries (2 files, 1 dir)"));
        assert_eq!(d.get("Size"), Some(NA));
        for label in ["Type", "Created", "Modified", "Accessed", "Changed"] {
            assert_eq!(d.get(label), Some(NA), "{label}");
        }

        let d = of_paths(tmp.path(), &[a, b]);
        assert_eq!(d.get("Name"), Some("2 entries (2 files)"));
        assert_eq!(d.get("Size"), Some("5 bytes"));
    }

    #[test]
    fn missing_entries_show_the_error() {
        let tmp = tempfile::tempdir().unwrap();
        let d = of_paths(tmp.path(), &[tmp.path().join("gone")]);
        assert!(d.get("Error").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("dir")).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink("dir", &link).unwrap();
        let broken = tmp.path().join("broken");
        std::os::unix::fs::symlink("nowhere", &broken).unwrap();

        let d = of_paths(tmp.path(), std::slice::from_ref(&link));
        assert_eq!(d.get("Type"), Some("Symbolic link"));
        assert_eq!(d.get("Link target"), Some("dir (directory)"));
        let d = of_paths(tmp.path(), std::slice::from_ref(&broken));
        assert_eq!(d.get("Link target"), Some("nowhere (broken)"));
        assert!(d.get("Permissions").unwrap().starts_with('l'));
    }
}
