//! The built-in commands and the default keymap.
//!
//! Every built-in thing mfm can do has a name here, so it can be typed as a
//! `:command`, bound to a key or used in a custom command. Keys are only a
//! mapping from a key to a command line (see `DEFAULT_KEYS`), which the
//! config file can change.

/// What a built-in command does; `App::execute_builtin` matches on this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Quit,
    ForceQuit,
    Cd,
    Mkdir,
    Cp,
    Mv,
    Rm,
    RenameMany,
    Help,
    Details,
    CursorDown,
    CursorUp,
    PageDown,
    PageUp,
    First,
    Last,
    Enter,
    Parent,
    SwitchPanel,
    ToggleMark,
    ToggleHidden,
    Refresh,
    Cancel,
    CommandMode,
}

/// Which help section a command is listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// File operations and other commands mostly typed on the command line.
    Command,
    /// Small actions mostly used from keys.
    Action,
}

#[derive(Debug)]
pub struct Builtin {
    pub cmd: Cmd,
    /// The main name first, then aliases.
    pub names: &'static [&'static str],
    /// Arguments, as shown in the help (empty if none).
    pub usage: &'static str,
    pub help: &'static str,
    pub group: Group,
}

impl Builtin {
    pub fn name(&self) -> &'static str {
        self.names[0]
    }
}

const fn b(
    cmd: Cmd,
    names: &'static [&'static str],
    usage: &'static str,
    help: &'static str,
    group: Group,
) -> Builtin {
    Builtin {
        cmd,
        names,
        usage,
        help,
        group,
    }
}

use Group::{Action, Command};

pub const BUILTINS: &[Builtin] = &[
    b(
        Cmd::Cd,
        &["cd"],
        "[PATH]",
        "Change the active panel's directory (~ and relative paths ok)",
        Command,
    ),
    b(
        Cmd::Cp,
        &["cp", "copy"],
        "[PATTERN…] [TARGET] | [PATTERN…] -t DIR",
        "Copy marked/selected (or matching) entries to the other panel, or to TARGET: a directory, or a new name for one entry",
        Command,
    ),
    b(
        Cmd::Mkdir,
        &["mkdir", "md"],
        "NAME",
        "Create a directory in the active panel",
        Command,
    ),
    b(
        Cmd::Mv,
        &["mv", "move", "rename"],
        "[NAME]",
        "Move marked/selected entries to the other panel; with NAME, rename the entry (never overwrites)",
        Command,
    ),
    b(
        Cmd::RenameMany,
        &["mmv", "rename-many"],
        "[MATCH [TEMPLATE]]",
        "Rename many entries with a preview",
        Command,
    ),
    b(
        Cmd::Rm,
        &["rm", "delete", "del"],
        "",
        "Delete marked/selected entries, including non-empty dirs",
        Command,
    ),
    b(
        Cmd::Details,
        &["details", "info"],
        "",
        "Show details of marked/selected entries: size, dates, permissions, …",
        Command,
    ),
    b(Cmd::Help, &["help", "h"], "", "Show this help", Command),
    b(
        Cmd::Quit,
        &["q", "quit", "qa"],
        "",
        "Quit (refused while a copy runs)",
        Command,
    ),
    b(
        Cmd::ForceQuit,
        &["q!", "qa!"],
        "",
        "Quit, cancelling a running copy",
        Command,
    ),
    b(
        Cmd::CursorDown,
        &["cursor-down"],
        "",
        "Move the cursor down",
        Action,
    ),
    b(
        Cmd::CursorUp,
        &["cursor-up"],
        "",
        "Move the cursor up",
        Action,
    ),
    b(
        Cmd::PageDown,
        &["page-down"],
        "",
        "Move the cursor a page down",
        Action,
    ),
    b(
        Cmd::PageUp,
        &["page-up"],
        "",
        "Move the cursor a page up",
        Action,
    ),
    b(Cmd::First, &["first"], "", "Go to the first entry", Action),
    b(Cmd::Last, &["last"], "", "Go to the last entry", Action),
    b(
        Cmd::Enter,
        &["enter"],
        "",
        "Enter the selected directory",
        Action,
    ),
    b(
        Cmd::Parent,
        &["parent"],
        "",
        "Go to the parent directory",
        Action,
    ),
    b(
        Cmd::SwitchPanel,
        &["switch-panel"],
        "",
        "Switch the active panel",
        Action,
    ),
    b(
        Cmd::ToggleMark,
        &["toggle-mark"],
        "",
        "Mark / unmark the entry and move down",
        Action,
    ),
    b(
        Cmd::ToggleHidden,
        &["toggle-hidden"],
        "",
        "Show / hide hidden files",
        Action,
    ),
    b(
        Cmd::Refresh,
        &["refresh"],
        "",
        "Re-read the directory",
        Action,
    ),
    b(
        Cmd::Cancel,
        &["cancel"],
        "",
        "Cancel a running copy or move",
        Action,
    ),
    b(
        Cmd::CommandMode,
        &["command-mode"],
        "[TEXT]",
        "Open the command line, pre-filled with TEXT",
        Action,
    ),
];

/// The word that runs a built-in command even if a custom command overrides
/// its name: `:builtin cp`.
pub const BUILTIN_PREFIX: &str = "builtin";

/// The default keymap: key name → command line. The config file's `keys`
/// setting is applied on top of it.
pub const DEFAULT_KEYS: &[(&str, &str)] = &[
    ("j", "cursor-down"),
    ("Down", "cursor-down"),
    ("k", "cursor-up"),
    ("Up", "cursor-up"),
    ("PageDown", "page-down"),
    ("PageUp", "page-up"),
    ("g", "first"),
    ("Home", "first"),
    ("G", "last"),
    ("End", "last"),
    ("l", "enter"),
    ("Right", "enter"),
    ("Enter", "enter"),
    ("h", "parent"),
    ("Left", "parent"),
    ("Backspace", "parent"),
    ("Tab", "switch-panel"),
    ("Shift-Tab", "switch-panel"),
    ("Space", "toggle-mark"),
    (".", "toggle-hidden"),
    ("r", "refresh"),
    ("c", "cp"),
    ("m", "mv"),
    ("M", "mmv"),
    ("d", "rm"),
    ("Delete", "rm"),
    ("i", "details"),
    ("Esc", "cancel"),
    (":", "command-mode"),
    ("?", "help"),
    ("F1", "help"),
    ("q", "q"),
];

/// The built-in command called `name` (or one of its aliases).
pub fn lookup(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.names.contains(&name))
}

/// The first word of a command line: `!` for shell commands.
pub fn first_word(line: &str) -> &str {
    let line = line.trim_start();
    if line.starts_with('!') {
        return "!";
    }
    line.split_whitespace().next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Key;

    #[test]
    fn names_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for b in BUILTINS {
            for name in b.names {
                assert!(seen.insert(*name), "{name} listed twice");
            }
        }
        assert!(!seen.contains(BUILTIN_PREFIX));
    }

    #[test]
    fn default_keys_are_valid() {
        let mut seen = std::collections::HashSet::new();
        for (name, line) in DEFAULT_KEYS {
            let key = Key::parse(name).unwrap();
            assert!(seen.insert(key), "{name} bound twice");
            assert!(lookup(first_word(line)).is_some(), "{line}");
        }
    }

    #[test]
    fn first_words() {
        assert_eq!(first_word("cp -t x"), "cp");
        assert_eq!(first_word("  !ls %"), "!");
        assert_eq!(first_word(""), "");
    }
}
