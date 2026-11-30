pub mod view;

use ratatui::widgets::ListState;

pub use bruno_core::variables::Entry;

pub struct State {
    pub entries: Vec<Entry>,
    pub list: ListState,
    pub editing: bool,
    pub input: String,
}

impl State {
    pub fn new(entries: Vec<Entry>) -> Self {
        let mut list = ListState::default();
        list.select((!entries.is_empty()).then_some(0));
        Self {
            entries,
            list,
            editing: false,
            input: String::new(),
        }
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

    pub fn selected(&self) -> Option<(usize, &Entry)> {
        let index = self.list.selected()?;
        Some((index, self.entries.get(index)?))
    }

    pub fn start_edit(&mut self) {
        let Some((_, entry)) = self.selected() else {
            return;
        };
        self.input = entry.value.clone();
        self.editing = true;
    }

    pub fn cancel_edit(&mut self) {
        self.editing = false;
        self.input.clear();
    }

    pub fn save_edit(&mut self) -> Option<(String, String, bool)> {
        let (index, entry) = self.selected()?;
        let name = entry.name.clone();
        let secret = entry.secret;
        let value = self.input.clone();
        self.entries[index].value = value.clone();
        self.cancel_edit();
        Some((name, value, secret))
    }

    pub fn push_char(&mut self, ch: char) {
        self.input.push(ch);
    }

    pub fn backspace(&mut self) {
        self.input.pop();
    }
}
