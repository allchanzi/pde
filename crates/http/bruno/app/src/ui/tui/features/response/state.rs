use std::ops::Range;

use ratatui::widgets::{Paragraph, Wrap};

use bruno_core::http::Response;
use bruno_core::security::redact_header_value;

/// The line between the headers and the body when headers are shown.
pub const SEPARATOR: &str = "──────────";

#[derive(Default)]
pub struct State {
    /// First visible row, counted in wrapped rows.
    pub scroll: usize,
    pub show_headers: bool,
    /// Written by `layout`: the limits only the frame knows.
    pub max_scroll: usize,
    pub rows: u16,
    pub width: u16,
    /// The query whose matches are highlighted; `None` after `Esc` or a new response.
    pub highlight: Option<String>,
    /// Body line index of the current match.
    current: Option<usize>,
    generation: u64,
    layout: Layout,
}

/// Where each rendered line (headers, separator, body) starts, in wrapped rows.
#[derive(Default)]
struct Layout {
    key: Option<(u64, u16, bool, usize, usize)>,
    header_lines: usize,
    /// One entry per rendered line plus the total row count at the end.
    starts: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// A fresh `/query`: the first match from the top of the view.
    Start,
    Next,
    Previous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// 1-based position among the matching lines.
    pub position: usize,
    pub total: usize,
    /// The search ran past the end (or the start, going back) and continued.
    pub wrapped: bool,
}

impl State {
    /// A new (or no) response: start at the top with no match.
    pub fn reset(&mut self) {
        self.scroll = 0;
        self.current = None;
        self.highlight = None;
        self.generation += 1;
    }

    /// Toggle headers and keep the same body text in view.
    pub fn toggle_headers(&mut self, response: Option<&Response>) {
        let Some(response) = response else {
            self.show_headers = !self.show_headers;
            return;
        };
        let width = self.width;
        self.ensure_layout(response, width);
        let before = self.header_rows();
        self.show_headers = !self.show_headers;
        self.ensure_layout(response, width);
        let after = self.header_rows();
        self.scroll = (self.scroll + after).saturating_sub(before);
        self.clamp();
    }

    /// Measure the response for this frame size and clamp the scroll to it.
    pub fn layout(&mut self, response: &Response, width: u16, rows: u16) {
        self.width = width;
        self.rows = rows;
        self.ensure_layout(response, width);
        self.clamp();
    }

    /// Rendered lines that reach into the view, and how many rows of the first are above it.
    pub fn visible(&self) -> (Range<usize>, usize) {
        let starts = &self.layout.starts;
        let lines = starts.len().saturating_sub(1);
        if lines == 0 {
            return (0..0, 0);
        }
        let first = self.top_line();
        let bottom = self.scroll + usize::from(self.rows.max(1));
        let end = starts[..lines]
            .partition_point(|&row| row < bottom)
            .max(first + 1);
        (first..end, self.scroll - starts[first])
    }

    pub fn header_lines(&self) -> usize {
        self.layout.header_lines
    }

    pub fn current_match(&self) -> Option<usize> {
        self.current
    }

    pub fn clear_highlight(&mut self) {
        self.highlight = None;
        self.current = None;
    }

    /// Move to the next body line matching `query` (smartcase) and highlight it.
    /// `n`/`N` continue from the current match while it is on screen, otherwise
    /// from the top of the view.
    pub fn search(
        &mut self,
        response: &Response,
        query: &str,
        direction: Direction,
    ) -> Option<Found> {
        let width = self.width;
        self.ensure_layout(response, width);
        self.clamp();
        let matching: Vec<usize> = response
            .body
            .lines()
            .enumerate()
            .filter(|(_, line)| !find(line, query).is_empty())
            .map(|(index, _)| index)
            .collect();
        if matching.is_empty() {
            self.clear_highlight();
            return None;
        }

        let headers = self.layout.header_lines;
        let top_body = self.top_line().saturating_sub(headers);
        let anchor = self.current.filter(|&line| self.is_visible(headers + line));
        let forward = |from: usize, inclusive: bool| {
            let position = if inclusive {
                matching.partition_point(|&line| line < from)
            } else {
                matching.partition_point(|&line| line <= from)
            };
            if position == matching.len() {
                (0, true)
            } else {
                (position, false)
            }
        };
        let (position, wrapped) = match (direction, anchor) {
            (Direction::Start, _) => forward(top_body, true),
            (Direction::Next, Some(line)) => forward(line, false),
            (Direction::Next, None) => forward(top_body, true),
            (Direction::Previous, anchor) => {
                let from = anchor.unwrap_or(top_body);
                match matching.partition_point(|&line| line < from) {
                    0 => (matching.len() - 1, true),
                    position => (position - 1, false),
                }
            }
        };

        let line = matching[position];
        self.current = Some(line);
        self.highlight = Some(query.to_string());
        self.reveal(headers + line);
        Some(Found {
            position: position + 1,
            total: matching.len(),
            wrapped,
        })
    }

    fn ensure_layout(&mut self, response: &Response, width: u16) {
        let key = (
            self.generation,
            width,
            self.show_headers,
            response.body.len(),
            response.headers.len(),
        );
        if self.layout.key == Some(key) {
            return;
        }
        let mut starts = Vec::new();
        let mut row = 0;
        let mut push = |text: &str| {
            starts.push(row);
            row += line_rows(text, width);
        };
        let header_lines = if self.show_headers {
            for (name, value) in &response.headers {
                push(&header_text(name, value));
            }
            push(SEPARATOR);
            response.headers.len() + 1
        } else {
            0
        };
        for line in response.body.lines() {
            push(line);
        }
        starts.push(row);
        self.layout = Layout {
            key: Some(key),
            header_lines,
            starts,
        };
    }

    fn clamp(&mut self) {
        let total = self.layout.starts.last().copied().unwrap_or(0);
        self.max_scroll = total.saturating_sub(usize::from(self.rows));
        self.scroll = self.scroll.min(self.max_scroll);
    }

    fn header_rows(&self) -> usize {
        self.layout
            .starts
            .get(self.layout.header_lines)
            .copied()
            .unwrap_or(0)
    }

    fn top_line(&self) -> usize {
        let starts = &self.layout.starts;
        let lines = starts.len().saturating_sub(1);
        starts[..lines]
            .partition_point(|&row| row <= self.scroll)
            .saturating_sub(1)
    }

    fn is_visible(&self, line: usize) -> bool {
        let (Some(&start), Some(&end)) = (
            self.layout.starts.get(line),
            self.layout.starts.get(line + 1),
        ) else {
            return false;
        };
        start >= self.scroll && end <= self.scroll + usize::from(self.rows)
    }

    /// Leave the view alone when the line is already on screen; otherwise put it
    /// a third of the way down so there is context above it.
    fn reveal(&mut self, line: usize) {
        if self.is_visible(line) {
            return;
        }
        let row = self.layout.starts.get(line).copied().unwrap_or(0);
        self.scroll = row.saturating_sub(usize::from(self.rows) / 3);
        self.clamp();
    }
}

pub fn header_text(name: &str, value: &str) -> String {
    format!("{name}: {}", redact_header_value(name, value))
}

/// Rows a line takes when wrapped the way the pane renders it.
fn line_rows(text: &str, width: u16) -> usize {
    if width == 0 {
        return 1;
    }
    Paragraph::new(text)
        .wrap(Wrap { trim: false })
        .line_count(width)
        .max(1)
}

/// Byte ranges of `query` in `text`, smartcase: case-insensitive unless the query has
/// an upper-case letter.
pub fn find(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let fold = !query.chars().any(char::is_uppercase);
    let normal = |c: char| {
        if fold {
            c.to_lowercase().next().unwrap_or(c)
        } else {
            c
        }
    };
    let needle: Vec<char> = query.chars().map(normal).collect();
    let chars: Vec<(usize, char)> = text.char_indices().map(|(at, c)| (at, normal(c))).collect();
    let mut ranges = Vec::new();
    let mut index = 0;
    while index + needle.len() <= chars.len() {
        let window = &chars[index..index + needle.len()];
        if window.iter().map(|(_, c)| *c).eq(needle.iter().copied()) {
            let start = chars[index].0;
            let end = chars
                .get(index + needle.len())
                .map_or(text.len(), |(at, _)| *at);
            ranges.push(start..end);
            index += needle.len();
        } else {
            index += 1;
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(body: &str) -> Response {
        Response {
            status: 200,
            status_text: "OK".into(),
            headers: vec![("a".into(), "1".into()), ("b".into(), "2".into())],
            body: body.into(),
            time_ms: 1,
            size: body.len(),
            content_type: None,
        }
    }

    #[test]
    fn find_is_smartcase_and_returns_byte_ranges() {
        assert_eq!(find("Needle needle", "needle"), vec![0..6, 7..13]);
        assert_eq!(find("Needle needle", "Needle"), vec![0..6]);
        assert_eq!(find("čaj Čaj", "čaj"), vec![0..4, 5..9]);
        assert!(find("abc", "").is_empty());
    }

    #[test]
    fn layout_counts_word_wrapped_rows() {
        let mut state = State::default();
        // Word wrap breaks at spaces: "aaaa bbbb cccc" at width 10 takes 2 rows.
        state.layout(&response("aaaa bbbb cccc\nx"), 10, 5);
        assert_eq!(state.layout.starts, vec![0, 2, 3]);
    }

    #[test]
    fn search_wraps_and_counts_matching_lines() {
        let body = (0..30).map(|i| {
            if i % 10 == 5 {
                "hit".into()
            } else {
                format!("{i}")
            }
        });
        let body = body.collect::<Vec<String>>().join("\n");
        let response = response(&body);
        let mut state = State::default();
        state.layout(&response, 20, 4);

        let found = state.search(&response, "hit", Direction::Start).unwrap();
        assert_eq!(
            found,
            Found {
                position: 1,
                total: 3,
                wrapped: false
            }
        );
        assert_eq!(state.current_match(), Some(5));
        let found = state.search(&response, "hit", Direction::Previous).unwrap();
        assert_eq!(
            found,
            Found {
                position: 3,
                total: 3,
                wrapped: true
            }
        );
        assert_eq!(state.current_match(), Some(25));
        let found = state.search(&response, "hit", Direction::Next).unwrap();
        assert_eq!(
            found,
            Found {
                position: 1,
                total: 3,
                wrapped: true
            }
        );
    }

    #[test]
    fn next_starts_from_the_view_after_scrolling_away() {
        let body = (0..30).map(|i| {
            if i % 10 == 5 {
                "hit".into()
            } else {
                format!("{i}")
            }
        });
        let body = body.collect::<Vec<String>>().join("\n");
        let response = response(&body);
        let mut state = State::default();
        state.layout(&response, 20, 4);
        state.search(&response, "hit", Direction::Start);
        state.scroll = 20;
        state.search(&response, "hit", Direction::Next);
        assert_eq!(state.current_match(), Some(25));
    }

    #[test]
    fn toggling_headers_keeps_the_body_in_place() {
        let response = response(&"line\n".repeat(20));
        let mut state = State::default();
        state.layout(&response, 20, 5);
        state.scroll = 6;
        state.toggle_headers(Some(&response));
        assert_eq!(state.scroll, 9);
        state.toggle_headers(Some(&response));
        assert_eq!(state.scroll, 6);
    }

    #[test]
    fn a_new_response_clears_the_match() {
        let response = response("hit");
        let mut state = State::default();
        state.layout(&response, 20, 4);
        state.search(&response, "hit", Direction::Start);
        state.reset();
        assert_eq!(state.current_match(), None);
        assert_eq!(state.highlight, None);
    }
}
