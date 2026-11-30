//! Filter fields of a list. The TUI edits them in `ui/tui/filter_form.rs`;
//! the CLI and API set them by key.
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Choice {
        options: Vec<String>,
        selected: usize,
    },
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    /// Shown in the summary even when it has its default value.
    pub always_shown: bool,
    /// Why the provider cannot use this field; the field is then read-only.
    pub unsupported: Option<String>,
}

impl Field {
    pub fn choice(key: &'static str, label: &'static str, options: &[&str]) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Choice {
                options: options.iter().map(|o| (*o).to_owned()).collect(),
                selected: 0,
            },
            always_shown: false,
            unsupported: None,
        }
    }

    pub fn text(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Text(String::new()),
            always_shown: false,
            unsupported: None,
        }
    }

    pub fn shown(mut self) -> Self {
        self.always_shown = true;
        self
    }

    pub fn unsupported(mut self, reason: impl Into<String>) -> Self {
        self.unsupported = Some(reason.into());
        self
    }

    pub fn value(&self) -> String {
        match &self.kind {
            FieldKind::Choice { options, selected } => {
                options.get(*selected).cloned().unwrap_or_default()
            }
            FieldKind::Text(text) => text.trim().to_owned(),
        }
    }

    fn is_default(&self) -> bool {
        match &self.kind {
            FieldKind::Choice { selected, .. } => *selected == 0,
            FieldKind::Text(text) => text.trim().is_empty(),
        }
    }

    pub fn reset(&mut self) {
        match &mut self.kind {
            FieldKind::Choice { selected, .. } => *selected = 0,
            FieldKind::Text(text) => text.clear(),
        }
    }

    pub fn cycle(&mut self, forward: bool) {
        if self.unsupported.is_some() {
            return;
        }
        if let FieldKind::Choice { options, selected } = &mut self.kind {
            let len = options.len().max(1);
            *selected = if forward {
                (*selected + 1) % len
            } else {
                (*selected + len - 1) % len
            };
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, FieldKind::Text(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Filters {
    pub fields: Vec<Field>,
}

impl Filters {
    pub fn new(fields: Vec<Field>) -> Self {
        Self { fields }
    }

    /// Value of the field, empty when it is missing or unsupported.
    pub fn get(&self, key: &str) -> String {
        self.fields
            .iter()
            .find(|f| f.key == key && f.unsupported.is_none())
            .map(Field::value)
            .unwrap_or_default()
    }

    pub fn set(&mut self, key: &str, value: &str) {
        if let Some(field) = self.fields.iter_mut().find(|f| f.key == key) {
            match &mut field.kind {
                FieldKind::Choice { options, selected } => {
                    if let Some(i) = options.iter().position(|o| o.eq_ignore_ascii_case(value)) {
                        *selected = i;
                    }
                }
                FieldKind::Text(text) => *text = value.to_owned(),
            }
        }
    }

    /// `OPEN · author alex · labels bug`: the active filters, always visible.
    pub fn summary(&self) -> String {
        self.fields
            .iter()
            .filter(|f| f.unsupported.is_none() && (f.always_shown || !f.is_default()))
            .map(|f| match f.kind {
                FieldKind::Choice { .. } if f.always_shown => f.value().to_uppercase(),
                FieldKind::Choice { .. } => f.value(),
                FieldKind::Text(_) => format!("{} {}", f.label.to_lowercase(), f.value()),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn defaults(&self) -> Self {
        let mut clear = self.clone();
        clear.fields.iter_mut().for_each(Field::reset);
        clear
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filters() -> Filters {
        Filters::new(vec![
            Field::choice("state", "State", &["Open", "Closed", "All"]).shown(),
            Field::text("author", "Author"),
        ])
    }

    #[test]
    fn summary_lists_active_filters() {
        let mut f = filters();
        assert_eq!(f.summary(), "OPEN");
        f.set("author", "alex");
        assert_eq!(f.summary(), "OPEN · author alex");
        assert_eq!(f.get("state"), "Open");
    }
}
