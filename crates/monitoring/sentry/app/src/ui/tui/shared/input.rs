use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Span;

/// A single-line text input. Every printable key is text, never a shortcut.
#[derive(Clone, Debug, Default)]
pub struct LineInput {
    pub text: String,
    cursor: usize, // in chars
}

impl LineInput {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self { text, cursor }
    }

    fn byte(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(b, _)| b)
    }

    /// Returns true when the key edited or moved within the input.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let len = self.text.chars().count();
        match key.code {
            KeyCode::Char('u') if ctrl => {
                let at = self.byte(self.cursor);
                self.text.drain(..at);
                self.cursor = 0;
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                let at = self.byte(self.cursor);
                self.text.insert(at, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < len => {
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }

    /// The visible part for `width` cells and the cursor column within it.
    pub fn view(&self, width: usize) -> (String, usize) {
        let chars: Vec<char> = self.text.chars().collect();
        let cells = |s: &[char]| Span::raw(s.iter().collect::<String>()).width();
        let mut start = 0;
        while start < self.cursor && cells(&chars[start..self.cursor]) >= width.max(1) {
            start += 1;
        }
        let mut end = start;
        while end < chars.len() && cells(&chars[start..=end]) < width.max(1) {
            end += 1;
        }
        (
            chars[start..end].iter().collect(),
            cells(&chars[start..self.cursor]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(input: &mut LineInput, code: KeyCode) {
        input.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn edits_at_cursor_and_keeps_shortcut_letters() {
        let mut input = LineInput::new("ac");
        press(&mut input, KeyCode::Left);
        for c in "bq/j".chars() {
            press(&mut input, KeyCode::Char(c));
        }
        assert_eq!(input.text, "abq/jc");
        press(&mut input, KeyCode::Backspace);
        assert_eq!(input.text, "abq/c");
    }

    #[test]
    fn view_scrolls_to_cursor() {
        let input = LineInput::new("abcdefghij");
        let (text, x) = input.view(4);
        assert_eq!((text.as_str(), x), ("hij", 3));
    }
}
