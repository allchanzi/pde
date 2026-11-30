//! Panel `[4]`: a passive preview of the `[3]` cursor, and a stack of opened
//! details. Each opened level keeps its own cursor, scroll and search, so Esc
//! and Ctrl+o return to exactly where the user was.
use std::cell::Cell;
use std::collections::HashMap;
use std::time::Instant;

use crate::ui::tui::list::ListState;
use crate::ui::tui::search::Search;
use forge_core::shared::doc::{Body, Detail, Loader, TextLine};

pub struct Frame {
    pub detail: Detail,
    /// Cursor and search of a list body.
    pub list: ListState,
    /// Search of a text body.
    pub search: Search,
    /// Top visual line of a text body.
    pub scroll: usize,
    pub hscroll: usize,
    /// Logs follow new output until the user scrolls up or searches.
    pub follow: bool,
    pub new_lines: usize,
    /// How to load this detail again (`r`, live refresh).
    pub source: Option<Loader>,
    pub last_reload: Instant,
    /// Line a search jumped to; turned into a scroll position while drawing.
    pub jump_line: Option<usize>,
    /// Local `Contains` filter of a list body and the unfiltered rows.
    pub filter: String,
    all_rows: Vec<forge_core::shared::doc::Row>,
    // Written while drawing: only the frame knows how lines wrap.
    pub max_scroll: Cell<usize>,
    pub page: Cell<usize>,
    pub top_line: Cell<usize>,
}

impl Frame {
    pub fn new(detail: Detail, source: Option<Loader>) -> Self {
        let rows = match &detail.body {
            Body::List { rows, .. } => rows.clone(),
            Body::Text { .. } => Vec::new(),
        };
        Self {
            follow: detail.log,
            list: ListState::with_rows(rows.clone()),
            all_rows: rows,
            detail,
            search: Search::default(),
            scroll: 0,
            hscroll: 0,
            new_lines: 0,
            source,
            last_reload: Instant::now(),
            jump_line: None,
            filter: String::new(),
            max_scroll: Cell::new(0),
            page: Cell::new(10),
            top_line: Cell::new(0),
        }
    }

    pub fn is_list(&self) -> bool {
        matches!(self.detail.body, Body::List { .. })
    }

    /// Text lines of a text body.
    pub fn lines(&self) -> &[TextLine] {
        match &self.detail.body {
            Body::Text { lines, .. } => lines,
            Body::List { .. } => &[],
        }
    }

    pub fn wraps(&self) -> bool {
        matches!(self.detail.body, Body::Text { wrap: true, .. })
    }

    pub fn haystack(&self) -> Vec<String> {
        if self.is_list() {
            self.list.haystack()
        } else {
            self.lines().iter().map(TextLine::text).collect()
        }
    }

    pub fn search(&self) -> &Search {
        if self.is_list() {
            &self.list.search
        } else {
            &self.search
        }
    }

    /// Replaces the content after a reload, keeping position and search.
    /// Returns how many lines a log gained.
    pub fn replace(&mut self, detail: Detail) -> usize {
        let old_len = self.lines().len();
        if let Body::List { rows, .. } = &detail.body {
            self.all_rows = rows.clone();
            let rows = self.filtered(rows);
            self.list
                .replace(forge_core::shared::doc::Page { rows, more: false });
        }
        self.detail = detail;
        self.last_reload = Instant::now();
        let gained = self.lines().len().saturating_sub(old_len);
        if !self.follow {
            self.new_lines += gained;
        }
        gained
    }

    fn filtered(&self, rows: &[forge_core::shared::doc::Row]) -> Vec<forge_core::shared::doc::Row> {
        if self.filter.is_empty() {
            return rows.to_vec();
        }
        rows.iter()
            .filter(|r| !r.is_object() || tuikit::smart_contains(&r.haystack(), &self.filter))
            .cloned()
            .collect()
    }

    /// Applies the local filter of a nested list; the parent list is untouched.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        let rows = self.filtered(&self.all_rows.clone());
        self.list
            .replace(forge_core::shared::doc::Page { rows, more: false });
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let max = self.max_scroll.get();
        self.scroll = (self.scroll as isize + delta).clamp(0, max as isize) as usize;
        if delta < 0 {
            self.follow = false;
        }
        if self.scroll >= max {
            self.new_lines = 0;
        }
    }
}

#[derive(Default)]
pub struct Preview {
    /// Row key the preview belongs to.
    pub key: Option<String>,
    pub frame: Option<Frame>,
    pub loading: bool,
    pub error: Option<forge_core::shared::cli::CliError>,
    pub token: u64,
    pub due: Option<Instant>,
}

#[derive(Default)]
pub struct DetailPane {
    pub stack: Vec<Frame>,
    pub preview: Preview,
    /// Details already loaded for rows of the active repository.
    pub cache: HashMap<String, Detail>,
    /// Token, label and loader of an Enter that is loading.
    pub opening: Option<(u64, String, Loader)>,
    pub reload_token: u64,
}

impl DetailPane {
    pub fn top(&self) -> Option<&Frame> {
        self.stack.last()
    }

    pub fn top_mut(&mut self) -> Option<&mut Frame> {
        self.stack.last_mut()
    }

    /// The frame shown: the opened detail, else the preview.
    pub fn shown(&self) -> Option<&Frame> {
        self.stack.last().or(self.preview.frame.as_ref())
    }

    pub fn shown_mut(&mut self) -> Option<&mut Frame> {
        match self.stack.last_mut() {
            Some(frame) => Some(frame),
            None => self.preview.frame.as_mut(),
        }
    }

    pub fn remember(&mut self, key: &str, detail: &Detail) {
        if self.cache.len() > 64 {
            self.cache.clear();
        }
        self.cache.insert(key.to_owned(), detail.clone());
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}
