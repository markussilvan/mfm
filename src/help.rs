//! Contents of the help view (`?`, `F1`, `:help`).

use std::collections::BTreeMap;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::commands::{self, BUILTIN_PREFIX, BUILTINS, DEFAULT_KEYS, Group};
use crate::keys::Key;

const INTRO: &[&str] = &[
    "mfm is a two-panel terminal file manager in the spirit of Midnight Commander,",
    "with Vim-style keys and a `:` command line. Each panel browses a directory",
    "on its own; the active panel (highlighted) is the source for operations and",
    "the other one is the target. Mark several entries with Space to act on all",
    "of them at once; with nothing marked, commands act on the entry under the cursor.",
    ":cp, :mv and :rm ask OK/Cancel first; Cancel is selected, y confirms.",
    "Keys, commands and startup directories can be changed in ~/.mfm-config.json",
    "(see the README; `mfm --default-config` prints the defaults).",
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

/// All lines of the help text, generated from the command registry and the
/// live configuration (key bindings and custom commands).
pub fn lines(
    custom: &BTreeMap<String, String>,
    keys: &BTreeMap<Key, String>,
) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = INTRO.iter().map(|l| Line::from(*l)).collect();
    section(&mut out, "Keys", key_rows(custom, keys));
    let mut commands = builtin_rows(Group::Command, custom);
    commands.push((
        ":!cmd".into(),
        "Run a shell command here; % = marked/selected entries".into(),
    ));
    commands.push((":!!".into(), "Repeat the last shell command".into()));
    commands.push((
        format!(":{BUILTIN_PREFIX} NAME …"),
        "Run a built-in command even if a custom command overrides it".into(),
    ));
    section(&mut out, "Commands", commands);
    section(
        &mut out,
        "Actions (mostly used from keys)",
        builtin_rows(Group::Action, custom),
    );
    if !custom.is_empty() {
        let rows: Vec<(String, &str)> = custom
            .iter()
            .map(|(name, def)| (format!(":{name}"), def.as_str()))
            .collect();
        section(&mut out, "Custom commands (config file)", rows);
    }
    section(&mut out, "Command-line editing", EDITING.iter().copied());
    section(&mut out, "Rename many (M, :mmv)", RENAME.iter().copied());
    out
}

/// The keymap grouped by command line, in the default keymap's order, with
/// the command's description.
fn key_rows(
    custom: &BTreeMap<String, String>,
    keys: &BTreeMap<Key, String>,
) -> Vec<(String, String)> {
    // Default keys keep their place; other keys come after, in key order.
    let rank = |key: &Key, line: &String| {
        DEFAULT_KEYS
            .iter()
            .position(|(k, l)| Key::parse(k).ok() == Some(*key) && l == line)
            .unwrap_or(usize::MAX)
    };
    let mut bound: Vec<(&Key, &String)> = keys.iter().collect();
    bound.sort_by_key(|(key, line)| (rank(key, line), **key));
    let mut groups: Vec<(&String, Vec<String>)> = Vec::new();
    for (key, line) in bound {
        match groups.iter_mut().find(|(l, _)| *l == line) {
            Some((_, ks)) => ks.push(key.to_string()),
            None => groups.push((line, vec![key.to_string()])),
        }
    }
    let mut rows: Vec<(String, String)> = groups
        .into_iter()
        .map(|(line, ks)| (ks.join(" "), describe(line, custom)))
        .collect();
    rows.push((
        "Ctrl-C".into(),
        "Quit, cancelling a running copy (always bound)".into(),
    ));
    rows
}

/// What a bound command line does: the built-in's description when it is a
/// plain built-in name, otherwise the command line itself.
fn describe(line: &str, custom: &BTreeMap<String, String>) -> String {
    let name = line.trim();
    match commands::lookup(name) {
        Some(b) if !custom.contains_key(name) => b.help.to_string(),
        _ => format!(":{line}"),
    }
}

fn builtin_rows(group: Group, custom: &BTreeMap<String, String>) -> Vec<(String, String)> {
    BUILTINS
        .iter()
        .filter(|b| b.group == group)
        .map(|b| {
            let mut usage = format!(":{}", b.name());
            if !b.usage.is_empty() {
                usage = format!("{usage} {}", b.usage);
            }
            let mut help = b.help.to_string();
            let aliases: Vec<String> = b.names[1..].iter().map(|a| format!(":{a}")).collect();
            if !aliases.is_empty() {
                help = format!("{help} ({})", aliases.join(", "));
            }
            let overridden: Vec<&str> = b
                .names
                .iter()
                .copied()
                .filter(|n| custom.contains_key(*n))
                .collect();
            if !overridden.is_empty() {
                help = format!("{help} [overridden: {}]", overridden.join(", "));
            }
            (usage, help)
        })
        .collect()
}

fn section<K: AsRef<str>, D: AsRef<str>>(
    out: &mut Vec<Line<'static>>,
    title: &'static str,
    rows: impl IntoIterator<Item = (K, D)>,
) {
    let rows: Vec<(K, D)> = rows.into_iter().collect();
    let heading = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    let key = Style::new().fg(Color::Yellow);
    let width = rows
        .iter()
        .map(|(k, _)| k.as_ref().chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    out.push(Line::from(""));
    out.push(Line::styled(title, heading));
    for (k, desc) in rows {
        out.push(Line::from(vec![
            Span::styled(format!("  {:<width$}", k.as_ref()), key),
            Span::raw(desc.as_ref().to_string()),
        ]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn keys_section_follows_the_keymap() {
        let defaults = crate::config::key_bindings(&Default::default()).unwrap();
        let t = text(&lines(&BTreeMap::new(), &defaults));
        assert!(
            t.iter()
                .any(|l| l.contains("j Down") && l.contains("Move the cursor down"))
        );
        assert!(
            t.iter()
                .any(|l| l.contains("? F1") && l.contains("Show this help"))
        );

        let mut keys = defaults.clone();
        keys.insert(Key::Char('j'), "cursor-up".into());
        keys.insert(Key::Char('e'), "nvim".into());
        let custom = BTreeMap::from([
            ("nvim".to_string(), "!nvim %".to_string()),
            ("rm".to_string(), "!trash-put %".to_string()),
        ]);
        let t = text(&lines(&custom, &keys));
        assert!(
            t.iter()
                .any(|l| l.contains("k Up j") && l.contains("cursor up"))
        );
        assert!(
            t.iter()
                .any(|l| l.trim_start().starts_with("e ") && l.contains(":nvim"))
        );
        assert!(
            t.iter()
                .any(|l| l.contains("d Delete") && l.contains(":rm"))
        );
        assert!(
            t.iter()
                .any(|l| l.contains(":rm") && l.contains("[overridden: rm]"))
        );
    }
}
