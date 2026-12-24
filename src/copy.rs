//! Copy engine: scan sources into a list of items, detect conflicts, then copy
//! with progress reporting and cancellation. No TUI code here.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Dir,
    File,
    Symlink,
}

#[derive(Debug, Clone)]
pub struct CopyItem {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: ItemKind,
    pub size: u64,
}

#[derive(Debug, Default)]
pub struct CopyPlan {
    /// Directories come before their contents.
    pub items: Vec<CopyItem>,
    pub total_files: usize,
    pub total_bytes: u64,
    /// Destinations that already exist and could be overwritten.
    pub conflicts: Vec<PathBuf>,
    /// Problems found while scanning (type mismatches, unreadable or special
    /// files); those entries are left out of `items` and reported at the end.
    pub problems: Vec<String>,
}

/// What to do with destinations that already exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Overwrite,
    Skip,
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Name of the file being copied.
    pub current: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub files: usize,
    pub bytes: u64,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub cancelled: bool,
    /// Sources of the files and symlinks that were copied (used by moves to
    /// delete exactly what made it to the target).
    pub copied: Vec<PathBuf>,
}

/// Refuse copies into the source directory itself, or of a directory into
/// itself or one of its subdirectories.
pub fn check_sources(sources: &[PathBuf], target_dir: &Path) -> Result<(), String> {
    let target =
        fs::canonicalize(target_dir).map_err(|e| format!("{}: {e}", target_dir.display()))?;
    if !target.is_dir() {
        return Err(format!("{} is not a directory", target_dir.display()));
    }
    for src in sources {
        let name = display_name(src);
        let parent = src
            .parent()
            .and_then(|p| fs::canonicalize(p).ok())
            .unwrap_or_default();
        if parent == target {
            return Err("Source and target are the same directory".into());
        }
        let is_dir = fs::symlink_metadata(src).is_ok_and(|m| m.is_dir());
        if is_dir
            && let Ok(src) = fs::canonicalize(src)
            && target.starts_with(&src)
        {
            return Err(format!("Cannot copy {name} into itself"));
        }
    }
    Ok(())
}

/// For `:cp NEWNAME`: refuse copying `src` onto itself or a directory into
/// itself, and check that the new name's directory exists.
pub fn check_copy_to(src: &Path, dst: &Path) -> Result<(), String> {
    let name = display_name(src);
    let parent = dst.parent().unwrap_or(Path::new("/"));
    let parent = fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if !parent.is_dir() {
        return Err(format!("{} is not a directory", parent.display()));
    }
    let dst = match dst.file_name() {
        Some(file) => parent.join(file),
        None => return Err(format!("{}: no file name", dst.display())),
    };
    let src_parent = src
        .parent()
        .and_then(|p| fs::canonicalize(p).ok())
        .unwrap_or_default();
    if src.file_name().map(|n| src_parent.join(n)).as_ref() == Some(&dst) {
        return Err(format!("Cannot copy {name} onto itself"));
    }
    let is_dir = fs::symlink_metadata(src).is_ok_and(|m| m.is_dir());
    if is_dir
        && let Ok(src) = fs::canonicalize(src)
        && dst.starts_with(&src)
    {
        return Err(format!("Cannot copy {name} into itself"));
    }
    Ok(())
}

/// Plan the copy of `src` (without following symlinks) to the path `dst`.
pub fn scan_to(src: &Path, dst: &Path) -> CopyPlan {
    let mut plan = CopyPlan::default();
    scan_one(&mut plan, src, dst);
    plan
}

/// Walk the sources (without following symlinks) and plan the copy into `target_dir`.
pub fn scan(sources: &[PathBuf], target_dir: &Path) -> CopyPlan {
    let mut plan = CopyPlan::default();
    for src in sources {
        let Some(name) = src.file_name() else {
            plan.problems
                .push(format!("{}: no file name", src.display()));
            continue;
        };
        scan_one(&mut plan, src, &target_dir.join(name));
    }
    plan
}

fn scan_one(plan: &mut CopyPlan, src: &Path, dst: &Path) {
    let meta = match fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) => return plan.problems.push(format!("{}: {e}", display_name(src))),
    };
    let existing = fs::symlink_metadata(dst).ok();
    let ft = meta.file_type();
    let kind = if ft.is_dir() {
        ItemKind::Dir
    } else if ft.is_file() {
        ItemKind::File
    } else if ft.is_symlink() {
        ItemKind::Symlink
    } else {
        return plan
            .problems
            .push(format!("{}: special file, not copied", display_name(src)));
    };

    match (kind, existing.map(|m| m.is_dir())) {
        (ItemKind::Dir, Some(false)) => {
            return plan.problems.push(format!(
                "{}: a file with that name exists in the target",
                display_name(src)
            ));
        }
        (ItemKind::Dir, _) => {}
        (_, Some(true)) => {
            return plan.problems.push(format!(
                "{}: a directory with that name exists in the target",
                display_name(src)
            ));
        }
        (_, Some(false)) => plan.conflicts.push(dst.to_path_buf()),
        (_, None) => {}
    }

    let size = if kind == ItemKind::File {
        meta.len()
    } else {
        0
    };
    plan.items.push(CopyItem {
        src: src.to_path_buf(),
        dst: dst.to_path_buf(),
        kind,
        size,
    });
    if kind != ItemKind::Dir {
        plan.total_files += 1;
        plan.total_bytes += size;
        return;
    }

    let mut children: Vec<PathBuf> = match fs::read_dir(src) {
        Ok(rd) => rd.filter_map(Result::ok).map(|e| e.path()).collect(),
        Err(e) => return plan.problems.push(format!("{}: {e}", display_name(src))),
    };
    children.sort();
    for child in children {
        let name = child.file_name().expect("read_dir entries have names");
        scan_one(plan, &child, &dst.join(name));
    }
}

/// Copy everything in `plan`. Keeps going past errors; stops when `cancel` is
/// set. Files are written to a temporary name and renamed into place.
pub fn execute(
    plan: &CopyPlan,
    policy: Policy,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&Progress),
) -> Report {
    let mut report = Report {
        errors: plan.problems.clone(),
        ..Report::default()
    };
    let conflicts: HashSet<&Path> = plan.conflicts.iter().map(PathBuf::as_path).collect();
    let mut state = Progress {
        files_total: plan.total_files,
        bytes_total: plan.total_bytes,
        ..Progress::default()
    };
    // Directories that could not be created; their contents are skipped.
    let mut failed_dirs: Vec<&Path> = Vec::new();
    // Directories whose permissions and mtime are applied at the end, so a
    // read-only source directory does not block copying into it.
    let mut created_dirs: Vec<&CopyItem> = Vec::new();

    for (n, item) in plan.items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        if failed_dirs.iter().any(|d| item.dst.starts_with(d)) {
            continue;
        }
        let conflict = conflicts.contains(item.dst.as_path());
        if conflict && policy == Policy::Skip {
            report.skipped += 1;
            continue;
        }
        state.current = display_name(&item.src);
        progress(&state);

        let result = match item.kind {
            ItemKind::Dir => match fs::symlink_metadata(&item.dst) {
                Ok(_) => Ok(()), // merge into the existing directory
                Err(_) => fs::create_dir(&item.dst).map(|()| created_dirs.push(item)),
            },
            _ if !conflict && fs::symlink_metadata(&item.dst).is_ok() => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "appeared in the target during the copy",
            )),
            ItemKind::File => copy_file(item, &temp_path(&item.dst, n), cancel, |bytes| {
                state.bytes_done += bytes;
                progress(&state);
            }),
            ItemKind::Symlink => copy_symlink(item, &temp_path(&item.dst, n)),
        };
        match result {
            Ok(()) => {
                if item.kind != ItemKind::Dir {
                    report.files += 1;
                    report.bytes += item.size;
                    report.copied.push(item.src.clone());
                    state.files_done += 1;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                report.cancelled = true;
                break;
            }
            Err(e) => {
                if item.kind == ItemKind::Dir {
                    failed_dirs.push(&item.dst);
                }
                report
                    .errors
                    .push(format!("{}: {e}", display_name(&item.src)));
            }
        }
    }

    for item in created_dirs.iter().rev() {
        if let Ok(meta) = fs::metadata(&item.src) {
            let _ = fs::set_permissions(&item.dst, meta.permissions());
            if let (Ok(mtime), Ok(dir)) = (meta.modified(), File::open(&item.dst)) {
                let _ = dir.set_modified(mtime);
            }
        }
    }
    state.current.clear();
    progress(&state);
    report
}

/// Move `sources` into `target_dir`. Each source is renamed when possible
/// (instant on the same file system). If the destination already exists (a
/// directory to merge into) or is on another file system, its files are
/// copied and the copied originals deleted; skipped or failed files stay.
pub fn move_all(
    sources: &[PathBuf],
    target_dir: &Path,
    plan: &CopyPlan,
    policy: Policy,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&Progress),
) -> Report {
    let mut report = Report {
        errors: plan.problems.clone(),
        ..Report::default()
    };
    let mut state = Progress {
        files_total: plan.total_files,
        bytes_total: plan.total_bytes,
        ..Progress::default()
    };
    for src in sources {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        // Problems found while scanning (e.g. type mismatches) leave no items.
        let items: Vec<CopyItem> = plan
            .items
            .iter()
            .filter(|i| i.src.starts_with(src))
            .cloned()
            .collect();
        let Some(name) = src.file_name() else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        let files = items.iter().filter(|i| i.kind != ItemKind::Dir).count();
        let bytes: u64 = items.iter().map(|i| i.size).sum();

        let dst = target_dir.join(name);
        if fs::symlink_metadata(&dst).is_err() {
            state.current = display_name(src);
            progress(&state);
            match fs::rename(src, &dst) {
                Ok(()) => {
                    report.files += files;
                    report.bytes += bytes;
                    state.files_done += files;
                    state.bytes_done += bytes;
                    progress(&state);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {} // copy instead
                Err(e) => {
                    report.errors.push(format!("{}: {e}", display_name(src)));
                    continue;
                }
            }
        }

        let sub = CopyPlan {
            total_files: files,
            total_bytes: bytes,
            conflicts: plan.conflicts.clone(),
            problems: Vec::new(),
            items,
        };
        let base = state.clone();
        let r = execute(&sub, policy, cancel, |p| {
            let mut s = base.clone();
            s.files_done += p.files_done;
            s.bytes_done += p.bytes_done;
            s.current.clone_from(&p.current);
            progress(&s);
        });
        state.files_done += r.files;
        state.bytes_done += r.bytes;
        for path in &r.copied {
            if let Err(e) = fs::remove_file(path) {
                report.errors.push(format!("{}: {e}", display_name(path)));
            }
        }
        // Remove source directories that are now empty (deepest first).
        for item in sub.items.iter().rev().filter(|i| i.kind == ItemKind::Dir) {
            let _ = fs::remove_dir(&item.src);
        }
        report.files += r.files;
        report.bytes += r.bytes;
        report.skipped += r.skipped;
        report.errors.extend(r.errors);
        if r.cancelled {
            report.cancelled = true;
            break;
        }
    }
    report
}

/// Copy one file into `tmp` in chunks, then rename it over `item.dst`.
/// Returns `ErrorKind::Interrupted` if cancelled; `tmp` is always cleaned up.
fn copy_file(
    item: &CopyItem,
    tmp: &Path,
    cancel: &AtomicBool,
    mut on_chunk: impl FnMut(u64),
) -> io::Result<()> {
    let result = (|| {
        let mut src = File::open(&item.src)?;
        let meta = src.metadata()?;
        let mut out = File::options().write(true).create_new(true).open(tmp)?;
        let mut buf = vec![0; CHUNK];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            on_chunk(n as u64);
        }
        out.set_permissions(meta.permissions())?;
        if let Ok(mtime) = meta.modified() {
            out.set_modified(mtime)?;
        }
        drop(out);
        fs::rename(tmp, &item.dst)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn copy_symlink(item: &CopyItem, tmp: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let target = fs::read_link(&item.src)?;
        std::os::unix::fs::symlink(target, tmp)?;
        fs::rename(tmp, &item.dst).inspect_err(|_| {
            let _ = fs::remove_file(tmp);
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (item, tmp);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "copying symlinks is not supported on this platform",
        ))
    }
}

fn temp_path(dst: &Path, n: usize) -> PathBuf {
    let name = format!(".mfm-copy-{}-{n}", std::process::id());
    dst.parent()
        .map_or_else(|| PathBuf::from(&name), |p| p.join(&name))
}

fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn run(sources: &[PathBuf], target: &Path, policy: Policy) -> (CopyPlan, Report) {
        let plan = scan(sources, target);
        let report = execute(&plan, policy, &AtomicBool::new(false), |_| {});
        (plan, report)
    }

    fn no_temp_files(dir: &Path) -> bool {
        walk(dir)
            .iter()
            .all(|p| !display_name(p).starts_with(".mfm-copy-"))
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() && !p.is_symlink() {
                out.extend(walk(&p));
            }
            out.push(p);
        }
        out
    }

    /// src/{a.txt, tree/{b.txt, sub/c.txt}} and an empty dst/.
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(src.join("tree/sub")).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("a.txt"), "A").unwrap();
        fs::write(src.join("tree/b.txt"), "B").unwrap();
        fs::write(src.join("tree/sub/c.txt"), "C".repeat(3 * CHUNK + 7)).unwrap();
        (tmp, src, dst)
    }

    #[test]
    fn copies_files_and_trees_keeping_metadata() {
        let (_tmp, src, dst) = fixture();
        let old = SystemTime::now() - Duration::from_secs(86_400 * 30);
        File::options()
            .write(true)
            .open(src.join("a.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(src.join("a.txt"), fs::Permissions::from_mode(0o751)).unwrap();
        }

        let (plan, report) = run(&[src.join("a.txt"), src.join("tree")], &dst, Policy::Skip);
        assert_eq!((plan.total_files, plan.conflicts.len()), (3, 0));
        assert!(report.errors.is_empty() && !report.cancelled);
        assert_eq!(report.files, 3);
        assert_eq!(report.bytes, plan.total_bytes);
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(dst.join("tree/b.txt")).unwrap(), "B");
        assert_eq!(
            fs::metadata(dst.join("tree/sub/c.txt")).unwrap().len(),
            3 * CHUNK as u64 + 7
        );
        let meta = fs::metadata(dst.join("a.txt")).unwrap();
        assert_eq!(meta.modified().unwrap(), old);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(meta.permissions().mode() & 0o777, 0o751);
        }
        assert!(no_temp_files(&dst));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_copied_as_links() {
        let (_tmp, src, dst) = fixture();
        std::os::unix::fs::symlink("tree/b.txt", src.join("link")).unwrap();
        std::os::unix::fs::symlink("/nonexistent", src.join("dangling")).unwrap();
        let (_, report) = run(
            &[src.join("link"), src.join("dangling")],
            &dst,
            Policy::Skip,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            fs::read_link(dst.join("link")).unwrap(),
            Path::new("tree/b.txt")
        );
        assert_eq!(
            fs::read_link(dst.join("dangling")).unwrap(),
            Path::new("/nonexistent")
        );
    }

    #[test]
    fn conflicts_overwrite_or_skip_and_dirs_merge() {
        let (_tmp, src, dst) = fixture();
        fs::create_dir_all(dst.join("tree")).unwrap();
        fs::write(dst.join("tree/b.txt"), "old").unwrap();
        fs::write(dst.join("tree/keep.txt"), "keep").unwrap();
        fs::write(dst.join("a.txt"), "old").unwrap();
        let sources = [src.join("a.txt"), src.join("tree")];

        let (plan, report) = run(&sources, &dst, Policy::Skip);
        assert_eq!(plan.conflicts.len(), 2);
        assert_eq!((report.files, report.skipped), (1, 2)); // only sub/c.txt
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(dst.join("tree/b.txt")).unwrap(), "old");
        assert!(dst.join("tree/sub/c.txt").exists());

        let (_, report) = run(&sources, &dst, Policy::Overwrite);
        assert_eq!((report.files, report.skipped), (3, 0));
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(dst.join("tree/b.txt")).unwrap(), "B");
        assert_eq!(
            fs::read_to_string(dst.join("tree/keep.txt")).unwrap(),
            "keep"
        );
        assert!(no_temp_files(&dst));
    }

    #[test]
    fn type_mismatches_are_reported_not_copied() {
        let (_tmp, src, dst) = fixture();
        fs::create_dir(dst.join("a.txt")).unwrap(); // dir where a file goes
        fs::write(dst.join("tree"), "file").unwrap(); // file where a dir goes
        let (plan, report) = run(
            &[src.join("a.txt"), src.join("tree")],
            &dst,
            Policy::Overwrite,
        );
        assert!(plan.items.is_empty() && plan.conflicts.is_empty());
        assert_eq!(report.errors.len(), 2);
        assert!(dst.join("a.txt").is_dir());
        assert_eq!(fs::read_to_string(dst.join("tree")).unwrap(), "file");
    }

    #[test]
    fn cancelling_leaves_no_partial_files() {
        let (_tmp, src, dst) = fixture();
        let plan = scan(&[src.join("tree")], &dst);
        let cancel = AtomicBool::new(false);
        let mut seen_bytes = 0;
        let report = execute(&plan, Policy::Skip, &cancel, |p| {
            // Cancel in the middle of the big file.
            if p.bytes_done > CHUNK as u64 {
                cancel.store(true, Ordering::Relaxed);
            }
            seen_bytes = p.bytes_done;
        });
        assert!(report.cancelled);
        assert!(seen_bytes > CHUNK as u64);
        assert!(!dst.join("tree/sub/c.txt").exists());
        assert!(no_temp_files(&dst));

        let report = execute(&plan, Policy::Skip, &AtomicBool::new(true), |_| {});
        assert!(report.cancelled && report.files == 0);
    }

    fn run_move(sources: &[PathBuf], target: &Path, policy: Policy) -> Report {
        let plan = scan(sources, target);
        move_all(
            sources,
            target,
            &plan,
            policy,
            &AtomicBool::new(false),
            |_| {},
        )
    }

    #[test]
    fn move_renames_and_merges() {
        let (_tmp, src, dst) = fixture();
        let report = run_move(&[src.join("a.txt"), src.join("tree")], &dst, Policy::Skip);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.files, 3);
        assert!(!src.join("a.txt").exists() && !src.join("tree").exists());
        assert_eq!(fs::read_to_string(dst.join("tree/b.txt")).unwrap(), "B");

        // Moving into an existing directory merges; skipped files stay behind.
        fs::create_dir_all(src.join("tree/sub")).unwrap();
        fs::write(src.join("tree/b.txt"), "B2").unwrap();
        fs::write(src.join("tree/new.txt"), "N").unwrap();
        fs::write(src.join("tree/sub/c.txt"), "C2").unwrap();
        let report = run_move(&[src.join("tree")], &dst, Policy::Skip);
        assert_eq!((report.files, report.skipped), (1, 2));
        assert_eq!(fs::read_to_string(dst.join("tree/new.txt")).unwrap(), "N");
        assert_eq!(fs::read_to_string(dst.join("tree/b.txt")).unwrap(), "B");
        assert!(!src.join("tree/new.txt").exists());
        assert!(src.join("tree/b.txt").exists() && src.join("tree/sub/c.txt").exists());

        let report = run_move(&[src.join("tree")], &dst, Policy::Overwrite);
        assert_eq!((report.files, report.skipped), (2, 0));
        assert_eq!(fs::read_to_string(dst.join("tree/b.txt")).unwrap(), "B2");
        assert!(!src.join("tree").exists()); // emptied directories are removed
        assert!(no_temp_files(&dst));
    }

    #[test]
    fn refuses_same_dir_and_copy_into_itself() {
        let (_tmp, src, dst) = fixture();
        assert!(check_sources(&[src.join("a.txt")], &dst).is_ok());
        let err = check_sources(&[src.join("a.txt")], &src).unwrap_err();
        assert!(err.contains("same directory"), "{err}");
        let err = check_sources(&[src.join("tree")], &src.join("tree/sub")).unwrap_err();
        assert!(err.contains("into itself"), "{err}");
        assert!(check_sources(&[src.join("a.txt")], &src.join("missing")).is_err());
        assert!(check_sources(&[src.join("tree")], &src.join("a.txt")).is_err());
    }
}
