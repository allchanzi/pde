//! State of one scrollable list: rows keyed by stable id, a cursor that
//! survives refresh, a `Load more` footer row and per-list search.
use forge_core::shared::cli::CliError;
use forge_core::shared::doc::{Page, Row};

use super::search::Search;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Load {
    #[default]
    Idle,
    /// First load: an empty table is not yet "No results".
    Loading,
    /// Data stays visible while it refreshes.
    Refreshing,
    Ready,
    Failed(CliError),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum More {
    #[default]
    End,
    Available,
    Loading,
    /// The next page failed; earlier rows stay and Enter retries.
    Failed(CliError),
}

/// The virtual row after the last item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Footer {
    LoadMore,
    Retry,
    Loading,
}

impl Footer {
    pub fn text(self) -> &'static str {
        match self {
            Self::LoadMore => "[Enter] Load more",
            Self::Retry => "[Enter] Retry loading",
            Self::Loading => "Loading more…",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ListState {
    pub rows: Vec<Row>,
    pub markable: bool,
    /// Snapshots survive filtering and refresh; order is the marking order.
    pub marked: Vec<Row>,
    pub cursor: usize,
    pub offset: usize,
    pub load: Load,
    pub more: More,
    pub search: Search,
    /// Unix time of the last successful load.
    pub updated: Option<i64>,
    /// Pages fetched so far (1-based once loaded).
    pub pages: usize,
}

impl ListState {
    pub fn with_rows(rows: Vec<Row>) -> Self {
        let mut list = Self {
            rows,
            load: Load::Ready,
            ..Self::default()
        };
        list.skip_headings(true);
        list
    }

    pub fn footer(&self) -> Option<Footer> {
        match self.more {
            More::End => None,
            More::Available => Some(Footer::LoadMore),
            More::Loading => Some(Footer::Loading),
            More::Failed(_) => Some(Footer::Retry),
        }
    }

    /// Rows plus the footer row, if any.
    pub fn len(&self) -> usize {
        self.rows.len() + usize::from(self.footer().is_some())
    }

    pub fn on_footer(&self) -> bool {
        self.footer().is_some() && self.cursor == self.rows.len()
    }

    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(self.cursor)
    }

    pub fn toggle_mark(&mut self) {
        if !self.markable || self.search.zero_lock() {
            return;
        }
        let Some(row) = self.selected().filter(|row| row.is_object()) else {
            return;
        };
        if let Some(index) = self.marked.iter().position(|marked| marked.key == row.key) {
            self.marked.remove(index);
        } else {
            self.marked.push(row.clone());
        }
    }

    pub fn haystack(&self) -> Vec<String> {
        self.rows.iter().map(Row::haystack).collect()
    }

    /// Replaces all rows (refresh, filter change) and keeps the cursor on the
    /// same object. Returns the label of the object that disappeared, if any.
    pub fn replace(&mut self, page: Page) -> Option<String> {
        let old = self
            .selected()
            .map(|row| (row.key.clone(), row.label.clone()));
        let old_index = self.cursor;
        for marked in &mut self.marked {
            if let Some(row) = page.rows.iter().find(|row| row.key == marked.key) {
                *marked = row.clone();
            }
        }
        self.rows = page.rows;
        self.more = if page.more {
            More::Available
        } else {
            More::End
        };
        self.load = Load::Ready;
        self.pages = 1;
        self.updated = Some(super::time::now());
        let gone = match old {
            Some((key, label)) => match self.rows.iter().position(|row| row.key == key) {
                Some(index) => {
                    self.cursor = index;
                    None
                }
                None => {
                    // The next row moved into its place; at the end, the previous one.
                    self.cursor = old_index.min(self.rows.len().saturating_sub(1));
                    Some(label).filter(|l| !l.is_empty())
                }
            },
            None => {
                self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
                None
            }
        };
        self.skip_headings(true);
        gone
    }

    /// Adds the next page; earlier rows stay and the cursor moves to the
    /// first added item.
    pub fn append(&mut self, page: Page) {
        let first_new = self.rows.len();
        for row in page.rows {
            if let Some(marked) = self.marked.iter_mut().find(|marked| marked.key == row.key) {
                *marked = row.clone();
            }
            if !self.rows.iter().any(|r| r.key == row.key) {
                self.rows.push(row);
            }
        }
        self.more = if page.more {
            More::Available
        } else {
            More::End
        };
        self.pages += 1;
        self.updated = Some(super::time::now());
        self.cursor = first_new.min(self.len().saturating_sub(1));
    }

    pub fn select_key(&mut self, key: &str) -> bool {
        match self.rows.iter().position(|row| row.key == key) {
            Some(index) => {
                self.cursor = index;
                true
            }
            None => false,
        }
    }

    pub fn nav(&mut self, nav: tuikit::Nav, page: usize) {
        let down = matches!(
            nav,
            tuikit::Nav::Down
                | tuikit::Nav::Bottom
                | tuikit::Nav::PageDown
                | tuikit::Nav::HalfPageDown
        );
        self.cursor = nav.apply(self.cursor, self.len(), page);
        self.skip_headings(down);
    }

    pub fn set_cursor(&mut self, index: usize) {
        self.cursor = index.min(self.len().saturating_sub(1));
    }

    /// Headings (GitLab stages) are not objects; the cursor steps over them.
    fn skip_headings(&mut self, down: bool) {
        let len = self.len();
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let heading = |i: usize| {
            self.rows
                .get(i)
                .is_some_and(|row| row.data == forge_core::shared::doc::RowData::Heading)
        };
        let start = self.cursor.min(len - 1);
        let forward = (start..len).find(|&i| !heading(i));
        let backward = (0..=start).rev().find(|&i| !heading(i));
        let found = if down {
            forward.or(backward)
        } else {
            backward.or(forward)
        };
        self.cursor = found.unwrap_or(start);
    }

    /// Keeps the cursor inside a viewport of `height` rows.
    pub fn scroll_into_view(&mut self, height: usize) {
        let height = height.max(1);
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if self.cursor >= self.offset + height {
            self.offset = self.cursor + 1 - height;
        }
        // Never leave empty rows at the end while earlier rows are hidden.
        self.offset = self.offset.min(self.len().saturating_sub(height));
    }

    /// `30 loaded · more available`, never a made-up total.
    pub fn count_text(&self) -> String {
        let n = self.rows.iter().filter(|r| r.is_object()).count();
        if self.load == Load::Loading {
            return "loading…".into();
        }
        match self.more {
            More::Available | More::Loading => format!("{n} loaded · more available"),
            More::Failed(_) => format!("{n} loaded · next page failed"),
            More::End => format!("{n} loaded · end of results"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::shared::doc::{Cell, RowData};

    fn row(key: &str) -> Row {
        Row::new(key, format!("PR {key}"), vec![Cell::flex(key)])
    }

    fn page(keys: &[&str], more: bool) -> Page {
        Page {
            rows: keys.iter().map(|k| row(k)).collect(),
            more,
        }
    }

    #[test]
    fn refresh_keeps_object_not_index() {
        let mut list = ListState::default();
        list.replace(page(&["42", "41", "39"], false));
        list.select_key("41");
        assert_eq!(list.replace(page(&["43", "42", "41", "39"], false)), None);
        assert_eq!(list.selected().unwrap().key, "41");
    }

    #[test]
    fn vanished_row_selects_next_then_previous() {
        let mut list = ListState::default();
        list.replace(page(&["42", "41", "39"], false));
        list.select_key("41");
        assert_eq!(
            list.replace(page(&["42", "39"], false)).as_deref(),
            Some("PR 41")
        );
        assert_eq!(list.selected().unwrap().key, "39");
        assert_eq!(list.replace(page(&["42"], false)).as_deref(), Some("PR 39"));
        assert_eq!(list.selected().unwrap().key, "42");
        list.replace(page(&[], false));
        assert!(list.selected().is_none());
    }

    #[test]
    fn load_more_appends_and_moves_to_first_new() {
        let mut list = ListState::default();
        list.replace(page(&["1", "2"], true));
        assert_eq!(list.len(), 3);
        list.set_cursor(2);
        assert!(list.on_footer());
        assert_eq!(list.count_text(), "2 loaded · more available");
        list.append(page(&["2", "3", "4"], false));
        assert_eq!(list.rows.len(), 4);
        assert_eq!(list.selected().unwrap().key, "3");
        assert_eq!(list.count_text(), "4 loaded · end of results");
    }

    #[test]
    fn marks_survive_navigation_refresh_filters_and_pagination() {
        let mut list = ListState {
            markable: true,
            ..ListState::default()
        };
        list.replace(page(&["1", "2"], true));
        list.toggle_mark();
        list.nav(tuikit::Nav::Down, 10);
        list.toggle_mark();
        assert_eq!(list.cursor, 1);
        assert_eq!(
            list.marked
                .iter()
                .map(|r| r.key.as_str())
                .collect::<Vec<_>>(),
            ["1", "2"]
        );
        list.replace(page(&["2"], true));
        assert_eq!(list.marked.len(), 2);
        let mut updated = row("1");
        updated.label = "Renamed issue".into();
        list.append(Page {
            rows: vec![updated],
            more: false,
        });
        assert_eq!(list.marked[0].label, "Renamed issue");
        list.toggle_mark();
        assert_eq!(list.marked.len(), 1);
        assert_eq!(list.marked[0].key, "2");
        list.replace(page(&[], false));
        list.toggle_mark();
        assert_eq!(list.marked.len(), 1);
        list.marked.clear();
        assert!(list.marked.is_empty());
    }

    #[test]
    fn marking_skips_footer_messages_and_unmarkable_lists() {
        let mut list = ListState::with_rows(vec![row("1")]);
        list.toggle_mark();
        assert!(list.marked.is_empty());
        list.markable = true;
        list.more = More::Available;
        list.cursor = 1;
        list.toggle_mark();
        assert!(list.marked.is_empty());
        list.replace(Page {
            rows: vec![Row::message(
                "error",
                "Failed",
                forge_core::shared::doc::Tone::Bad,
            )],
            more: false,
        });
        list.toggle_mark();
        assert!(list.marked.is_empty());
    }

    #[test]
    fn cursor_skips_headings() {
        let mut rows = vec![row("a"), row("b")];
        rows.insert(
            0,
            Row::new("stage:build", "", vec![Cell::flex("build")]).data(RowData::Heading),
        );
        let mut list = ListState::with_rows(rows);
        assert_eq!(list.cursor, 1);
        list.nav(tuikit::Nav::Up, 10);
        assert_eq!(list.cursor, 1);
    }
}
