use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};

use tuikit::PickerSearch;

use super::{input::LineInput, theme};

pub enum Kind {
    Text(LineInput),
    Choice { options: Vec<String>, index: usize },
}

pub struct Field {
    pub label: String,
    pub kind: Kind,
}

impl Field {
    pub fn text(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: Kind::Text(LineInput::new(value)),
        }
    }
    pub fn choice(label: impl Into<String>, options: Vec<String>, selected: &str) -> Self {
        let index = options.iter().position(|o| o == selected).unwrap_or(0);
        Self {
            label: label.into(),
            kind: Kind::Choice { options, index },
        }
    }
    pub fn value(&self) -> String {
        match &self.kind {
            Kind::Text(input) => input.text.clone(),
            Kind::Choice { options, index } => options.get(*index).cloned().unwrap_or_default(),
        }
    }
}

/// The open list of a choice field: the PDE branch picker's keys (`j/k`, `gg/G`, `/`, `n/N`).
#[derive(Default)]
struct Dropdown {
    selected: usize,
    search: PickerSearch,
    pending_g: bool,
}

/// Saved filters of one form: template name -> field label -> value.
pub type Templates = BTreeMap<String, BTreeMap<String, String>>;

const NO_TEMPLATE: &str = "-";
const TEMPLATE: &str = "Template";
const SAVE: &str = "Save as";
const DELETE: &str = "Delete";

fn template_names(saved: &Templates) -> Vec<String> {
    std::iter::once(NO_TEMPLATE.to_owned())
        .chain(saved.keys().cloned())
        .collect()
}

pub enum Outcome {
    Keep,
    Close,
    Button(&'static str),
    /// A template was saved or deleted: persist `Form::templates`.
    Templates,
}

/// A form: text fields start in INSERT, Esc leaves to FORM, the next Esc closes.
/// Only Enter on a named button acts; Enter in a field moves to the next one.
pub struct Form {
    pub title: String,
    pub target: String,
    pub fields: Vec<Field>,
    pub note: String,
    pub error: Option<String>,
    buttons: Vec<&'static str>,
    focus: usize,
    pub editing: bool,
    initial: Vec<String>,
    guard_dirty: bool,
    asking_discard: Option<bool>, // Some(focus on Discard)
    dropdown: Option<Dropdown>,
    /// Saved filters, when the form offers them; field 0 is then `Template`.
    templates: Option<Templates>,
    /// The name typed after `[Save as]`.
    naming: Option<LineInput>,
}

impl Form {
    pub fn new(
        title: impl Into<String>,
        target: impl Into<String>,
        fields: Vec<Field>,
        buttons: Vec<&'static str>,
    ) -> Self {
        let initial = fields.iter().map(Field::value).collect();
        let mut form = Self {
            title: title.into(),
            target: target.into(),
            fields,
            note: String::new(),
            error: None,
            buttons,
            focus: 0,
            editing: false,
            initial,
            guard_dirty: false,
            asking_discard: None,
            dropdown: None,
            templates: None,
            naming: None,
        };
        form.set_focus(0);
        form
    }

    /// Ask before closing when the user typed something. Kept identical in ntui, which uses it.
    #[allow(dead_code)]
    pub fn guard_dirty(mut self) -> Self {
        self.guard_dirty = true;
        self
    }

    /// Field indices the caller uses skip the `Template` field.
    fn base(&self) -> usize {
        usize::from(self.templates.is_some())
    }

    #[allow(dead_code)] // sentui opens a form on a given field
    pub fn focus_field(mut self, index: usize) -> Self {
        self.set_focus(index + self.base());
        self
    }

    pub fn value(&self, index: usize) -> String {
        self.fields
            .get(index + self.base())
            .map(Field::value)
            .unwrap_or_default()
    }

    #[allow(dead_code)] // ntui rebuilds operator choices through it
    pub fn field_mut(&mut self, index: usize) -> Option<&mut Field> {
        let base = self.base();
        self.fields.get_mut(index + base)
    }

    /// Offer saved filters: a `Template` field on top and `[Save as]` `[Delete]` before the
    /// last button. Opens on `Template` when there are any, else on the first field.
    pub fn with_templates(mut self, saved: Templates) -> Self {
        let has_any = !saved.is_empty();
        self.fields.insert(
            0,
            Field::choice(TEMPLATE, template_names(&saved), NO_TEMPLATE),
        );
        self.templates = Some(saved);
        let at = self.buttons.len().saturating_sub(1);
        self.buttons.splice(at..at, [SAVE, DELETE]);
        self.initial.insert(0, NO_TEMPLATE.into());
        self.set_focus(if has_any { 0 } else { 1 });
        self
    }

    pub fn templates(&self) -> Option<&Templates> {
        self.templates.as_ref()
    }

    /// Current values by label, without the `Template` field.
    fn values(&self) -> BTreeMap<String, String> {
        self.fields[self.base()..]
            .iter()
            .map(|f| (f.label.clone(), f.value()))
            .collect()
    }

    /// Fill fields by label; a choice value the list lacks (another project's environment) is added.
    fn fill(&mut self, values: &BTreeMap<String, String>) {
        let base = self.base();
        for field in &mut self.fields[base..] {
            let Some(value) = values.get(&field.label) else {
                continue;
            };
            match &mut field.kind {
                Kind::Text(input) => *input = LineInput::new(value.clone()),
                Kind::Choice { options, index } => {
                    *index = options.iter().position(|o| o == value).unwrap_or_else(|| {
                        options.push(value.clone());
                        options.len() - 1
                    });
                }
            }
        }
    }

    fn selected_template(&self) -> Option<String> {
        let name = self.fields.first()?.value();
        (self.templates.is_some() && name != NO_TEMPLATE).then_some(name)
    }

    fn reload_template_field(&mut self, selected: &str) {
        let names = template_names(self.templates.as_ref().expect("offered"));
        self.fields[0] = Field::choice(TEMPLATE, names, selected);
    }

    fn template_button(&mut self, button: &'static str) -> Outcome {
        match (button, self.selected_template()) {
            (SAVE, current) => {
                self.naming = Some(LineInput::new(current.unwrap_or_default()));
                self.error = None;
                Outcome::Keep
            }
            (_, None) => {
                self.error = Some("Pick a template in the Template field first".into());
                Outcome::Keep
            }
            (_, Some(name)) => {
                self.templates.as_mut().expect("offered").remove(&name);
                self.reload_template_field(NO_TEMPLATE);
                self.error = None;
                self.note = format!("Deleted template {name}");
                Outcome::Templates
            }
        }
    }

    fn naming_key(&mut self, key: KeyEvent) -> Outcome {
        let input = self.naming.as_mut().expect("naming");
        match key.code {
            KeyCode::Esc => self.naming = None,
            KeyCode::Enter => {
                let name = input.text.trim().to_owned();
                if name.is_empty() || name == NO_TEMPLATE {
                    self.error = Some("Type a name for the template".into());
                    return Outcome::Keep;
                }
                self.naming = None;
                let values = self.values();
                let replaced = self
                    .templates
                    .as_mut()
                    .expect("offered")
                    .insert(name.clone(), values)
                    .is_some();
                self.reload_template_field(&name);
                self.error = None;
                self.note = format!(
                    "{} template {name}",
                    if replaced { "Updated" } else { "Saved" }
                );
                return Outcome::Templates;
            }
            _ => {
                input.key(key);
            }
        }
        Outcome::Keep
    }

    pub fn dirty(&self) -> bool {
        self.fields
            .iter()
            .map(Field::value)
            .ne(self.initial.iter().cloned())
    }

    pub fn mode(&self) -> &'static str {
        if self.naming.is_some() {
            return "INSERT";
        }
        match &self.dropdown {
            Some(d) if d.search.input().is_some() => "SEARCH",
            Some(_) => "SELECT",
            None if self.editing => "INSERT",
            None => "FORM",
        }
    }

    /// Footer hint for the focused part of the form.
    pub fn hint(&self) -> &'static str {
        if self.naming.is_some() {
            return "Type template name  [Enter] Save  [Esc] Cancel";
        }
        match &self.dropdown {
            Some(d) if d.search.input().is_some() => "Type search  [Enter] Find  [Esc] Close list",
            Some(_) => {
                "[Enter] Pick  [j/k] Move  [gg/G] First/last  [/] Search  [n/N] Match  [Esc] Close"
            }
            None => match self.fields.get(self.focus).map(|f| &f.kind) {
                Some(Kind::Choice { .. }) => {
                    "[Enter/Ctrl+F] Choose from list  [h/l] Previous/next  [Tab] Next field  [Esc] Close"
                }
                _ if self.guard_dirty => {
                    "[Tab] Next field  [Esc] Leave field / close  [Enter] on a button acts"
                }
                _ => "[Tab] Next field  [Esc] Close  [Enter] on a button acts",
            },
        }
    }

    /// Keys while the dropdown is open; picking sets the value and moves to the next field.
    fn dropdown_key(&mut self, key: KeyEvent) {
        let Some(Kind::Choice { options, index }) =
            self.fields.get_mut(self.focus).map(|f| &mut f.kind)
        else {
            self.dropdown = None;
            return;
        };
        let d = self.dropdown.as_mut().expect("open");
        let pending_g = std::mem::take(&mut d.pending_g);
        if d.search.handle_key(key.code, &mut d.selected, options) {
            return;
        }
        let last = options.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.dropdown = None,
            KeyCode::Char('g') if !pending_g => d.pending_g = true,
            KeyCode::Char('g') | KeyCode::Home => d.selected = 0,
            KeyCode::Char('G') | KeyCode::End => d.selected = last,
            KeyCode::Char('j') | KeyCode::Down => d.selected = (d.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => d.selected = d.selected.saturating_sub(1),
            KeyCode::Enter => {
                if !options.is_empty() {
                    *index = d.selected;
                }
                self.dropdown = None;
                self.set_focus(self.focus + 1);
            }
            _ => {}
        }
    }

    fn total(&self) -> usize {
        self.fields.len() + self.buttons.len()
    }

    fn set_focus(&mut self, index: usize) {
        self.focus = index.min(self.total().saturating_sub(1));
        self.editing = matches!(
            self.fields.get(self.focus).map(|f| &f.kind),
            Some(Kind::Text(_))
        );
    }

    fn close(&mut self) -> Outcome {
        if self.guard_dirty && self.dirty() {
            self.asking_discard = Some(false);
            Outcome::Keep
        } else {
            Outcome::Close
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        if let Some(on_discard) = self.asking_discard {
            match key.code {
                KeyCode::Enter if on_discard => return Outcome::Close,
                KeyCode::Enter | KeyCode::Esc => self.asking_discard = None,
                KeyCode::Tab
                | KeyCode::BackTab
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Char('h' | 'l') => self.asking_discard = Some(!on_discard),
                _ => {}
            }
            return Outcome::Keep;
        }
        if self.naming.is_some() {
            return self.naming_key(key);
        }
        let template = self.selected_template();
        let outcome = self.form_key(key);
        // Picking a template fills the fields and goes to the last button (Apply).
        let picked = self.selected_template();
        if picked != template
            && let Some(values) = picked.and_then(|n| self.templates.as_ref()?.get(&n).cloned())
        {
            self.fill(&values);
            self.set_focus(self.total() - 1);
        }
        outcome
    }

    fn form_key(&mut self, key: KeyEvent) -> Outcome {
        if self.dropdown.is_some() {
            self.dropdown_key(key);
            return Outcome::Keep;
        }
        let total = self.total();
        match key.code {
            KeyCode::Tab => {
                self.set_focus((self.focus + 1) % total);
                return Outcome::Keep;
            }
            KeyCode::BackTab => {
                self.set_focus((self.focus + total - 1) % total);
                return Outcome::Keep;
            }
            _ => {}
        }
        let editing = self.editing;
        match self.fields.get_mut(self.focus).map(|f| &mut f.kind) {
            Some(Kind::Text(input)) if editing => match key.code {
                // One Esc closes the popup; a form guarding a draft first leaves the field.
                KeyCode::Esc if self.guard_dirty => self.editing = false,
                KeyCode::Esc => return self.close(),
                KeyCode::Enter => self.set_focus(self.focus + 1),
                _ => {
                    input.key(key);
                }
            },
            Some(Kind::Text(_)) => match key.code {
                KeyCode::Enter | KeyCode::Char('i') => self.editing = true,
                KeyCode::Esc => return self.close(),
                _ => self.move_focus(key),
            },
            Some(Kind::Choice { options, index }) => match key.code {
                KeyCode::Left | KeyCode::Char('h') if !options.is_empty() => {
                    *index = (*index + options.len() - 1) % options.len()
                }
                KeyCode::Right | KeyCode::Char('l' | ' ') if !options.is_empty() => {
                    *index = (*index + 1) % options.len()
                }
                KeyCode::Enter => {
                    self.dropdown = Some(Dropdown {
                        selected: *index,
                        ..Dropdown::default()
                    })
                }
                KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.dropdown = Some(Dropdown {
                        selected: *index,
                        ..Dropdown::default()
                    })
                }
                KeyCode::Esc => return self.close(),
                _ => self.move_focus(key),
            },
            None => match key.code {
                KeyCode::Enter => {
                    let button = self.buttons[self.focus - self.fields.len()];
                    if self.templates.is_some() && matches!(button, SAVE | DELETE) {
                        return self.template_button(button);
                    }
                    return Outcome::Button(button);
                }
                KeyCode::Esc => return self.close(),
                KeyCode::Left | KeyCode::Char('h') if self.focus > self.fields.len() => {
                    self.set_focus(self.focus - 1)
                }
                KeyCode::Right | KeyCode::Char('l') => self.set_focus(self.focus + 1),
                _ => self.move_focus(key),
            },
        }
        Outcome::Keep
    }

    fn move_focus(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.set_focus(self.focus + 1),
            KeyCode::Up | KeyCode::Char('k') => self.set_focus(self.focus.saturating_sub(1)),
            _ => {}
        }
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let width = area.width.saturating_sub(2).min(72);
        let note_rows = self.note.lines().count() as u16;
        let height = (self.fields.len() as u16
            + 6
            + note_rows
            + u16::from(self.error.is_some())
            + u16::from(self.naming.is_some()))
        .min(area.height);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = Block::bordered()
            .title(format!(" {} - {} ", self.mode(), self.title))
            .border_style(theme::cursor().bg(theme::BASE));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);

        let label_width = self.fields.iter().map(|f| f.label.len()).max().unwrap_or(0) + 1;
        let value_width = (inner.width as usize).saturating_sub(label_width + 4);
        let mut lines = vec![
            Line::from(vec![
                Span::styled("Target ", theme::muted()),
                Span::raw(self.target.clone()),
            ]),
            Line::default(),
        ];
        let mut cursor = None;
        for (i, field) in self.fields.iter().enumerate() {
            let focused = i == self.focus && self.asking_discard.is_none();
            let style = if focused {
                theme::cursor()
            } else {
                theme::bold()
            };
            let value = match &field.kind {
                Kind::Text(input) => {
                    let (text, x) = input.view(value_width);
                    if focused && self.editing {
                        cursor = Some((
                            inner.x + label_width as u16 + 2 + x as u16,
                            inner.y + lines.len() as u16,
                        ));
                    }
                    format!("[ {text:<value_width$} ]")
                }
                Kind::Choice { .. } => format!(
                    "[ {:<w$} ▾ < > ]",
                    field.value(),
                    w = value_width.saturating_sub(6)
                ),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{:<label_width$}", field.label), theme::muted()),
                Span::styled(value, style),
            ]));
        }
        lines.push(Line::default());
        let mut row = vec![Span::raw("  ")];
        for (i, button) in self.buttons.iter().enumerate() {
            let focused = self.fields.len() + i == self.focus && self.asking_discard.is_none();
            let marker = if focused { "> " } else { "  " };
            row.push(Span::styled(
                format!("{marker}[{button}]"),
                if focused {
                    theme::cursor()
                } else {
                    theme::bold()
                },
            ));
            row.push(Span::raw("  "));
        }
        lines.push(Line::from(row));
        if let Some(input) = &self.naming {
            let label = "Save as ";
            let (text, x) = input.view(value_width);
            cursor = Some((
                inner.x + label.len() as u16 + 2 + x as u16,
                inner.y + lines.len() as u16,
            ));
            lines.push(Line::from(vec![
                Span::styled(label, theme::muted()),
                Span::styled(format!("[ {text:<value_width$} ]"), theme::cursor()),
            ]));
        }
        if let Some(on_discard) = self.asking_discard {
            let style = |on| if on { theme::cursor() } else { theme::bold() };
            lines.push(Line::from(vec![
                Span::styled("Discard changes?  ", theme::warn()),
                Span::styled("[Keep editing]", style(!on_discard)),
                Span::raw("  "),
                Span::styled("[Discard]", style(on_discard)),
            ]));
        }
        if let Some(error) = &self.error {
            lines.push(Line::styled(error.clone(), theme::error()));
        }
        lines.extend(
            self.note
                .lines()
                .map(|l| Line::styled(l.to_owned(), theme::muted())),
        );
        frame.render_widget(Paragraph::new(lines), inner);
        if let Some(position) = cursor {
            frame.set_cursor_position(position);
        }
        if let (Some(d), Some(Kind::Choice { options, .. })) =
            (&self.dropdown, self.fields.get(self.focus).map(|f| &f.kind))
        {
            // Under the field's value, over the rest of the form and below it if needed.
            let x = inner.x + label_width as u16;
            let y = inner.y + 2 + self.focus as u16 + 1;
            let width = (value_width as u16 + 4).min(area.right().saturating_sub(x));
            let height = (options.len() as u16 + 3).min(area.bottom().saturating_sub(y));
            return self.render_dropdown(frame, d, options, Rect::new(x, y, width, height));
        }
        inner
    }

    fn render_dropdown(
        &self,
        frame: &mut Frame<'_>,
        d: &Dropdown,
        options: &[String],
        rect: Rect,
    ) -> Rect {
        let block = Block::bordered()
            .title(format!(
                " {} {}/{} ",
                self.fields[self.focus].label,
                d.selected + 1,
                options.len()
            ))
            .border_style(theme::cursor().bg(theme::BASE));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [list, search] = ratatui::layout::Layout::vertical([
            ratatui::layout::Constraint::Min(0),
            ratatui::layout::Constraint::Length(1),
        ])
        .areas(inner);
        let rows = list.height as usize;
        let start = d.selected.saturating_sub(rows.saturating_sub(1));
        let lines: Vec<Line> = options
            .iter()
            .enumerate()
            .skip(start)
            .take(rows)
            .map(|(i, o)| {
                if i == d.selected {
                    Line::styled(format!("> {o}"), theme::cursor())
                } else {
                    Line::styled(format!("  {o}"), theme::bold())
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), list);
        d.search.render(frame, search, theme::muted(), true);
        inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn press(form: &mut Form, code: KeyCode) -> Outcome {
        form.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn templates_save_fill_and_delete_without_shifting_caller_indices() {
        let new = |saved: Templates| {
            Form::new(
                "Filters",
                "x",
                vec![
                    Field::text("Query", "is:unresolved"),
                    Field::choice("Env", vec!["All".into(), "stage".into()], "All"),
                ],
                vec!["Cancel", "Apply"],
            )
            .with_templates(saved)
        };
        let mut form = new(Templates::new());
        assert_eq!(form.value(0), "is:unresolved", "index 0 is still Query");
        assert!(form.editing, "no templates yet: opens on Query");
        press(&mut form, KeyCode::Enter); // Query -> Env
        press(&mut form, KeyCode::Char('l')); // stage
        press(&mut form, KeyCode::Tab); // Cancel
        press(&mut form, KeyCode::Tab); // Save as
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.mode(), "INSERT");
        for c in "prod q".chars() {
            press(&mut form, KeyCode::Char(c));
        }
        assert!(matches!(
            press(&mut form, KeyCode::Enter),
            Outcome::Templates
        ));
        let saved = form.templates().unwrap().clone();
        assert_eq!(saved["prod q"]["Env"], "stage");

        // A new form opens on Template; picking fills the fields and lands on Apply.
        let mut form = new(saved);
        assert_eq!(form.value(1), "All");
        press(&mut form, KeyCode::Char('l'));
        assert_eq!(form.value(1), "stage");
        assert!(matches!(
            press(&mut form, KeyCode::Enter),
            Outcome::Button("Apply")
        ));

        // Delete removes the selected template.
        press(&mut form, KeyCode::BackTab); // Delete
        assert!(matches!(
            press(&mut form, KeyCode::Enter),
            Outcome::Templates
        ));
        assert!(form.templates().unwrap().is_empty());
        assert!(matches!(press(&mut form, KeyCode::Enter), Outcome::Keep));
        assert!(form.error.is_some(), "nothing selected to delete");
    }

    #[test]
    fn dropdown_searches_picks_and_cancels_like_the_pde_picker() {
        let envs = ["All", "stage", "a-production", "b-production"].map(String::from);
        let mut form = Form::new(
            "t",
            "x",
            vec![
                Field::choice("Env", envs.to_vec(), "stage"),
                Field::text("Q", ""),
            ],
            vec!["Apply"],
        );
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.mode(), "SELECT");
        // `q` and `j` inside the search are text, not close or move
        for c in "/prodq".chars() {
            press(&mut form, KeyCode::Char(c));
        }
        press(&mut form, KeyCode::Backspace);
        press(&mut form, KeyCode::Enter);
        press(&mut form, KeyCode::Char('n'));
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.value(0), "b-production");
        assert!(form.editing, "picking moves to the next field");
        // Esc closes the list without changing the value, also while searching in it
        press(&mut form, KeyCode::BackTab);
        press(&mut form, KeyCode::Enter);
        for c in "/sta".chars() {
            press(&mut form, KeyCode::Char(c));
        }
        press(&mut form, KeyCode::Esc);
        assert_eq!(form.mode(), "FORM");
        assert_eq!(form.value(0), "b-production");
        // Esc closes without changing the value
        press(&mut form, KeyCode::BackTab);
        form.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        press(&mut form, KeyCode::Char('g'));
        press(&mut form, KeyCode::Char('g'));
        press(&mut form, KeyCode::Esc);
        assert_eq!(form.mode(), "FORM");
        assert_eq!(form.value(0), "b-production");
    }

    #[test]
    fn one_esc_closes_a_form_from_a_text_field_unless_it_guards_a_draft() {
        let mut form = Form::new("t", "x", vec![Field::text("Q", "")], vec!["Apply"]);
        press(&mut form, KeyCode::Char('a'));
        assert!(matches!(press(&mut form, KeyCode::Esc), Outcome::Close));
    }

    #[test]
    fn enter_in_field_never_submits_and_esc_is_two_step() {
        let mut form = Form::new(
            "t",
            "x",
            vec![Field::text("Name", "")],
            vec!["Cancel", "Save"],
        )
        .guard_dirty();
        for c in "q j?".chars() {
            press(&mut form, KeyCode::Char(c));
        }
        assert!(matches!(press(&mut form, KeyCode::Enter), Outcome::Keep));
        assert_eq!(form.value(0), "q j?");
        // focus is now on Cancel; go back to the field and leave INSERT
        press(&mut form, KeyCode::BackTab);
        assert!(form.editing);
        press(&mut form, KeyCode::Esc);
        assert!(!form.editing);
        // dirty: Esc asks, Enter keeps editing
        assert!(matches!(press(&mut form, KeyCode::Esc), Outcome::Keep));
        assert!(matches!(press(&mut form, KeyCode::Enter), Outcome::Keep));
        press(&mut form, KeyCode::Tab);
        press(&mut form, KeyCode::Tab);
        assert!(matches!(
            press(&mut form, KeyCode::Enter),
            Outcome::Button("Save")
        ));
    }
}
