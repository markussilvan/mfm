//! Keys that can be bound to commands in the config file.

use std::fmt;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    /// A character key; case matters (`e` and `E` differ).
    Char(char),
    /// `F1`–`F12`.
    F(u8),
    /// `Ctrl-x` (stored lowercase).
    Ctrl(char),
    /// `Alt-x`; case matters.
    Alt(char),
    /// A key with a name, like `Enter` or `PageDown`.
    Named(NamedKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NamedKey {
    Enter,
    Tab,
    ShiftTab,
    Esc,
    Backspace,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Key names as written in the config file (matched ignoring case).
const NAMES: &[(&str, NamedKey)] = &[
    ("Enter", NamedKey::Enter),
    ("Tab", NamedKey::Tab),
    ("Shift-Tab", NamedKey::ShiftTab),
    ("Esc", NamedKey::Esc),
    ("Backspace", NamedKey::Backspace),
    ("Delete", NamedKey::Delete),
    ("Insert", NamedKey::Insert),
    ("Up", NamedKey::Up),
    ("Down", NamedKey::Down),
    ("Left", NamedKey::Left),
    ("Right", NamedKey::Right),
    ("PageUp", NamedKey::PageUp),
    ("PageDown", NamedKey::PageDown),
    ("Home", NamedKey::Home),
    ("End", NamedKey::End),
];

impl Key {
    /// Parse a key name: a single character, `Space`, a named key like
    /// `Enter` or `PageDown`, `F1`–`F12`, `Ctrl-x` (or `C-x`) or `Alt-x` (or
    /// `A-x`, `M-x`). Names other than single characters ignore case.
    pub fn parse(name: &str) -> Result<Key, String> {
        if name.eq_ignore_ascii_case("space") {
            return Ok(Key::Char(' '));
        }
        if let Some((_, named)) = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return Ok(Key::Named(*named));
        }
        let single = |s: &str| {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => Some(c),
                _ => None,
            }
        };
        if let Some(c) = single(name) {
            return Ok(Key::Char(c));
        }
        let lower = name.to_ascii_lowercase();
        if let Some(n) = lower.strip_prefix('f')
            && let Ok(n) = n.parse::<u8>()
            && (1..=12).contains(&n)
        {
            return Ok(Key::F(n));
        }
        if let Some((modifier, rest)) = name.split_once('-')
            && let Some(c) = single(rest)
        {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "c" if c.is_ascii_alphabetic() => {
                    return Ok(Key::Ctrl(c.to_ascii_lowercase()));
                }
                "alt" | "a" | "m" | "meta" => return Ok(Key::Alt(c)),
                _ => {}
            }
        }
        Err(format!(
            "unknown key {name:?} (use a character, a key name like Enter or PageDown, \
             F1-F12, Ctrl-x or Alt-x)"
        ))
    }

    /// The key pressed in `event`, if it can be bound.
    pub fn from_event(event: &KeyEvent) -> Option<Key> {
        let m = event.modifiers;
        let named = |k| Some(Key::Named(k));
        match event.code {
            KeyCode::F(n) if m.is_empty() => Some(Key::F(n)),
            KeyCode::Enter => named(NamedKey::Enter),
            KeyCode::Tab if m.contains(KeyModifiers::SHIFT) => named(NamedKey::ShiftTab),
            KeyCode::Tab => named(NamedKey::Tab),
            KeyCode::BackTab => named(NamedKey::ShiftTab),
            KeyCode::Esc => named(NamedKey::Esc),
            KeyCode::Backspace => named(NamedKey::Backspace),
            KeyCode::Delete => named(NamedKey::Delete),
            KeyCode::Insert => named(NamedKey::Insert),
            KeyCode::Up => named(NamedKey::Up),
            KeyCode::Down => named(NamedKey::Down),
            KeyCode::Left => named(NamedKey::Left),
            KeyCode::Right => named(NamedKey::Right),
            KeyCode::PageUp => named(NamedKey::PageUp),
            KeyCode::PageDown => named(NamedKey::PageDown),
            KeyCode::Home => named(NamedKey::Home),
            KeyCode::End => named(NamedKey::End),
            KeyCode::Char(c) if m.contains(KeyModifiers::CONTROL) => {
                (!m.contains(KeyModifiers::ALT)).then(|| Key::Ctrl(c.to_ascii_lowercase()))
            }
            KeyCode::Char(c) if m.contains(KeyModifiers::ALT) => Some(Key::Alt(c)),
            // Shift is already part of the character (`E`, `!`).
            KeyCode::Char(c) => Some(Key::Char(c)),
            _ => None,
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char(' ') => write!(f, "Space"),
            Key::Char(c) => write!(f, "{c}"),
            Key::Named(k) => {
                let (name, _) = NAMES
                    .iter()
                    .find(|(_, n)| n == k)
                    .expect("every key is named");
                write!(f, "{name}")
            }
            Key::F(n) => write!(f, "F{n}"),
            Key::Ctrl(c) => write!(f, "Ctrl-{c}"),
            Key::Alt(c) => write!(f, "Alt-{c}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_key_names() {
        assert_eq!(Key::parse("e"), Ok(Key::Char('e')));
        assert_eq!(Key::parse("E"), Ok(Key::Char('E')));
        assert_eq!(Key::parse("ä"), Ok(Key::Char('ä')));
        assert_eq!(Key::parse("f5"), Ok(Key::F(5)));
        assert_eq!(Key::parse("F12"), Ok(Key::F(12)));
        assert_eq!(Key::parse("Ctrl-S"), Ok(Key::Ctrl('s')));
        assert_eq!(Key::parse("C-x"), Ok(Key::Ctrl('x')));
        assert_eq!(Key::parse("Alt-x"), Ok(Key::Alt('x')));
        assert_eq!(Key::parse("M-X"), Ok(Key::Alt('X')));
        // "-" alone is a character, not a modifier.
        assert_eq!(Key::parse("-"), Ok(Key::Char('-')));
        assert_eq!(Key::parse("Space"), Ok(Key::Char(' ')));
        assert_eq!(Key::parse("pagedown"), Ok(Key::Named(NamedKey::PageDown)));
        assert_eq!(Key::parse("Shift-Tab"), Ok(Key::Named(NamedKey::ShiftTab)));
        for bad in ["", "F13", "F0", "Ctrl-", "Ctrl-1", "Shift-x", "ab", "\t"] {
            assert!(Key::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn keys_from_events() {
        let ev = |code, m| Key::from_event(&KeyEvent::new(code, m));
        let none = KeyModifiers::NONE;
        assert_eq!(ev(KeyCode::Char('e'), none), Some(Key::Char('e')));
        assert_eq!(
            ev(KeyCode::Char('E'), KeyModifiers::SHIFT),
            Some(Key::Char('E'))
        );
        assert_eq!(
            ev(KeyCode::Char('s'), KeyModifiers::CONTROL),
            Some(Key::Ctrl('s'))
        );
        assert_eq!(
            ev(KeyCode::Char('x'), KeyModifiers::ALT),
            Some(Key::Alt('x'))
        );
        assert_eq!(ev(KeyCode::F(5), none), Some(Key::F(5)));
        assert_eq!(ev(KeyCode::Enter, none), Some(Key::Named(NamedKey::Enter)));
        assert_eq!(
            ev(KeyCode::BackTab, KeyModifiers::SHIFT),
            Some(Key::Named(NamedKey::ShiftTab))
        );
        assert_eq!(ev(KeyCode::Char(' '), none), Some(Key::Char(' ')));
        assert_eq!(ev(KeyCode::Null, none), None);
    }

    #[test]
    fn display_round_trips() {
        for name in [
            "e",
            "F5",
            "Ctrl-s",
            "Alt-x",
            "Space",
            "PageDown",
            "Shift-Tab",
        ] {
            assert_eq!(Key::parse(name).unwrap().to_string(), name);
        }
    }
}
