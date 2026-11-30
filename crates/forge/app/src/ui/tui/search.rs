//! `/` search over loaded data: smartcase, live preview of the first match,
//! Esc restores the previous query and position, `n/N` wrap explicitly.
use super::input::LineInput;

#[derive(Clone, Debug, Default)]
struct Saved {
    query: String,
    position: usize,
    scroll: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Search {
    query: String,
    input: Option<LineInput>,
    saved: Option<Saved>,
    /// Confirmed query with zero matches: Enter must not act on the old row.
    zero_lock: bool,
}

impl Search {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn is_editing(&self) -> bool {
        self.input.is_some()
    }

    pub fn input(&self) -> Option<&LineInput> {
        self.input.as_ref()
    }

    pub fn input_mut(&mut self) -> Option<&mut LineInput> {
        self.input.as_mut()
    }

    /// Something is highlighted (a confirmed or edited non-empty query).
    pub fn active(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn zero_lock(&self) -> bool {
        self.zero_lock
    }

    /// `/`: start editing with the previous query.
    pub fn start(&mut self, position: usize, scroll: usize) {
        self.saved = Some(Saved {
            query: self.query.clone(),
            position,
            scroll,
        });
        self.input = Some(LineInput::new(self.query.clone()));
    }

    /// After the input changed: the first match at or after the start position.
    pub fn preview(&mut self, haystack: &[String]) -> Option<usize> {
        self.query = self
            .input
            .as_ref()
            .map(|i| i.value().to_owned())
            .unwrap_or_default();
        let from = self.saved.as_ref().map_or(0, |s| s.position);
        if self.query.is_empty() || haystack.is_empty() {
            return None;
        }
        let len = haystack.len();
        (0..len)
            .map(|step| (from + step) % len)
            .find(|&i| tuikit::smart_contains(&haystack[i], &self.query))
    }

    /// Esc while editing: previous query, position and scroll come back.
    pub fn cancel(&mut self) -> Option<(usize, usize)> {
        self.input = None;
        let saved = self.saved.take()?;
        self.query = saved.query;
        Some((saved.position, saved.scroll))
    }

    /// Enter while editing.
    pub fn confirm(&mut self, haystack: &[String]) {
        if let Some(input) = self.input.take() {
            self.query = input.value().to_owned();
        }
        self.saved = None;
        self.zero_lock = !self.query.is_empty() && self.count(haystack) == 0;
    }

    /// Esc in NORMAL, or explicit navigation away from a zero-match query.
    pub fn clear(&mut self) {
        self.query.clear();
        self.input = None;
        self.saved = None;
        self.zero_lock = false;
    }

    pub fn matches(&self, text: &str) -> bool {
        !self.query.is_empty() && tuikit::smart_contains(text, &self.query)
    }

    pub fn count(&self, haystack: &[String]) -> usize {
        haystack.iter().filter(|h| self.matches(h)).count()
    }

    /// `n`/`N`: the next match and whether the search wrapped around.
    pub fn next(&self, haystack: &[String], from: usize, backwards: bool) -> Option<(usize, bool)> {
        if self.query.is_empty() || haystack.is_empty() {
            return None;
        }
        let found = tuikit::next_match(
            haystack.len(),
            from.min(haystack.len() - 1),
            backwards,
            |i| self.matches(&haystack[i]),
        )?;
        let wrapped = if backwards {
            found >= from
        } else {
            found <= from
        };
        Some((found, wrapped))
    }

    /// `/retry [2/7] · loaded only`, `0 matches in 30 loaded`, or empty.
    pub fn status(&self, haystack: &[String], position: usize) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        let hits: Vec<usize> = (0..haystack.len())
            .filter(|&i| self.matches(&haystack[i]))
            .collect();
        if hits.is_empty() {
            return format!("/{} · 0 matches in {} loaded", self.query, haystack.len());
        }
        let current = hits
            .iter()
            .position(|&i| i == position)
            .map_or("-".to_owned(), |i| (i + 1).to_string());
        format!("/{} [{current}/{}] · loaded only", self.query, hits.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn hay() -> Vec<String> {
        [
            "#42 Retry failed payments",
            "#41 Update API schema",
            "#39 retry webhook",
        ]
        .map(String::from)
        .to_vec()
    }

    fn type_text(search: &mut Search, text: &str) {
        for ch in text.chars() {
            search
                .input_mut()
                .unwrap()
                .key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
    }

    #[test]
    fn smartcase_preview_and_wrap() {
        let mut search = Search::default();
        search.start(1, 0);
        type_text(&mut search, "retry");
        assert_eq!(search.preview(&hay()), Some(2));
        search.confirm(&hay());
        assert_eq!(search.status(&hay(), 2), "/retry [2/2] · loaded only");
        assert_eq!(search.next(&hay(), 2, false), Some((0, true)));
        assert_eq!(search.next(&hay(), 0, false), Some((2, false)));
        search.start(0, 0);
        type_text(&mut search, "R");
        search.preview(&hay());
        assert_eq!(search.query(), "retryR");
    }

    #[test]
    fn escape_restores_previous_query_and_position() {
        let mut search = Search::default();
        search.start(0, 0);
        type_text(&mut search, "schema");
        search.confirm(&hay());
        search.start(1, 4);
        type_text(&mut search, "xyz");
        search.preview(&hay());
        assert_eq!(search.cancel(), Some((1, 4)));
        assert_eq!(search.query(), "schema");
    }

    #[test]
    fn zero_matches_lock_enter() {
        let mut search = Search::default();
        search.start(0, 0);
        type_text(&mut search, "zzznomatch");
        assert_eq!(search.preview(&hay()), None);
        search.confirm(&hay());
        assert!(search.zero_lock());
        assert_eq!(
            search.status(&hay(), 0),
            "/zzznomatch · 0 matches in 3 loaded"
        );
        search.clear();
        assert!(!search.zero_lock());
    }
}
