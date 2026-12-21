//! A single-line text editor for command mode and dialog input fields.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Text plus a cursor position (counted in chars, `0..=len`).
#[derive(Debug, Default)]
pub struct CmdLine {
    text: String,
    cursor: usize,
}

impl CmdLine {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text left of the cursor (used to place the terminal cursor).
    pub fn before_cursor(&self) -> &str {
        &self.text[..self.byte_index(self.cursor)]
    }

    /// Replace the text and put the cursor at its end.
    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.len();
    }

    pub fn clear(&mut self) {
        self.set(String::new());
    }

    /// Take the text out, leaving the line empty.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    pub fn insert(&mut self, c: char) {
        let i = self.byte_index(self.cursor);
        self.text.insert(i, c);
        self.cursor += 1;
    }

    /// Delete the char before the cursor. Returns false if the line was empty.
    pub fn backspace(&mut self) -> bool {
        if self.text.is_empty() {
            return false;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
            let i = self.byte_index(self.cursor);
            self.text.remove(i);
        }
        true
    }

    /// Delete the char under the cursor.
    pub fn delete(&mut self) {
        if self.cursor < self.len() {
            let i = self.byte_index(self.cursor);
            self.text.remove(i);
        }
    }

    /// Delete the word before the cursor (Ctrl-W).
    pub fn delete_word(&mut self) {
        let chars: Vec<char> = self.before_cursor().chars().collect();
        let mut start = chars.len();
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        self.drain_to_cursor(start);
    }

    /// Delete everything before the cursor (Ctrl-U).
    pub fn delete_to_start(&mut self) {
        self.drain_to_cursor(0);
    }

    /// Apply a line-editing key. Returns false if the key is not an editing
    /// key (Enter, Esc, Tab, … are left to the caller).
    pub fn edit(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => self.delete_to_start(),
            KeyCode::Char('w') if ctrl => self.delete_word(),
            KeyCode::Char('a') if ctrl => self.home(),
            KeyCode::Char('e') if ctrl => self.end(),
            KeyCode::Char(c) if !ctrl => self.insert(c),
            KeyCode::Backspace => {
                self.backspace();
            }
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.left(),
            KeyCode::Right => self.right(),
            KeyCode::Home => self.home(),
            KeyCode::End => self.end(),
            _ => return false,
        }
        true
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.len();
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_index)
            .map_or(self.text.len(), |(i, _)| i)
    }

    /// Remove chars `from..cursor` and move the cursor to `from`.
    fn drain_to_cursor(&mut self, from: usize) {
        let (a, b) = (self.byte_index(from), self.byte_index(self.cursor));
        self.text.drain(a..b);
        self.cursor = from;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_in_the_middle() {
        let mut c = CmdLine::default();
        c.set("mv föo.txt");
        assert_eq!(c.before_cursor(), "mv föo.txt");
        for _ in 0..4 {
            c.left();
        }
        c.insert('2');
        assert_eq!(c.text(), "mv föo2.txt");
        c.backspace();
        c.backspace();
        assert_eq!(c.text(), "mv fö.txt");
        assert_eq!(c.before_cursor(), "mv fö");
        c.delete();
        assert_eq!(c.text(), "mv fötxt");
        c.end();
        c.right();
        c.insert('!');
        assert_eq!(c.text(), "mv fötxt!");
        c.home();
        c.left();
        c.insert(':');
        assert_eq!(c.text(), ":mv fötxt!");
    }

    #[test]
    fn word_and_line_deletion() {
        let mut c = CmdLine::default();
        c.set("mkdir  some dir  ");
        c.delete_word();
        assert_eq!(c.text(), "mkdir  some ");
        c.left();
        c.left();
        c.delete_to_start();
        assert_eq!(c.text(), "e ");
        assert_eq!(c.before_cursor(), "");
    }

    #[test]
    fn backspace_reports_empty_line() {
        let mut c = CmdLine::default();
        c.insert('a');
        c.home();
        assert!(c.backspace()); // non-empty, but nothing before the cursor
        assert_eq!(c.text(), "a");
        c.clear();
        assert!(!c.backspace());
        assert!(c.text().is_empty());
    }
}
