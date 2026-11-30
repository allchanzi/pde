pub mod view;

use std::collections::HashMap;

use ratatui::widgets::ListState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Key,
    Value,
}

impl Field {
    fn next(self) -> Self {
        match self {
            Self::Key => Self::Value,
            Self::Value => Self::Key,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub enum Mode {
    Browse,
    Edit { index: Option<usize>, field: Field },
}

/// Whether the overlay edits a dotenv file or only inspects a read-only source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Editable,
    /// 1Password or process env: entries show references, not values; `Enter` sets a
    /// session-only value and nothing is ever written back to the source.
    ReadOnly {
        status: HashMap<String, String>,
        errors: HashMap<String, String>,
        hint: String,
    },
}

pub struct State {
    /// Shown in the title, e.g. `prod · 1Password (read-only)`.
    pub title: String,
    pub access: Access,
    pub entries: Vec<Entry>,
    pub list: ListState,
    pub mode: Mode,
    pub key_input: String,
    pub value_input: String,
    pub delete_pending: bool,
}

impl State {
    pub fn new(values: &HashMap<String, String>) -> Self {
        let mut entries = values
            .iter()
            .map(|(key, value)| Entry {
                key: key.clone(),
                value: value.clone(),
            })
            .collect::<Vec<_>>();
        entries.sort_by_key(|a| a.key.to_lowercase());

        let mut list = ListState::default();
        list.select((!entries.is_empty()).then_some(0));

        Self {
            title: ".env".into(),
            access: Access::Editable,
            entries,
            list,
            mode: Mode::Browse,
            key_input: String::new(),
            value_input: String::new(),
            delete_pending: false,
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Inspect a source rtui cannot write. `entries` pairs each key with what may be
    /// shown for it (a reference, never a resolved value).
    pub fn read_only(
        title: impl Into<String>,
        entries: Vec<(String, String)>,
        status: HashMap<String, String>,
        errors: HashMap<String, String>,
        hint: impl Into<String>,
    ) -> Self {
        let values = entries.into_iter().collect::<HashMap<_, _>>();
        let mut state = Self::new(&values).with_title(title);
        state.access = Access::ReadOnly {
            status,
            errors,
            hint: hint.into(),
        };
        state
    }

    pub fn is_read_only(&self) -> bool {
        matches!(self.access, Access::ReadOnly { .. })
    }

    pub fn selected_key(&self) -> Option<&str> {
        self.list
            .selected()
            .and_then(|index| self.entries.get(index))
            .map(|entry| entry.key.as_str())
    }

    /// Start entering a session value for the selected read-only key.
    pub fn start_session_value(&mut self) {
        let Some(key) = self.selected_key().map(str::to_string) else {
            return;
        };
        self.key_input = key;
        self.value_input.clear();
        self.mode = Mode::Edit {
            index: self.list.selected(),
            field: Field::Value,
        };
    }

    /// Finish a session value: returns the key and value and leaves the displayed
    /// reference untouched.
    pub fn take_session_value(&mut self) -> Option<(String, String)> {
        let entry = (self.key_input.clone(), self.value_input.clone());
        self.cancel_edit();
        (!entry.0.is_empty()).then_some(entry)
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

    pub fn start_add(&mut self) {
        self.key_input.clear();
        self.value_input.clear();
        self.mode = Mode::Edit {
            index: None,
            field: Field::Key,
        };
    }

    pub fn start_edit(&mut self) {
        let Some(index) = self.list.selected() else {
            return;
        };
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        self.key_input = entry.key.clone();
        self.value_input = entry.value.clone();
        self.mode = Mode::Edit {
            index: Some(index),
            field: Field::Value,
        };
    }

    pub fn delete_selected(&mut self) -> Option<String> {
        let index = self.list.selected()?;
        let removed = self.entries.get(index)?.key.clone();
        self.entries.remove(index);
        let next = match self.entries.len() {
            0 => None,
            len => Some(index.min(len - 1)),
        };
        self.list.select(next);
        Some(removed)
    }

    pub fn cancel_edit(&mut self) {
        self.mode = Mode::Browse;
        self.key_input.clear();
        self.value_input.clear();
    }

    pub fn current_field(&self) -> Option<Field> {
        match self.mode {
            Mode::Edit { field, .. } => Some(field),
            Mode::Browse => None,
        }
    }

    pub fn switch_field(&mut self) {
        if self.is_read_only() {
            return;
        }
        if let Mode::Edit { field, .. } = &mut self.mode {
            *field = field.next();
        }
    }

    pub fn push_char(&mut self, ch: char) {
        match self.current_field() {
            Some(Field::Key) => self.key_input.push(ch),
            Some(Field::Value) => self.value_input.push(ch),
            None => {}
        }
    }

    pub fn backspace(&mut self) {
        match self.current_field() {
            Some(Field::Key) => {
                self.key_input.pop();
            }
            Some(Field::Value) => {
                self.value_input.pop();
            }
            None => {}
        }
    }

    pub fn save_edit(&mut self) -> Result<(), &'static str> {
        let key = self.key_input.trim();
        if key.is_empty() {
            return Err("Secret key is required");
        }

        match self.mode.clone() {
            Mode::Edit {
                index: Some(index), ..
            } => {
                if self
                    .entries
                    .iter()
                    .enumerate()
                    .any(|(other, entry)| other != index && entry.key == key)
                {
                    return Err("Secret key already exists");
                }
                if let Some(entry) = self.entries.get_mut(index) {
                    entry.key = key.to_string();
                    entry.value = self.value_input.clone();
                }
            }
            Mode::Edit { index: None, .. } => {
                if self.entries.iter().any(|entry| entry.key == key) {
                    return Err("Secret key already exists");
                }
                self.entries.push(Entry {
                    key: key.to_string(),
                    value: self.value_input.clone(),
                });
            }
            Mode::Browse => return Ok(()),
        }

        self.entries.sort_by_key(|a| a.key.to_lowercase());
        let selected = self
            .entries
            .iter()
            .position(|entry| entry.key == key)
            .or_else(|| (!self.entries.is_empty()).then_some(0));
        self.list.select(selected);
        self.cancel_edit();
        Ok(())
    }

    pub fn as_map(&self) -> HashMap<String, String> {
        self.entries
            .iter()
            .map(|entry| (entry.key.clone(), entry.value.clone()))
            .collect()
    }
}
