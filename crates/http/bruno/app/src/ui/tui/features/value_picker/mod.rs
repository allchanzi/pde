pub mod view;

use ratatui::widgets::ListState;

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: String,
    pub value: String,
}

/// What `Enter` does with the picked value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    #[default]
    Copy,
    /// Save as a secret under a name derived from the path, after the user has seen it.
    Capture,
}

pub struct State {
    pub entries: Vec<Entry>,
    pub list: ListState,
    pub purpose: Purpose,
}

impl State {
    pub fn new(entries: Vec<Entry>) -> Self {
        let mut list = ListState::default();
        list.select((!entries.is_empty()).then_some(0));
        Self {
            entries,
            list,
            purpose: Purpose::Copy,
        }
    }

    /// A capture picker with the cursor on `selected` (clamped to the entries).
    pub fn capture(entries: Vec<Entry>, selected: usize) -> Self {
        let mut state = Self::new(entries);
        state.purpose = Purpose::Capture;
        if !state.entries.is_empty() {
            state
                .list
                .select(Some(selected.min(state.entries.len() - 1)));
        }
        state
    }

    pub fn move_up(&mut self) {
        let len = self.entries.len();
        if len == 0 {
            self.list.select(None);
            return;
        }
        let next = self
            .list
            .selected()
            .map(|index| index.saturating_sub(1))
            .unwrap_or(0);
        self.list.select(Some(next));
    }

    pub fn move_down(&mut self) {
        let len = self.entries.len();
        if len == 0 {
            self.list.select(None);
            return;
        }
        let next = self
            .list
            .selected()
            .map(|index| (index + 1).min(len - 1))
            .unwrap_or(0);
        self.list.select(Some(next));
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.list
            .selected()
            .and_then(|index| self.entries.get(index))
    }
}
