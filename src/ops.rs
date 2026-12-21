//! File system operations.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// How a path is going to be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteKind {
    /// A file, symlink (the link itself, never its target) or other non-directory.
    File,
    /// An empty directory; deletion fails if it is no longer empty.
    EmptyDir,
    /// A non-empty directory, deleted recursively.
    Recursive,
}

#[derive(Debug, Clone)]
pub struct DeleteTarget {
    pub path: PathBuf,
    pub name: String,
    pub kind: DeleteKind,
}

impl DeleteTarget {
    /// Inspect `path` to decide how it would be deleted (symlinks are not followed).
    pub fn new(path: PathBuf, name: String) -> io::Result<Self> {
        let meta = fs::symlink_metadata(&path)?;
        let kind = if !meta.is_dir() {
            DeleteKind::File
        } else if is_empty_dir(&path) {
            DeleteKind::EmptyDir
        } else {
            DeleteKind::Recursive
        };
        Ok(Self { path, name, kind })
    }

    pub fn delete(&self) -> io::Result<()> {
        match self.kind {
            DeleteKind::File => fs::remove_file(&self.path),
            DeleteKind::EmptyDir => fs::remove_dir(&self.path),
            DeleteKind::Recursive => fs::remove_dir_all(&self.path),
        }
    }
}

/// True only if the directory can be read and has no entries. Unreadable
/// directories count as non-empty so that deleting them asks for confirmation.
fn is_empty_dir(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut it| it.next().is_none())
}

/// Delete all targets, continuing past failures.
/// Returns the number deleted and the failures as `name: error` strings.
pub fn delete_all(targets: &[DeleteTarget]) -> (usize, Vec<String>) {
    let mut deleted = 0;
    let mut errors = Vec::new();
    for t in targets {
        match t.delete() {
            Ok(()) => deleted += 1,
            Err(e) => errors.push(format!("{}: {e}", t.name)),
        }
    }
    (deleted, errors)
}

/// Rename (or move within the same file system) `from` to `to`.
/// Unlike a plain `fs::rename`, never replaces an existing file or directory.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "target already exists",
        ));
    }
    fs::rename(from, to)
}

/// Create a single new directory (the parent must exist).
pub fn mkdir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, create_dir};

    fn target(path: PathBuf) -> DeleteTarget {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        DeleteTarget::new(path, name).unwrap()
    }

    #[test]
    fn classifies_and_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        File::create(p.join("file")).unwrap();
        create_dir(p.join("empty")).unwrap();
        create_dir(p.join("full")).unwrap();
        File::create(p.join("full/inner")).unwrap();

        let targets: Vec<_> = ["file", "empty", "full"]
            .iter()
            .map(|n| target(p.join(n)))
            .collect();
        let kinds: Vec<_> = targets.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            [
                DeleteKind::File,
                DeleteKind::EmptyDir,
                DeleteKind::Recursive
            ]
        );

        let (deleted, errors) = delete_all(&targets);
        assert_eq!((deleted, errors.len()), (3, 0));
        assert_eq!(fs::read_dir(p).unwrap().count(), 0);
    }

    #[test]
    fn empty_dir_that_gained_content_is_not_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("d");
        create_dir(&dir).unwrap();
        let t = target(dir.clone());
        assert_eq!(t.kind, DeleteKind::EmptyDir);
        File::create(dir.join("new")).unwrap();
        let (deleted, errors) = delete_all(&[t]);
        assert_eq!((deleted, errors.len()), (0, 1));
        assert!(dir.join("new").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_dir_deletes_only_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("real");
        create_dir(&dir).unwrap();
        File::create(dir.join("keep")).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        let t = target(link.clone());
        assert_eq!(t.kind, DeleteKind::File);
        t.delete().unwrap();
        assert!(!link.exists());
        assert!(dir.join("keep").exists());
    }

    #[test]
    fn rename_never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("c"),
        );
        fs::write(&a, "A").unwrap();
        fs::write(&b, "B").unwrap();
        let err = rename(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&b).unwrap(), "B");
        rename(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&c).unwrap(), "A");
    }

    #[test]
    fn mkdir_fails_if_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("new");
        mkdir(&d).unwrap();
        assert!(d.is_dir());
        assert!(mkdir(&d).is_err());
    }
}
