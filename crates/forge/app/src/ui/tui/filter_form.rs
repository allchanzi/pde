//! The form that edits list filters. Changes apply only through the explicit
//! `[Apply]` button; Esc leaves a text field, a second Esc discards.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use forge_core::shared::form::{Field, FieldKind, Filters};

use super::input::{Edit, LineInput};

const BUTTONS: [&str; 3] = ["Apply", "Clear", "Cancel"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormOutcome {
    None,
    Apply(Filters),
    Close,
    Help,
}

#[derive(Clone, Debug)]
pub struct FilterForm {
    pub title: String,
    /// The list the filters apply to, always written in the form.
    pub target: String,
    pub draft: Filters,
    /// Editing buffer of each text field of `draft`, in the same order.
    pub inputs: Vec<Option<LineInput>>,
    original: Filters,
    /// Fields first, then the buttons.
    pub focus: usize,
    pub inserting: bool,
    /// Open option list of a choice field and its highlighted option.
    pub dropdown: Option<usize>,
}

impl FilterForm {
    pub fn new(title: impl Into<String>, target: impl Into<String>, filters: Filters) -> Self {
        let inputs = filters
            .fields
            .iter()
            .map(|f| match &f.kind {
                FieldKind::Text(text) => Some(LineInput::new(text.as_str())),
                FieldKind::Choice { .. } => None,
            })
            .collect();
        let mut form = Self {
            title: title.into(),
            target: target.into(),
            draft: filters.clone(),
            inputs,
            original: filters,
            focus: 0,
            inserting: false,
            dropdown: None,
        };
        form.enter_field();
        form
    }

    pub fn buttons() -> &'static [&'static str] {
        &BUTTONS
    }

    fn slots(&self) -> usize {
        self.draft.fields.len() + BUTTONS.len()
    }

    pub fn field(&self) -> Option<&Field> {
        self.draft.fields.get(self.focus)
    }

    pub fn button(&self) -> Option<&'static str> {
        self.focus
            .checked_sub(self.draft.fields.len())
            .and_then(|i| BUTTONS.get(i).copied())
    }

    pub fn is_dirty(&self) -> bool {
        self.draft != self.original
    }

    /// A text field uses INSERT as soon as it gets focus.
    fn enter_field(&mut self) {
        self.inserting = self
            .field()
            .is_some_and(|f| f.is_text() && f.unsupported.is_none());
    }

    fn move_focus(&mut self, forward: bool) {
        let n = self.slots();
        self.focus = if forward {
            (self.focus + 1) % n
        } else {
            (self.focus + n - 1) % n
        };
        self.dropdown = None;
        self.enter_field();
    }

    /// j/k move between fields in FORM mode without starting to type.
    fn browse(&mut self, forward: bool) {
        self.move_focus(forward);
        self.inserting = false;
    }

    pub fn key(&mut self, key: KeyEvent) -> FormOutcome {
        if let Some(highlight) = self.dropdown {
            return self.dropdown_key(key, highlight);
        }
        match key.code {
            KeyCode::Tab => {
                self.move_focus(true);
                return FormOutcome::None;
            }
            KeyCode::BackTab => {
                self.move_focus(false);
                return FormOutcome::None;
            }
            _ => {}
        }
        if self.inserting {
            return self.insert_key(key);
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => FormOutcome::Close,
            KeyCode::Char('?') => FormOutcome::Help,
            KeyCode::Down | KeyCode::Char('j') => {
                self.browse(true);
                FormOutcome::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.browse(false);
                FormOutcome::None
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if let Some(field) = self.draft.fields.get_mut(self.focus) {
                    field.cycle(false);
                } else {
                    self.browse(false);
                }
                FormOutcome::None
            }
            KeyCode::Right | KeyCode::Char('l') => {
                if let Some(field) = self.draft.fields.get_mut(self.focus) {
                    field.cycle(true);
                } else {
                    self.browse(true);
                }
                FormOutcome::None
            }
            KeyCode::Char('i') if self.field().is_some_and(Field::is_text) => {
                self.enter_field();
                FormOutcome::None
            }
            KeyCode::Enter => self.activate(),
            _ => FormOutcome::None,
        }
    }

    fn activate(&mut self) -> FormOutcome {
        if let Some(button) = self.button() {
            return match button {
                "Apply" => FormOutcome::Apply(self.draft.clone()),
                "Clear" => FormOutcome::Apply(self.draft.defaults()),
                _ => FormOutcome::Close,
            };
        }
        match self.field() {
            Some(field) if field.unsupported.is_some() => FormOutcome::None,
            Some(Field {
                kind: FieldKind::Choice { selected, .. },
                ..
            }) => {
                self.dropdown = Some(*selected);
                FormOutcome::None
            }
            Some(_) => {
                self.enter_field();
                FormOutcome::None
            }
            None => FormOutcome::None,
        }
    }

    fn insert_key(&mut self, key: KeyEvent) -> FormOutcome {
        match key.code {
            KeyCode::Esc => self.inserting = false,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.inserting = false
            }
            // Enter in a single-line field moves to the next field.
            KeyCode::Enter => self.move_focus(true),
            _ => {
                if let (Some(Some(input)), Some(field)) = (
                    self.inputs.get_mut(self.focus),
                    self.draft.fields.get_mut(self.focus),
                ) {
                    let _: Edit = input.key(key);
                    field.kind = FieldKind::Text(input.value().to_owned());
                }
            }
        }
        FormOutcome::None
    }

    fn dropdown_key(&mut self, key: KeyEvent, highlight: usize) -> FormOutcome {
        let Some(Field {
            kind: FieldKind::Choice { options, selected },
            ..
        }) = self.draft.fields.get_mut(self.focus)
        else {
            self.dropdown = None;
            return FormOutcome::None;
        };
        let len = options.len().max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.dropdown = Some((highlight + 1).min(len - 1))
            }
            KeyCode::Up | KeyCode::Char('k') => self.dropdown = Some(highlight.saturating_sub(1)),
            KeyCode::Enter => {
                *selected = highlight;
                self.dropdown = None;
            }
            KeyCode::Esc => self.dropdown = None,
            _ => {}
        }
        FormOutcome::None
    }

    pub fn mode(&self) -> &'static str {
        if self.inserting { "INSERT" } else { "FILTER" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn filters() -> Filters {
        Filters::new(vec![
            Field::choice("state", "State", &["Open", "Closed", "All"]).shown(),
            Field::text("author", "Author"),
        ])
    }

    #[test]
    fn changes_apply_only_with_apply_button() {
        let mut form = FilterForm::new("Filters", "team/payments", filters());
        assert!(!form.inserting);
        form.key(key(KeyCode::Enter));
        form.key(key(KeyCode::Char('j')));
        form.key(key(KeyCode::Enter));
        assert_eq!(form.draft.get("state"), "Closed");
        form.key(key(KeyCode::Tab));
        assert!(form.inserting);
        for ch in "q?1/".chars() {
            assert_eq!(form.key(key(KeyCode::Char(ch))), FormOutcome::None);
        }
        assert_eq!(form.draft.get("author"), "q?1/");
        form.key(key(KeyCode::Esc));
        assert!(!form.inserting);
        assert!(form.is_dirty());
        form.key(key(KeyCode::Tab));
        assert_eq!(form.button(), Some("Apply"));
        let FormOutcome::Apply(applied) = form.key(key(KeyCode::Enter)) else {
            panic!("expected apply");
        };
        assert_eq!(applied.summary(), "CLOSED · author q?1/");
    }

    #[test]
    fn escape_from_form_discards() {
        let mut form = FilterForm::new("Filters", "x", filters());
        form.key(key(KeyCode::Char('l')));
        assert_eq!(form.key(key(KeyCode::Esc)), FormOutcome::Close);
    }

    #[test]
    fn clear_resets_to_defaults() {
        let mut f = filters();
        f.set("author", "alex");
        let mut form = FilterForm::new("Filters", "x", f);
        form.focus = 3;
        assert_eq!(form.key(key(KeyCode::Enter)), FormOutcome::Apply(filters()));
    }
}
