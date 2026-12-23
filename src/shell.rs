//! Shell commands run with `:!cmd`, Vim-style.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus};

/// Quote `name` for a POSIX shell: wrap it in single quotes, with each `'`
/// written as `'\''`.
pub fn quote(name: &str) -> String {
    format!("'{}'", name.replace('\'', r"'\''"))
}

/// Expand placeholders in a shell command: `%` becomes `names`, each quoted
/// and separated by spaces; `%%` and `\%` become a literal `%`.
pub fn expand(cmd: &str, names: &[String]) -> Result<String, String> {
    let mut out = String::with_capacity(cmd.len());
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' | '%' if chars.peek() == Some(&'%') => {
                chars.next();
                out.push('%');
            }
            '%' => {
                if names.is_empty() {
                    return Err("% needs a marked or selected entry".into());
                }
                let quoted: Vec<String> = names.iter().map(|n| quote(n)).collect();
                out.push_str(&quoted.join(" "));
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// The user's shell, `$SHELL`, or `/bin/sh` if it isn't set.
pub fn shell_program() -> OsString {
    std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into())
}

/// `$SHELL -c cmd` in `dir`, with `MFM_DIR` and `MFM_OTHER_DIR` set. On unix
/// the child gets the default SIGINT/SIGQUIT handling back, since mfm ignores
/// them while it waits.
pub fn command(cmd: &str, dir: &Path, other_dir: &Path) -> Command {
    let mut command = Command::new(shell_program());
    command
        .arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .env("MFM_DIR", dir)
        .env("MFM_OTHER_DIR", other_dir);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: signal() is async-signal-safe, so it may run between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                Ok(())
            });
        }
    }
    command
}

/// Run `cmd` on the terminal and wait for it. Ctrl-C and Ctrl-\ go to the
/// command only: mfm ignores them until it finishes.
pub fn run_interactive(cmd: &str, dir: &Path, other_dir: &Path) -> io::Result<ExitStatus> {
    #[cfg(unix)]
    // SAFETY: changing signal dispositions; the old ones are restored below.
    let old = unsafe {
        (
            libc::signal(libc::SIGINT, libc::SIG_IGN),
            libc::signal(libc::SIGQUIT, libc::SIG_IGN),
        )
    };
    let status = command(cmd, dir, other_dir).status();
    #[cfg(unix)]
    // SAFETY: restoring the dispositions saved above.
    unsafe {
        libc::signal(libc::SIGINT, old.0);
        libc::signal(libc::SIGQUIT, old.1);
    }
    status
}

/// Describe an unsuccessful exit, e.g. "shell returned 1"; `None` on success.
pub fn describe_failure(status: ExitStatus) -> Option<String> {
    if status.success() {
        return None;
    }
    if let Some(code) = status.code() {
        return Some(format!("shell returned {code}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Some(format!("shell killed by signal {signal}"));
        }
    }
    Some("shell failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn expanding_placeholders() {
        let n = names(&["a b", "c"]);
        assert_eq!(expand("du -sh %", &n).unwrap(), "du -sh 'a b' 'c'");
        assert_eq!(expand("date +%%Y", &[]).unwrap(), "date +%Y");
        assert_eq!(expand(r"echo \% %", &n).unwrap(), "echo % 'a b' 'c'");
        assert_eq!(expand(r"ls -l a\b", &[]).unwrap(), r"ls -l a\b");
        assert!(expand("ls %", &[]).is_err());
    }

    #[test]
    fn command_runs_in_dir_with_env() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let cmd = expand(
            r#"pwd; echo "$MFM_OTHER_DIR"; printf '%%s\n' %"#,
            &names(&["a b", "it's"]),
        )
        .unwrap();
        let out = command(&cmd, dir.path(), other.path()).output().unwrap();
        assert!(out.status.success());
        let stdout = String::from_utf8(out.stdout).unwrap();
        let lines: Vec<&str> = stdout.lines().collect();
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap();
        assert_eq!(canon(Path::new(lines[0])), canon(dir.path()));
        assert_eq!(lines[1], other.path().to_str().unwrap());
        assert_eq!(&lines[2..], ["a b", "it's"]);
    }

    #[test]
    fn describing_failures() {
        let dir = tempfile::tempdir().unwrap();
        let status = |cmd| command(cmd, dir.path(), dir.path()).status().unwrap();
        assert_eq!(describe_failure(status("true")), None);
        assert_eq!(
            describe_failure(status("exit 3")).as_deref(),
            Some("shell returned 3")
        );
    }
}
