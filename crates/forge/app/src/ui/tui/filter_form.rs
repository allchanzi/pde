//! The form that edits list filters. Changes apply only through the explicit
//! `[Apply]` button; Esc closes and discards, also from a text field (Ctrl+C only
//! leaves the field).
use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use forge_core::shared::form::{Field, FieldKind, Filters};

use super::input::{Edit, LineInput};

const BUTTONS: [&str; 3] = ["Apply", "Clear", "Cancel"];
const TEMPLATE_BUTTONS: [&str; 5] = ["Apply", "Save as", "Delete", "Clear", "Cancel"];
const TEMPLATE: &str = "template";
const NO_TEMPLATE: &str = "-";

/// Saved filters of one form: template name -> field key -> value.
pub type Templates = BTreeMap<String, BTreeMap<String, String>>;

fn template_field(saved: &Templates, selected: &str) -> Field {
    let names: Vec<&str> = std::iter::once(NO_TEMPLATE)
        .chain(saved.keys().map(String::as_str))
        .collect();
    let mut field = Field::choice(TEMPLATE, "Template", &names);
    if let FieldKind::Choice {
        options,
        selected: index,
    } = &mut field.kind
    {
        *index = options.iter().position(|o| o == selected).unwrap_or(0);
    }
    field
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormOutcome {
    None,
    Apply(Filters),
    /// A template was saved or deleted: persist `FilterForm::templates`.
    Templates,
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
    /// Saved filters, when offered; `draft` then starts with the `Template` field.
    pub templates: Option<Templates>,
    /// The name typed after `[Save as]`.
    pub naming: Option<LineInput>,
    /// What the last template action did, or why it could not.
    pub note: Option<String>,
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
            templates: None,
            naming: None,
            note: None,
        };
        form.enter_field();
        form
    }

    /// Offer saved filters: a `Template` choice on top, `[Save as]` and `[Delete]` buttons.
    /// Opens on `Template` when there are any.
    pub fn with_templates(mut self, saved: Templates) -> Self {
        let field = template_field(&saved, NO_TEMPLATE);
        self.draft.fields.insert(0, field.clone());
        self.original.fields.insert(0, field);
        self.inputs.insert(0, None);
        self.focus = if saved.is_empty() { 1 } else { 0 };
        self.templates = Some(saved);
        self.enter_field();
        self
    }

    pub fn buttons(&self) -> &'static [&'static str] {
        if self.templates.is_some() {
            &TEMPLATE_BUTTONS
        } else {
            &BUTTONS
        }
    }

    fn slots(&self) -> usize {
        self.draft.fields.len() + self.buttons().len()
    }

    fn selected_template(&self) -> Option<String> {
        self.templates.as_ref()?;
        Some(self.draft.get(TEMPLATE)).filter(|n| n != NO_TEMPLATE)
    }

    /// Filters as the list gets them, without the `Template` field.
    fn applied(&self, mut filters: Filters) -> FormOutcome {
        filters.fields.retain(|f| f.key != TEMPLATE);
        FormOutcome::Apply(filters)
    }

    fn set_template_field(&mut self, selected: &str) {
        let field = template_field(self.templates.as_ref().expect("offered"), selected);
        self.draft.fields[0] = field;
    }

    /// Fill the draft from a template and go to `[Apply]`.
    fn fill(&mut self, name: &str) {
        let Some(values) = self.templates.as_ref().and_then(|t| t.get(name)).cloned() else {
            return;
        };
        for (key, value) in &values {
            self.draft.set(key, value);
        }
        for (i, field) in self.draft.fields.iter().enumerate() {
            if let (FieldKind::Text(text), Some(slot)) = (&field.kind, self.inputs.get_mut(i)) {
                *slot = Some(LineInput::new(text.as_str()));
            }
        }
        self.focus = self.draft.fields.len();
        self.inserting = false;
    }

    fn template_button(&mut self, button: &str) -> FormOutcome {
        match (button, self.selected_template()) {
            ("Save as", current) => {
                self.naming = Some(LineInput::new(current.unwrap_or_default()));
                self.note = None;
            }
            (_, None) => self.note = Some("Pick a template in the Template field first".into()),
            (_, Some(name)) => {
                self.templates.as_mut().expect("offered").remove(&name);
                self.set_template_field(NO_TEMPLATE);
                self.note = Some(format!("Deleted template {name}"));
                return FormOutcome::Templates;
            }
        }
        FormOutcome::None
    }

    fn naming_key(&mut self, key: KeyEvent) -> FormOutcome {
        let input = self.naming.as_mut().expect("naming");
        match key.code {
            KeyCode::Esc => self.naming = None,
            KeyCode::Enter => {
                let name = input.value().trim().to_owned();
                if name.is_empty() || name == NO_TEMPLATE {
                    self.note = Some("Type a name for the template".into());
                    return FormOutcome::None;
                }
                self.naming = None;
                let values = self
                    .draft
                    .fields
                    .iter()
                    .filter(|f| f.key != TEMPLATE)
                    .map(|f| (f.key.to_owned(), f.value()))
                    .collect();
                let replaced = self
                    .templates
                    .as_mut()
                    .expect("offered")
                    .insert(name.clone(), values)
                    .is_some();
                self.set_template_field(&name);
                self.note = Some(format!(
                    "{} template {name}",
                    if replaced { "Updated" } else { "Saved" }
                ));
                return FormOutcome::Templates;
            }
            _ => {
                let _: Edit = input.key(key);
            }
        }
        FormOutcome::None
    }

    pub fn field(&self) -> Option<&Field> {
        self.draft.fields.get(self.focus)
    }

    pub fn button(&self) -> Option<&'static str> {
        self.focus
            .checked_sub(self.draft.fields.len())
            .and_then(|i| self.buttons().get(i).copied())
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
        if self.naming.is_some() {
            return self.naming_key(key);
        }
        let before = self.selected_template();
        let outcome = self.form_key(key);
        let after = self.selected_template();
        if after != before
            && let Some(name) = after
        {
            self.fill(&name);
        }
        outcome
    }

    fn form_key(&mut self, key: KeyEvent) -> FormOutcome {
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
                "Apply" => self.applied(self.draft.clone()),
                "Clear" => self.applied(self.draft.defaults()),
                "Save as" | "Delete" => self.template_button(button),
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
            KeyCode::Esc => return FormOutcome::Close,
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
        if self.inserting || self.naming.is_some() {
            "INSERT"
        } else {
            "FILTER"
        }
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
        form.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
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
    fn templates_save_fill_apply_and_delete() {
        let mut form = FilterForm::new("Filters", "x", filters()).with_templates(Templates::new());
        assert_eq!(
            form.field().map(|f| f.key),
            Some("state"),
            "none saved: opens on State"
        );
        form.key(key(KeyCode::Char('l'))); // Closed
        form.focus = form.draft.fields.len() + 1; // [Save as]
        form.key(key(KeyCode::Enter));
        for ch in "closed q".chars() {
            form.key(key(KeyCode::Char(ch)));
        }
        assert_eq!(form.key(key(KeyCode::Enter)), FormOutcome::Templates);
        let saved = form.templates.clone().unwrap();
        assert_eq!(saved["closed q"]["state"], "Closed");

        let mut form = FilterForm::new("Filters", "x", filters()).with_templates(saved);
        assert_eq!(form.field().map(|f| f.key), Some("template"));
        form.key(key(KeyCode::Char('l')));
        assert_eq!(form.button(), Some("Apply"), "picking goes to Apply");
        let FormOutcome::Apply(applied) = form.key(key(KeyCode::Enter)) else {
            panic!("expected apply");
        };
        assert_eq!(
            applied.summary(),
            "CLOSED",
            "no Template field reaches the list"
        );

        form.focus = form.draft.fields.len() + 2; // [Delete]
        assert_eq!(form.key(key(KeyCode::Enter)), FormOutcome::Templates);
        assert!(form.templates.as_ref().unwrap().is_empty());
    }

    #[test]
    fn one_esc_closes_from_a_text_field() {
        let mut form = FilterForm::new("Filters", "x", filters());
        form.key(key(KeyCode::Tab));
        assert!(form.inserting);
        form.key(key(KeyCode::Char('a')));
        assert_eq!(form.key(key(KeyCode::Esc)), FormOutcome::Close);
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
