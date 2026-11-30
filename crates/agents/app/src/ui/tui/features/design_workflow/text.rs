//! Minimal text field: char-indexed cursor, multiline when allowed.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextField {
    pub label: &'static str,
    pub text: String,
    /// Cursor as a character index.
    pub cursor: usize,
    pub multiline: bool,
    pub limit: usize,
}
impl TextField {
    pub fn new(label: &'static str, multiline: bool, text: &str) -> Self {
        Self {
            label,
            text: text.to_owned(),
            cursor: text.chars().count(),
            multiline,
            limit: 64 * 1024,
        }
    }
    fn byte(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map(|(b, _)| b)
            .unwrap_or(self.text.len())
    }
    pub fn insert(&mut self, text: &str) {
        for ch in text.chars() {
            let ch = match ch {
                '\r' => continue,
                '\n' if !self.multiline => ' ',
                '\t' => ' ',
                ch if ch.is_control() && ch != '\n' => continue,
                ch => ch,
            };
            if self.text.len() + ch.len_utf8() > self.limit {
                break;
            }
            let at = self.byte(self.cursor);
            self.text.insert(at, ch);
            self.cursor += 1;
        }
    }
    fn line_start(&self, cursor: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut index = cursor.min(chars.len());
        while index > 0 && chars[index - 1] != '\n' {
            index -= 1;
        }
        index
    }
    fn vertical(&mut self, down: bool) {
        let chars: Vec<char> = self.text.chars().collect();
        let start = self.line_start(self.cursor);
        let column = self.cursor - start;
        if down {
            let Some(end) = (self.cursor..chars.len()).find(|i| chars[*i] == '\n') else {
                return;
            };
            let next = end + 1;
            let next_end = (next..chars.len())
                .find(|i| chars[*i] == '\n')
                .unwrap_or(chars.len());
            self.cursor = (next + column).min(next_end);
        } else if start > 0 {
            let previous = self.line_start(start - 1);
            self.cursor = (previous + column).min(start - 1);
        }
    }
    /// Edit with a key. Returns false when the key is not a text-editing key.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        let length = self.text.chars().count();
        match key.code {
            KeyCode::Char(ch) => self.insert(&ch.to_string()),
            KeyCode::Enter if self.multiline => self.insert("\n"),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < length => {
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(length),
            KeyCode::Up if self.multiline => self.vertical(false),
            KeyCode::Down if self.multiline => self.vertical(true),
            KeyCode::Home => self.cursor = self.line_start(self.cursor),
            KeyCode::End => {
                let chars: Vec<char> = self.text.chars().collect();
                self.cursor = (self.cursor..chars.len())
                    .find(|i| chars[*i] == '\n')
                    .unwrap_or(chars.len());
            }
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }
    /// Lines with the cursor marked by `▏` when `cursor` is set.
    pub fn lines(&self, cursor: bool) -> Vec<String> {
        let mut text = self.text.clone();
        if cursor {
            text.insert(self.byte(self.cursor), '▏');
        }
        text.split('\n').map(str::to_owned).collect()
    }
    /// Cursor (line, column) in characters.
    pub fn position(&self) -> (usize, usize) {
        let before: String = self.text.chars().take(self.cursor).collect();
        let line = before.matches('\n').count();
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        (line, column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    #[test]
    fn multiline_editing_and_paste_keep_shortcut_letters_as_text() {
        let mut field = TextField::new("Comment", true, "");
        for ch in "jkar?/ q".chars() {
            assert!(field.key(key(KeyCode::Char(ch))));
        }
        field.key(key(KeyCode::Enter));
        field.insert("pasted\r\nline\u{1b}[2~");
        assert_eq!(field.text, "jkar?/ q\npasted\nline[2~");
        field.key(key(KeyCode::Up));
        assert_eq!(field.position().0, 1);
        let mut single = TextField::new("Path", false, "a");
        single.insert("b\nc");
        assert_eq!(single.text, "ab c");
        assert!(!single.key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::ALT)));
        single.key(key(KeyCode::Home));
        single.key(key(KeyCode::Delete));
        assert_eq!(single.text, "b c");
    }
}
