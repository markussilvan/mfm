//! Contents of the help view (`?`, `F1`, `:help`).

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

const INTRO: &[&str] = &[
    "mfm is a two-panel terminal file manager in the spirit of Midnight Commander,",
    "with Vim-style keys and a `:` command line. Each panel browses a directory",
    "on its own; the active panel (highlighted) is the source for operations and",
    "the other one is the target. Mark several entries with Space to act on all",
    "of them at once; with nothing marked, commands act on the entry under the cursor.",
    ":cp, :mv and :rm ask OK/Cancel first; Cancel is selected, y confirms.",
    "Startup directories can be set in ~/.mfm-config.json (see the README).",
];

const KEYS: &[(&str, &str)] = &[
    ("j k  ↓ ↑", "Move the cursor"),
    ("PgDn PgUp", "Move by a page"),
    ("g G  Home End", "First / last entry"),
    ("Enter l →", "Enter directory"),
    ("Backspace h ←", "Parent directory"),
    ("Tab", "Switch active panel"),
    ("Space", "Mark / unmark entry and move down"),
    ("c", "Copy to the other panel"),
    ("m", "Move to the other panel"),
    ("M", "Rename many entries (dialog)"),
    ("d Delete", "Delete (same as :rm)"),
    ("Esc", "Cancel a running copy"),
    (".", "Show / hide hidden files"),
    ("r", "Refresh"),
    (":", "Command mode"),
    ("? F1", "This help"),
    ("q Ctrl-C", "Quit (Ctrl-C also cancels a running copy)"),
];

const COMMANDS: &[(&str, &str)] = &[
    (
        ":cd [path]",
        "Change the active panel's directory (~ and relative paths ok)",
    ),
    (
        ":cp [PATTERN…] [-t DIR]",
        "Copy marked/selected (or matching) entries to the other panel or DIR (:copy)",
    ),
    (
        ":mkdir <name>",
        "Create a directory in the active panel (:md)",
    ),
    (
        ":mv",
        "Move marked or selected entries to the other panel (:move)",
    ),
    (
        ":mv <name>",
        "Rename the marked or selected entry; never overwrites (:rename)",
    ),
    (
        ":mmv [MATCH [TEMPLATE]]",
        "Rename many entries with a preview (:rename-many)",
    ),
    (
        ":rm",
        "Delete marked or selected entries, including non-empty dirs",
    ),
    (
        ":!cmd",
        "Run a shell command here; % = marked/selected entries",
    ),
    (":!!", "Repeat the last shell command"),
    (":help", "This help (:h)"),
    (":q", "Quit (:quit)"),
];

const EDITING: &[(&str, &str)] = &[
    ("← → Home End", "Move the cursor (also Ctrl-A / Ctrl-E)"),
    (
        "Backspace Delete",
        "Delete a character; Backspace on an empty line leaves command mode",
    ),
    (
        "Ctrl-W  Ctrl-U",
        "Delete the previous word / everything before the cursor",
    ),
    ("Enter  Esc", "Run / cancel"),
];

const RENAME: &[(&str, &str)] = &[
    (
        "Match",
        "Glob choosing the entries to rename: * ? [abc] [a-z] [!x]",
    ),
    (
        "{name} {ext}",
        "Name without its last extension / the extension",
    ),
    ("{file}", "The whole original name"),
    (
        "{n} {n:3} {n:0}",
        "Counter: plain / padded to 3 digits / padded to the widest",
    ),
    (
        "{1} {2} …",
        "Text matched by the 1st, 2nd, … * or ? in Match",
    ),
    (
        "Tab ↑ ↓",
        "Switch field / scroll the preview; Enter renames, Esc cancels",
    ),
];

/// All lines of the help text.
pub fn lines() -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = INTRO.iter().map(|l| Line::from(*l)).collect();
    section(&mut out, "Keys", KEYS);
    section(&mut out, "Commands", COMMANDS);
    section(&mut out, "Command-line editing", EDITING);
    section(&mut out, "Rename many (M, :mmv)", RENAME);
    out
}

fn section(
    out: &mut Vec<Line<'static>>,
    title: &'static str,
    rows: &[(&'static str, &'static str)],
) {
    let heading = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    let key = Style::new().fg(Color::Yellow);
    let width = rows
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    out.push(Line::from(""));
    out.push(Line::styled(title, heading));
    for (k, desc) in rows {
        out.push(Line::from(vec![
            Span::styled(format!("  {k:<width$}"), key),
            Span::raw(*desc),
        ]));
    }
}
