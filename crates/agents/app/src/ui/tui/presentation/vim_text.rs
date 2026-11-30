//! Read-only text cursor and register selections, independent of provider input.
use ratatui::{Frame, layout::Rect, style::Style, text::Span, widgets::Paragraph};

#[derive(Clone, Default)]
pub(crate) struct Text {
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize,
    pub top: usize,
    pub left: usize,
    pub anchor: Option<(usize, usize, bool)>,
}
fn cells(line: &str) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for ch in line.chars() {
        if Span::raw(ch.to_string()).width() == 0 && !result.is_empty() {
            result.last_mut().unwrap().push(ch);
        } else {
            result.push(ch.to_string());
        }
    }
    result
}
impl Text {
    pub fn set(&mut self, lines: Vec<String>) {
        self.lines = lines;
        self.clamp();
    }
    pub fn screen(&mut self, lines: Vec<String>, height: u16, cursor: (u16, u16)) {
        self.set(lines);
        self.top = self.lines.len().saturating_sub(height as usize);
        self.row = self.top + cursor.0 as usize;
        self.clamp();
        let mut column = 0;
        self.col = self
            .line()
            .iter()
            .take_while(|s| {
                let before = column;
                column += Span::raw(s.as_str()).width();
                before < cursor.1 as usize
            })
            .count();
        self.clamp();
    }
    pub fn wheel(&mut self, down: bool, height: u16) {
        let height = height.max(1) as usize;
        let max = self.lines.len().saturating_sub(height);
        self.top = if down {
            self.top.saturating_add(3).min(max)
        } else {
            self.top.min(max).saturating_sub(3)
        };
        self.row = self.row.clamp(self.top, self.top + height - 1);
        self.clamp();
    }
    pub fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len().saturating_sub(1));
        self.col = self.col.min(self.line().len().saturating_sub(1));
    }
    fn line(&self) -> Vec<String> {
        cells(self.lines.get(self.row).map(String::as_str).unwrap_or(""))
    }
    pub fn motion(&mut self, ch: char, count: usize, explicit: bool) {
        let count = count.max(1);
        match ch {
            'j' => self.row = self.row.saturating_add(count),
            'k' => self.row = self.row.saturating_sub(count),
            'h' => self.col = self.col.saturating_sub(count),
            'l' => self.col = self.col.saturating_add(count),
            '0' => self.col = 0,
            '^' => {
                self.col = self
                    .line()
                    .iter()
                    .position(|s| !s.trim().is_empty())
                    .unwrap_or(0)
            }
            '$' => self.col = self.line().len().saturating_sub(1),
            'g' => self.row = 0,
            'G' => {
                self.row = if explicit {
                    count - 1
                } else {
                    self.lines.len().saturating_sub(1)
                }
            }
            'w' | 'b' | 'e' => {
                for _ in 0..count.min(10000) {
                    self.word(ch);
                }
            }
            _ => {}
        }
        self.clamp();
    }
    fn step(&mut self, backwards: bool) -> bool {
        if backwards {
            if self.col > 0 {
                self.col -= 1;
            } else if self.row > 0 {
                self.row -= 1;
                self.col = self.line().len().saturating_sub(1);
            } else {
                return false;
            }
        } else if self.col + 1 < self.line().len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        } else {
            return false;
        }
        true
    }
    fn class(&self) -> u8 {
        let line = self.line();
        let c = line
            .get(self.col)
            .and_then(|s| s.chars().next())
            .unwrap_or(' ');
        if c.is_whitespace() {
            0
        } else if c.is_alphanumeric() || c == '_' {
            1
        } else {
            2
        }
    }
    fn word(&mut self, ch: char) {
        if ch == 'b' {
            if !self.step(true) {
                return;
            }
            while self.class() == 0 {
                if !self.step(true) {
                    return;
                }
            }
        }
        if ch == 'e' {
            if !self.step(false) {
                return;
            }
            while self.class() == 0 {
                if !self.step(false) {
                    return;
                }
            }
        }
        let class = self.class();
        loop {
            let old = (self.row, self.col);
            if !self.step(ch == 'b') {
                break;
            }
            if self.class() != class {
                if ch != 'w' {
                    self.row = old.0;
                    self.col = old.1;
                }
                break;
            }
        }
        if ch == 'w' {
            while self.class() == 0 {
                if !self.step(false) {
                    break;
                }
            }
        }
    }
    pub fn search(&mut self, query: &str, backwards: bool) -> bool {
        if query.is_empty() {
            return false;
        }
        let smartcase = !query.chars().any(char::is_uppercase);
        let folded = query.to_lowercase();
        let mut matches = Vec::new();
        for (row, line) in self.lines.iter().enumerate() {
            // Smartcase, as in Neovim. A line whose lowercase form changes length
            // cannot map offsets back, so it is matched exactly.
            let lower = line.to_lowercase();
            let (text, needle) = if smartcase && lower.len() == line.len() {
                (lower.as_str(), folded.as_str())
            } else {
                (line.as_str(), query)
            };
            for (byte, _) in text.match_indices(needle) {
                if let Some(prefix) = line.get(..byte) {
                    matches.push((row, cells(prefix).len()));
                }
            }
        }
        let current = (self.row, self.col);
        let found = if backwards {
            matches
                .iter()
                .rev()
                .find(|p| **p < current)
                .or(matches.last())
        } else {
            matches.iter().find(|p| **p > current).or(matches.first())
        };
        if let Some(&(row, col)) = found {
            self.row = row;
            self.col = col;
            true
        } else {
            false
        }
    }
    pub fn selected(&self) -> String {
        let Some((row, col, linewise)) = self.anchor else {
            return String::new();
        };
        let (a, b) = if (row, col) <= (self.row, self.col) {
            ((row, col), (self.row, self.col))
        } else {
            ((self.row, self.col), (row, col))
        };
        let mut lines = Vec::new();
        for row in a.0..=b.0 {
            let line = cells(self.lines.get(row).map(String::as_str).unwrap_or(""));
            let start = if linewise || row != a.0 { 0 } else { a.1 };
            let end = if linewise || row != b.0 {
                line.len()
            } else {
                b.1 + 1
            };
            lines.push(
                line.into_iter()
                    .skip(start)
                    .take(end.saturating_sub(start))
                    .collect::<String>(),
            );
        }
        let mut result = lines.join("\n");
        if linewise {
            result.push('\n');
        }
        result
    }
    pub fn paint(&mut self, frame: &mut Frame<'_>, area: Rect, highlight: Style, cursor: bool) {
        self.clamp();
        let height = area.height.max(1) as usize;
        if self.row < self.top {
            self.top = self.row;
        }
        if self.row >= self.top + height {
            self.top = self.row + 1 - height;
        }
        let column = self
            .line()
            .iter()
            .take(self.col)
            .map(|s| Span::raw(s).width())
            .sum::<usize>();
        if column < self.left {
            self.left = column;
        }
        if column >= self.left + area.width.max(1) as usize {
            self.left = column + 1 - area.width.max(1) as usize;
        }
        frame.render_widget(
            Paragraph::new(self.lines.join("\n"))
                .scroll((self.top.min(65535) as u16, self.left.min(65535) as u16)),
            area,
        );
        if let Some((row, col, linewise)) = self.anchor {
            let (a, b) = if (row, col) <= (self.row, self.col) {
                ((row, col), (self.row, self.col))
            } else {
                ((self.row, self.col), (row, col))
            };
            for y in 0..area.height {
                let row = self.top + y as usize;
                if row < a.0 || row > b.0 {
                    continue;
                }
                let mut x = 0usize;
                for (i, cell) in cells(self.lines.get(row).map(String::as_str).unwrap_or(""))
                    .iter()
                    .enumerate()
                {
                    let width = Span::raw(cell).width().max(1);
                    if linewise || ((row, i) >= a && (row, i) <= b) {
                        for column in x..x + width {
                            if column >= self.left
                                && column < self.left + area.width as usize
                                && let Some(cell) = frame
                                    .buffer_mut()
                                    .cell_mut((area.x + (column - self.left) as u16, area.y + y))
                            {
                                cell.set_style(highlight);
                            }
                        }
                    }
                    x += width;
                }
            }
        }
        if cursor && area.width > 0 && area.height > 0 {
            frame.set_cursor_position((
                area.x + (column - self.left) as u16,
                area.y + (self.row - self.top) as u16,
            ));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_starts_at_the_current_screen_and_wheel_reverses_at_edges() {
        let mut text = Text::default();
        text.screen((0..100).map(|i| format!("row {i}")).collect(), 10, (5, 2));
        assert_eq!((text.top, text.row, text.col), (90, 95, 2));
        for _ in 0..100 {
            text.wheel(true, 10);
        }
        assert_eq!(text.top, 90);
        text.wheel(false, 10);
        assert_eq!(text.top, 87);
        for _ in 0..100 {
            text.wheel(false, 10);
        }
        assert_eq!(text.top, 0);
        text.wheel(true, 10);
        assert_eq!(text.top, 3);
    }
    #[test]
    fn unicode_visual_and_search_keep_whole_display_cells() {
        let mut text = Text::default();
        text.set(vec!["a界e\u{301} ž".into(), "next word".into()]);
        text.col = 1;
        text.anchor = Some((0, 1, false));
        text.motion('l', 1, false);
        assert_eq!(text.selected(), "界e\u{301}");
        assert!(text.search("word", false));
        assert_eq!((text.row, text.col), (1, 5));
        text.motion('G', 1, true);
        assert_eq!(text.row, 0);
        text.motion('G', 1, false);
        assert_eq!(text.row, 1);
    }
}
