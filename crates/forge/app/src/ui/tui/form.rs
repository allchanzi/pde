//! The form that edits an action [`Spec`]. Nothing is written until Enter on
//! the named commit button; confirmations focus Cancel first and only accept a
//! fresh key press. Text fields are edited in [`LineInput`] / [`TextArea`]
//! buffers that write their value back into the spec's field after every key.
use std::collections::BTreeMap;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use forge_core::shared::action::{ARM_DELAY, Field, Kind, Spec, Style, Values};
use forge_core::shared::doc::TextLine;

use super::input::LineInput;
use super::textarea::TextArea;

/// Editing buffer of one field: cursor and text of a text field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Editor {
    None,
    Line(LineInput),
    Area(TextArea),
}

impl Editor {
    fn of(field: &Field) -> Self {
        match &field.kind {
            Kind::Text(text) => Self::Line(LineInput::new(text.as_str())),
            Kind::Multiline(text) => Self::Area(TextArea::new(text)),
            _ => Self::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Edit,
    Review(Vec<TextLine>),
    /// Esc with changes: `[Keep editing] [Save draft] [Discard]`.
    Closing {
        focus: usize,
    },
    Submitting,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormEvent {
    None,
    Close,
    /// Close and forget the stored draft too.
    Discard,
    SaveDraftAndClose,
    RequestReview,
    Commit,
    Help,
    /// `E` on a multi-line field: edit it in $VISUAL/$EDITOR.
    ExternalEditor(usize),
}

pub struct Form {
    pub spec: Spec,
    /// One buffer per field of `spec`, in the same order.
    pub editors: Vec<Editor>,
    original: Vec<String>,
    /// Fields first, then the buttons of the current stage.
    pub focus: usize,
    pub inserting: bool,
    pub dropdown: Option<usize>,
    /// Open value picker: highlighted option and the values before opening.
    pub picker: Option<(usize, Vec<bool>)>,
    pub stage: Stage,
    pub error: Option<String>,
    pub notice: Option<String>,
    armed_at: Instant,
}

impl Form {
    pub fn new(spec: Spec) -> Self {
        let original = spec.fields.iter().map(Field::value).collect();
        let editors = spec.fields.iter().map(Editor::of).collect();
        let mut form = Self {
            spec,
            editors,
            original,
            focus: 0,
            inserting: false,
            dropdown: None,
            picker: None,
            stage: Stage::Edit,
            error: None,
            notice: None,
            armed_at: Instant::now() + ARM_DELAY,
        };
        form.focus = match form.spec.style {
            // Cancel is always the first focus of a confirmation.
            Style::Confirm => form.spec.fields.len(),
            Style::Write => form.first_field().unwrap_or(form.spec.fields.len()),
        };
        form.enter_field();
        form
    }

    fn first_field(&self) -> Option<usize> {
        self.spec.fields.iter().position(Field::focusable)
    }

    pub fn arm(&mut self) {
        self.armed_at = Instant::now() + ARM_DELAY;
    }

    fn armed(&self) -> bool {
        Instant::now() >= self.armed_at
    }

    pub fn buttons(&self) -> Vec<String> {
        match &self.stage {
            Stage::Review(_) => vec!["Back".into(), self.spec.commit.clone()],
            Stage::Closing { .. } if self.spec.draft.is_some() => {
                vec!["Keep editing".into(), "Save draft".into(), "Discard".into()]
            }
            Stage::Closing { .. } => vec!["Keep editing".into(), "Discard".into()],
            _ if self.spec.style == Style::Write && self.spec.review.is_some() => {
                vec!["Cancel".into(), "Review".into()]
            }
            _ => vec!["Cancel".into(), self.spec.commit.clone()],
        }
    }

    /// The focused button of the edit stage, if any.
    pub fn button(&self) -> Option<String> {
        self.focus
            .checked_sub(self.spec.fields.len())
            .and_then(|i| self.buttons().get(i).cloned())
    }

    pub fn field(&self) -> Option<&Field> {
        self.spec.fields.get(self.focus)
    }

    pub fn values(&self) -> Values {
        self.spec.values()
    }

    pub fn is_dirty(&self) -> bool {
        self.spec
            .fields
            .iter()
            .zip(&self.original)
            .any(|(f, o)| !matches!(f.kind, Kind::Info(_)) && f.value() != *o)
    }

    /// Fields that may be stored in a draft.
    pub fn draft_values(&self) -> BTreeMap<String, String> {
        self.spec
            .fields
            .iter()
            .filter(|f| !f.key.is_empty() && !f.sensitive && !matches!(f.kind, Kind::Info(_)))
            .map(|f| (f.key.to_owned(), f.value()))
            .collect()
    }

    pub fn restore(&mut self, values: &BTreeMap<String, String>) {
        for (field, editor) in self.spec.fields.iter_mut().zip(&mut self.editors) {
            if let Some(value) = values.get(field.key).filter(|_| !field.sensitive) {
                field.set_value(value);
                *editor = Editor::of(field);
            }
        }
        self.notice = Some("Draft restored".into());
    }

    pub fn set_field_text(&mut self, index: usize, text: &str) {
        if let Some(field) = self.spec.fields.get_mut(index) {
            field.set_value(text);
            self.editors[index] = Editor::of(field);
        }
    }

    fn enter_field(&mut self) {
        self.inserting = self.field().is_some_and(|f| f.is_text() && f.focusable());
    }

    fn slots(&self) -> usize {
        self.spec.fields.len() + self.buttons().len()
    }

    fn move_focus(&mut self, forward: bool) {
        let n = self.slots();
        for _ in 0..n {
            self.focus = if forward {
                (self.focus + 1) % n
            } else {
                (self.focus + n - 1) % n
            };
            if self.field().is_none_or(Field::focusable) {
                break;
            }
        }
        self.dropdown = None;
        self.enter_field();
    }

    /// j/k move between fields in FORM mode without starting to type.
    fn browse(&mut self, forward: bool) {
        self.move_focus(forward);
        self.inserting = false;
    }

    /// Required fields and typed confirmation; the reason when not satisfied.
    fn validate(&self) -> Result<(), String> {
        self.spec.validate(&self.values())
    }

    pub fn show_review(&mut self, lines: Vec<TextLine>) {
        self.stage = Stage::Review(lines);
        self.notice = None;
        self.focus = self.spec.fields.len();
        self.inserting = false;
        self.error = None;
        self.arm();
    }

    /// Back to editing with a reason (validation, conflict, failure).
    pub fn back_to_edit(&mut self, error: Option<String>) {
        self.stage = Stage::Edit;
        self.error = error;
        self.notice = None;
        self.focus = match self.spec.style {
            Style::Confirm => self.spec.fields.len(),
            Style::Write => self.first_field().unwrap_or(self.spec.fields.len()),
        };
        self.inserting = false;
        self.arm();
    }

    pub fn mode(&self) -> &'static str {
        match self.stage {
            Stage::Review(_) => "REVIEW",
            Stage::Submitting => "WORKING",
            Stage::Closing { .. } => "CONFIRM",
            Stage::Edit if self.inserting => "INSERT",
            Stage::Edit if self.spec.style == Style::Confirm => "CONFIRM",
            Stage::Edit => "FORM",
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> FormEvent {
        // A held key repeats; repeats never press a button.
        if key.kind == KeyEventKind::Repeat && key.code == KeyCode::Enter {
            return FormEvent::None;
        }
        match self.stage.clone() {
            Stage::Submitting => FormEvent::None,
            Stage::Closing { focus } => self.closing_key(key, focus),
            Stage::Review(_) => self.review_key(key),
            Stage::Edit => self.edit_key(key),
        }
    }

    fn closing_key(&mut self, key: KeyEvent, focus: usize) -> FormEvent {
        let buttons = self.buttons();
        let n = buttons.len();
        match key.code {
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('j') => {
                self.stage = Stage::Closing {
                    focus: (focus + 1) % n,
                };
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('k') => {
                self.stage = Stage::Closing {
                    focus: (focus + n - 1) % n,
                };
            }
            KeyCode::Esc => self.stage = Stage::Edit,
            KeyCode::Enter => match buttons[focus].as_str() {
                "Save draft" => return FormEvent::SaveDraftAndClose,
                "Discard" => return FormEvent::Discard,
                _ => self.stage = Stage::Edit,
            },
            _ => {}
        }
        FormEvent::None
    }

    fn review_key(&mut self, key: KeyEvent) -> FormEvent {
        match key.code {
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                let first = self.spec.fields.len();
                self.focus = if self.focus == first {
                    first + 1
                } else {
                    first
                };
            }
            KeyCode::Esc | KeyCode::Char('q') => self.back_to_edit(None),
            KeyCode::Char('?') => return FormEvent::Help,
            KeyCode::Enter => match self.button().as_deref() {
                Some("Back") | None => self.back_to_edit(None),
                Some(_) if self.armed() => return FormEvent::Commit,
                Some(_) => {}
            },
            _ => {}
        }
        FormEvent::None
    }

    fn edit_key(&mut self, key: KeyEvent) -> FormEvent {
        if let Some((highlight, backup)) = self.picker.clone() {
            return self.picker_key(key, highlight, backup);
        }
        if let Some(highlight) = self.dropdown {
            self.dropdown_key(key, highlight);
            return FormEvent::None;
        }
        match key.code {
            KeyCode::Tab => {
                self.move_focus(true);
                return FormEvent::None;
            }
            KeyCode::BackTab => {
                self.move_focus(false);
                return FormEvent::None;
            }
            _ => {}
        }
        if self.inserting {
            let ctrl_c =
                key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
            if key.code == KeyCode::Esc || ctrl_c {
                self.inserting = false;
                return FormEvent::None;
            }
            let focus = self.focus;
            match self.editors.get_mut(focus) {
                Some(Editor::Line(input)) => {
                    if key.code == KeyCode::Enter {
                        self.move_focus(true);
                    } else {
                        input.key(key);
                        self.spec.fields[focus].set_value(input.value());
                    }
                }
                Some(Editor::Area(area)) => {
                    area.key(key);
                    self.spec.fields[focus].set_value(&area.text());
                }
                _ => self.inserting = false,
            }
            self.error = None;
            return FormEvent::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_request(),
            KeyCode::Char('?') => FormEvent::Help,
            KeyCode::Down | KeyCode::Char('j') => {
                self.browse(true);
                FormEvent::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.browse(false);
                FormEvent::None
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Right | KeyCode::Char('l') => {
                let forward = matches!(key.code, KeyCode::Right | KeyCode::Char('l'));
                match self.spec.fields.get_mut(self.focus).map(|f| &mut f.kind) {
                    Some(Kind::Choice { options, selected }) => {
                        let n = options.len().max(1);
                        *selected = if forward {
                            (*selected + 1) % n
                        } else {
                            (*selected + n - 1) % n
                        };
                    }
                    Some(Kind::Toggle(on)) => *on = !*on,
                    Some(_) => {}
                    None => self.browse(forward),
                }
                FormEvent::None
            }
            KeyCode::Char('i') if self.field().is_some_and(Field::is_text) => {
                self.enter_field();
                FormEvent::None
            }
            KeyCode::Char('E')
                if matches!(self.field().map(|f| &f.kind), Some(Kind::Multiline(_))) =>
            {
                FormEvent::ExternalEditor(self.focus)
            }
            KeyCode::Char(' ') => {
                self.activate_field();
                FormEvent::None
            }
            KeyCode::Enter => self.activate(),
            _ => FormEvent::None,
        }
    }

    fn close_request(&mut self) -> FormEvent {
        if self.is_dirty() {
            self.stage = Stage::Closing { focus: 0 };
            FormEvent::None
        } else {
            FormEvent::Close
        }
    }

    fn activate_field(&mut self) {
        let focus = self.focus;
        match self.spec.fields.get_mut(focus).map(|f| &mut f.kind) {
            Some(Kind::Choice { selected, .. }) => self.dropdown = Some(*selected),
            Some(Kind::Toggle(on)) => *on = !*on,
            Some(Kind::Multi { chosen, .. }) => self.picker = Some((0, chosen.clone())),
            Some(Kind::Text(_) | Kind::Multiline(_)) => self.enter_field(),
            _ => {}
        }
    }

    fn activate(&mut self) -> FormEvent {
        let Some(button) = self.button() else {
            self.activate_field();
            return FormEvent::None;
        };
        match button.as_str() {
            "Cancel" => self.close_request(),
            "Review" => match self.validate() {
                Ok(()) => FormEvent::RequestReview,
                Err(reason) => {
                    self.error = Some(reason);
                    FormEvent::None
                }
            },
            _ => match self.validate() {
                Ok(()) if self.armed() => FormEvent::Commit,
                Ok(()) => FormEvent::None,
                Err(reason) => {
                    self.error = Some(reason);
                    FormEvent::None
                }
            },
        }
    }

    fn picker_key(&mut self, key: KeyEvent, highlight: usize, backup: Vec<bool>) -> FormEvent {
        let focus = self.focus;
        let Some(Kind::Multi { options, chosen }) =
            self.spec.fields.get_mut(focus).map(|f| &mut f.kind)
        else {
            self.picker = None;
            return FormEvent::None;
        };
        let n = options.len().max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.picker = Some(((highlight + 1).min(n - 1), backup))
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.picker = Some((highlight.saturating_sub(1), backup))
            }
            // Space marks a value of this one object.
            KeyCode::Char(' ') => {
                if let Some(c) = chosen.get_mut(highlight) {
                    *c = !*c;
                }
            }
            KeyCode::Enter => self.picker = None,
            KeyCode::Esc => {
                *chosen = backup;
                self.picker = None;
            }
            _ => {}
        }
        FormEvent::None
    }

    fn dropdown_key(&mut self, key: KeyEvent, highlight: usize) {
        let focus = self.focus;
        let Some(Kind::Choice { options, selected }) =
            self.spec.fields.get_mut(focus).map(|f| &mut f.kind)
        else {
            self.dropdown = None;
            return;
        };
        let n = options.len().max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.dropdown = Some((highlight + 1).min(n - 1)),
            KeyCode::Up | KeyCode::Char('k') => self.dropdown = Some(highlight.saturating_sub(1)),
            KeyCode::Enter => {
                *selected = highlight;
                self.dropdown = None;
            }
            KeyCode::Esc => self.dropdown = None,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use forge_core::shared::action::{Executor, Outcome, Reviewer};

    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn noop() -> Executor {
        Arc::new(|_, _| Ok(Outcome::done("ok")))
    }

    fn comment_form() -> Form {
        let review: Reviewer =
            Arc::new(|v: &Values| Ok(vec![TextLine::new(v.get("body").to_owned())]));
        Form::new(
            Spec::new("Comment", Style::Write, "Publish", noop())
                .field(Field::multiline("body", "Comment", "").required())
                .review(review)
                .draft("k"),
        )
    }

    fn type_text(form: &mut Form, text: &str) {
        for ch in text.chars() {
            form.key(key(KeyCode::Char(ch)));
        }
    }

    #[test]
    fn text_with_shortcuts_and_enter_stays_text() {
        let mut form = comment_form();
        assert!(form.inserting);
        type_text(&mut form, "j/k q /retry? 123");
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::None);
        assert_eq!(form.values().get("body"), "j/k q /retry? 123\n");
        form.key(key(KeyCode::Esc));
        assert_eq!(form.mode(), "FORM");
        assert_eq!(form.values().get("body"), "j/k q /retry? 123\n");
    }

    #[test]
    fn review_then_commit_needs_named_button() {
        let mut form = comment_form();
        type_text(&mut form, "hello");
        form.key(key(KeyCode::Esc));
        form.key(key(KeyCode::Tab));
        assert_eq!(form.button().as_deref(), Some("Cancel"));
        form.key(key(KeyCode::Tab));
        assert_eq!(form.button().as_deref(), Some("Review"));
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::RequestReview);
        form.show_review(vec![]);
        assert_eq!(form.button().as_deref(), Some("Back"));
        // Enter on the default button only goes back.
        form.key(key(KeyCode::Enter));
        assert_eq!(form.stage, Stage::Edit);
    }

    #[test]
    fn confirmation_focuses_cancel_and_waits_for_a_fresh_press() {
        let mut form = Form::new(Spec::new("Merge", Style::Confirm, "Merge PR #42", noop()));
        assert_eq!(form.button().as_deref(), Some("Cancel"));
        form.key(key(KeyCode::Tab));
        assert_eq!(form.button().as_deref(), Some("Merge PR #42"));
        // Immediately after opening the commit button is not armed.
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::None);
        let mut repeat = key(KeyCode::Enter);
        repeat.kind = KeyEventKind::Repeat;
        form.armed_at = Instant::now();
        assert_eq!(form.key(repeat), FormEvent::None);
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::Commit);
    }

    #[test]
    fn j_moves_between_fields_without_typing() {
        let mut form = Form::new(
            Spec::new("Edit", Style::Write, "Save", noop())
                .field(Field::text("title", "Title", "x"))
                .field(Field::multiline("body", "Body", "")),
        );
        assert!(form.inserting);
        form.key(key(KeyCode::Esc));
        form.key(key(KeyCode::Char('j')));
        assert_eq!(form.focus, 1);
        assert!(!form.inserting);
        form.key(key(KeyCode::Char('j')));
        assert_eq!(form.values().get("body"), "");
        // Tab into a text field starts INSERT, as the specification asks.
        form.key(key(KeyCode::BackTab));
        assert!(form.inserting);
    }

    #[test]
    fn dirty_close_offers_draft() {
        let mut form = comment_form();
        type_text(&mut form, "x");
        form.key(key(KeyCode::Esc));
        assert_eq!(form.key(key(KeyCode::Esc)), FormEvent::None);
        assert_eq!(form.stage, Stage::Closing { focus: 0 });
        assert_eq!(
            form.buttons(),
            vec!["Keep editing", "Save draft", "Discard"]
        );
        form.key(key(KeyCode::Tab));
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::SaveDraftAndClose);
        form.stage = Stage::Closing { focus: 2 };
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::Discard);
    }

    #[test]
    fn label_picker_toggles_values_and_escape_reverts() {
        let mut form = Form::new(Spec::new("Edit", Style::Write, "Save", noop()).field(
            Field::multi(
                "labels",
                "Labels",
                vec!["bug".into(), "docs".into()],
                &["bug".into()],
            ),
        ));
        form.key(key(KeyCode::Enter));
        form.key(key(KeyCode::Char('j')));
        form.key(key(KeyCode::Char(' ')));
        form.key(key(KeyCode::Esc));
        assert_eq!(form.values().get("labels"), "bug");
        form.key(key(KeyCode::Enter));
        form.key(key(KeyCode::Char('j')));
        form.key(key(KeyCode::Char(' ')));
        form.key(key(KeyCode::Enter));
        assert_eq!(form.values().get("labels"), "bug,docs");
    }

    #[test]
    fn typed_confirmation_blocks_commit() {
        let mut form = Form::new(
            Spec::new("Delete", Style::Confirm, "Delete version 1", noop())
                .field(Field::text("confirm", "Type image name", ""))
                .typed("api"),
        );
        form.armed_at = Instant::now();
        form.focus = 2;
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::None);
        assert_eq!(form.error.as_deref(), Some("Type api to confirm"));
        form.set_field_text(0, "api");
        assert_eq!(form.key(key(KeyCode::Enter)), FormEvent::Commit);
    }
}
