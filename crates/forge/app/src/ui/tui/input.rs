//! Single-line text input. In INSERT every printable key is text; nothing here
//! triggers an action in the background.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineInput {
    value: String,
    /// Cursor position in characters.
    cursor: usize,
}

/// What a key did to the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Changed,
    Moved,
    /// Not an editing key; the caller decides (Enter, Esc, Tab, …).
    Ignored,
}

impl LineInput {
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.chars().count();
        Self { value, cursor }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    fn byte(&self, chars: usize) -> usize {
        self.value
            .char_indices()
            .nth(chars)
            .map_or(self.value.len(), |(i, _)| i)
    }

    pub fn key(&mut self, key: KeyEvent) -> Edit {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let len = self.value.chars().count();
        match key.code {
            KeyCode::Char('u') if ctrl => {
                let at = self.byte(self.cursor);
                self.value.replace_range(..at, "");
                self.cursor = 0;
                Edit::Changed
            }
            KeyCode::Char('w') if ctrl => {
                let before: Vec<char> = self.value.chars().take(self.cursor).collect();
                let mut start = before.len();
                while start > 0 && before[start - 1] == ' ' {
                    start -= 1;
                }
                while start > 0 && before[start - 1] != ' ' {
                    start -= 1;
                }
                let (from, to) = (self.byte(start), self.byte(self.cursor));
                self.value.replace_range(from..to, "");
                self.cursor = start;
                Edit::Changed
            }
            KeyCode::Char('a') if ctrl => {
                self.cursor = 0;
                Edit::Moved
            }
            KeyCode::Char('e') if ctrl => {
                self.cursor = len;
                Edit::Moved
            }
            KeyCode::Char(_) if ctrl || key.modifiers.contains(KeyModifiers::ALT) => Edit::Ignored,
            KeyCode::Char(ch) => {
                let at = self.byte(self.cursor);
                self.value.insert(at, ch);
                self.cursor += 1;
                Edit::Changed
            }
            KeyCode::Backspace if self.cursor > 0 => {
                let at = self.byte(self.cursor - 1);
                self.value.remove(at);
                self.cursor -= 1;
                Edit::Changed
            }
            KeyCode::Backspace => Edit::Moved,
            KeyCode::Delete if self.cursor < len => {
                let at = self.byte(self.cursor);
                self.value.remove(at);
                Edit::Changed
            }
            KeyCode::Delete => Edit::Moved,
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                Edit::Moved
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(len);
                Edit::Moved
            }
            KeyCode::Home => {
                self.cursor = 0;
                Edit::Moved
            }
            KeyCode::End => {
                self.cursor = len;
                Edit::Moved
            }
            _ => Edit::Ignored,
        }
    }

    /// The visible part for a field `width` cells wide, scrolled to keep the
    /// cursor in view, and the cursor column within it.
    pub fn view(&self, width: usize) -> (String, usize) {
        let chars: Vec<char> = self.value.chars().collect();
        let width = width.max(1);
        let start = self.cursor.saturating_sub(width - 1);
        let shown: String = chars.iter().skip(start).take(width).collect();
        (shown, self.cursor - start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut LineInput, code: KeyCode) -> Edit {
        input.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn every_printable_key_is_text() {
        let mut input = LineInput::default();
        for ch in "j/k q /retry? 123".chars() {
            assert_eq!(press(&mut input, KeyCode::Char(ch)), Edit::Changed);
        }
        assert_eq!(input.value(), "j/k q /retry? 123");
        assert_eq!(press(&mut input, KeyCode::Enter), Edit::Ignored);
        assert_eq!(press(&mut input, KeyCode::Esc), Edit::Ignored);
    }

    #[test]
    fn edits_at_cursor() {
        let mut input = LineInput::new("ac");
        press(&mut input, KeyCode::Left);
        press(&mut input, KeyCode::Char('b'));
        assert_eq!(input.value(), "abc");
        press(&mut input, KeyCode::Backspace);
        assert_eq!(input.value(), "ac");
        assert_eq!(input.view(1), ("c".into(), 0));
    }
}
