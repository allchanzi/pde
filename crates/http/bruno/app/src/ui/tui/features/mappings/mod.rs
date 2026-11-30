pub mod view;

use bruno_core::bruno::{Mapping, MappingTarget};
use ratatui::widgets::ListState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Source,
}

impl Field {
    fn next(self) -> Self {
        match self {
            Self::Name => Self::Source,
            Self::Source => Self::Name,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Mode {
    Browse,
    Edit { index: Option<usize>, field: Field },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Request,
    Collection,
}

pub struct State {
    pub entries: Vec<Mapping>,
    pub list: ListState,
    pub mode: Mode,
    pub scope: Scope,
    pub name_input: String,
    pub source_input: String,
    pub target: MappingTarget,
    pub persist: bool,
    pub preview: Option<String>,
    pub delete_pending: bool,
}

impl State {
    pub fn new(entries: Vec<Mapping>, scope: Scope) -> Self {
        let mut list = ListState::default();
        list.select((!entries.is_empty()).then_some(0));
        Self {
            entries,
            list,
            mode: Mode::Browse,
            scope,
            name_input: String::new(),
            source_input: String::new(),
            target: MappingTarget::Runtime,
            persist: false,
            preview: None,
            delete_pending: false,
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

    pub fn start_add(&mut self) {
        self.name_input.clear();
        self.source_input.clear();
        self.target = MappingTarget::Runtime;
        self.persist = false;
        self.preview = None;
        self.mode = Mode::Edit {
            index: None,
            field: Field::Name,
        };
    }

    pub fn start_edit(&mut self) {
        let Some(index) = self.list.selected() else {
            return;
        };
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        self.name_input = entry.name.clone();
        self.source_input = bruno_core::bruno::mapping_expr_to_string(&entry.expr);
        self.target = entry.target;
        self.persist = entry.persist;
        self.preview = None;
        self.mode = Mode::Edit {
            index: Some(index),
            field: Field::Name,
        };
    }

    pub fn delete_selected(&mut self) -> Option<String> {
        let index = self.list.selected()?;
        let removed = self.entries.get(index)?.name.clone();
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
        self.name_input.clear();
        self.source_input.clear();
        self.target = MappingTarget::Runtime;
        self.persist = false;
        self.preview = None;
    }

    pub fn current_field(&self) -> Option<Field> {
        match self.mode {
            Mode::Browse => None,
            Mode::Edit { field, .. } => Some(field),
        }
    }

    pub fn switch_field(&mut self) {
        if let Mode::Edit { field, .. } = &mut self.mode {
            *field = field.next();
        }
    }

    pub fn toggle_target(&mut self) {
        self.target = match self.target {
            MappingTarget::Runtime => MappingTarget::Environment,
            MappingTarget::Environment => MappingTarget::Runtime,
        };
        if self.target == MappingTarget::Runtime {
            self.persist = false;
        }
    }

    pub fn toggle_persist(&mut self) {
        if self.target == MappingTarget::Environment {
            self.persist = !self.persist;
        }
    }

    pub fn push_char(&mut self, ch: char) {
        match self.current_field() {
            Some(Field::Name) => self.name_input.push(ch),
            Some(Field::Source) => self.source_input.push(ch),
            None => {}
        }
    }

    pub fn backspace(&mut self) {
        match self.current_field() {
            Some(Field::Name) => {
                self.name_input.pop();
            }
            Some(Field::Source) => {
                self.source_input.pop();
            }
            None => {}
        }
    }

    pub fn save_edit(&mut self) -> Result<(), &'static str> {
        let name = self.name_input.trim();
        if name.is_empty() {
            return Err("Mapping variable name is required");
        }
        let expr = bruno_core::bruno::parse_mapping_expr(self.source_input.trim())
            .ok_or("Unsupported mapping expression")?;
        let mapping = Mapping {
            target: self.target,
            name: name.to_string(),
            persist: self.target == MappingTarget::Environment && self.persist,
            expr,
        };

        match self.mode.clone() {
            Mode::Edit {
                index: Some(index), ..
            } => {
                if self
                    .entries
                    .iter()
                    .enumerate()
                    .any(|(other, entry)| other != index && entry.name == name)
                {
                    return Err("Mapping variable already exists");
                }
                if let Some(entry) = self.entries.get_mut(index) {
                    *entry = mapping;
                }
            }
            Mode::Edit { index: None, .. } => {
                if self.entries.iter().any(|entry| entry.name == name) {
                    return Err("Mapping variable already exists");
                }
                self.entries.push(mapping);
            }
            Mode::Browse => return Ok(()),
        }

        self.entries.sort_by_key(|a| a.name.to_lowercase());
        let selected = self
            .entries
            .iter()
            .position(|entry| entry.name == name)
            .or_else(|| (!self.entries.is_empty()).then_some(0));
        self.list.select(selected);
        self.cancel_edit();
        Ok(())
    }
}
