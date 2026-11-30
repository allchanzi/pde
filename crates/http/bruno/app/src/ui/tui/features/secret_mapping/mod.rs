//! Secret mapping editor: go variable by variable, `Enter` picks a source and then a
//! key (env file), a reference (1Password) or a plain value. The slice owns
//! navigation, filtering and text input; the app shell performs every file and
//! process operation it asks for through [`Outcome`].
pub mod view;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;

use bruno_core::secret_map::{ConfigValue, NewSource, SourceInfo, SourceKind};

/// How a variable is currently provided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    /// An explicit `vars` entry.
    Mapped,
    /// A key of an `include`d file.
    Included,
    /// Only the environment's `.bru` value.
    Bru,
    /// Set at runtime by a response mapping.
    Runtime,
    Unmapped,
}

impl RowState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mapped | Self::Included => "ok",
            Self::Bru => "value",
            Self::Runtime => "runtime",
            Self::Unmapped => "unmapped",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// `1p · Prod`, `env · local`, `value`, `.bru`, `runtime`, `—`.
    pub origin: String,
    /// What may be shown: a reference, a key, a plain value; never a secret.
    pub reference: String,
    pub state: RowState,
    /// The current explicit entry, for undo and to prefill the value input.
    pub entry: Option<ConfigValue>,
}

/// One choice in the source picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Source(SourceInfo),
    Value,
    KeepBru,
    NewEnvFile,
    NewVault,
}

impl Choice {
    pub fn label(&self) -> String {
        match self {
            Self::Source(SourceInfo {
                name,
                kind: SourceKind::OnePassword { vault },
            }) => format!("1Password · {vault}  ({name})"),
            Self::Source(SourceInfo {
                name,
                kind: SourceKind::EnvFile(path),
            }) => format!(
                "env file · {name}  ({})",
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |file| file.to_string_lossy().into()
                )
            ),
            Self::Value => "value (not secret)".into(),
            Self::KeepBru => "keep the .bru value (unmap)".into(),
            Self::NewEnvFile => "+ add env file source…".into(),
            Self::NewVault => "+ add 1Password vault…".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    /// An `op://` reference for this source.
    Reference {
        source: String,
    },
    Value,
    NewEnvFile,
    NewVault,
}

impl InputKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Reference { .. } => "1Password reference (op://vault/item/field)",
            Self::Value => "Plain value (stored in the config, not secret)",
            Self::NewEnvFile => "Path of the env file (~ allowed)",
            Self::NewVault => "1Password vault name",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    List,
    /// Typing a filter for the variable list.
    Filter,
    Source {
        selected: usize,
    },
    /// Fuzzy key picker: typed letters go to the filter.
    Keys {
        source: String,
        keys: Vec<String>,
        filter: String,
        selected: usize,
    },
    Input {
        kind: InputKind,
        text: String,
    },
}

/// What the app shell must do for a key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Close,
    /// Write the variable's entry (`None` removes it).
    Set {
        var: String,
        value: Option<ConfigValue>,
    },
    /// List the keys of an env file source, then call [`State::show_keys`].
    LoadKeys {
        source: String,
    },
    /// Add a source, then continue with it for the variable being mapped.
    AddSource {
        name: String,
        source: NewSource,
    },
    /// Switch to the environment at this offset.
    SwitchEnvironment(isize),
    Undo,
    /// Explain why nothing happened.
    Message(String),
}

pub struct State {
    pub collection: String,
    pub environment: String,
    pub rows: Vec<Row>,
    pub sources: Vec<SourceInfo>,
    pub unmapped_only: bool,
    pub filter: String,
    pub step: Step,
    pub list: ListState,
    /// Indexes into `rows` that pass the filter, in display order.
    pub visible: Vec<usize>,
    /// The source used last, preselected for the next variable.
    last_source: Option<String>,
}

fn normalize(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

impl State {
    pub fn new(
        collection: String,
        environment: String,
        rows: Vec<Row>,
        sources: Vec<SourceInfo>,
    ) -> Self {
        let mut state = Self {
            collection,
            environment,
            rows: Vec::new(),
            sources,
            unmapped_only: false,
            filter: String::new(),
            step: Step::List,
            list: ListState::default(),
            visible: Vec::new(),
            last_source: None,
        };
        state.set_rows(rows);
        state
    }

    /// Replace the rows (after a save or an environment switch), keeping the cursor
    /// on the same variable when it still exists.
    pub fn set_rows(&mut self, mut rows: Vec<Row>) {
        let current = self.selected_row().map(|row| row.name.clone());
        rows.sort_by(|a, b| {
            (a.state != RowState::Unmapped)
                .cmp(&(b.state != RowState::Unmapped))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.rows = rows;
        self.refilter(current.as_deref());
    }

    pub fn set_sources(&mut self, sources: Vec<SourceInfo>) {
        self.sources = sources;
    }

    fn refilter(&mut self, keep: Option<&str>) {
        let filter = self.filter.to_lowercase();
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !self.unmapped_only || row.state == RowState::Unmapped)
            .filter(|(_, row)| filter.is_empty() || row.name.to_lowercase().contains(&filter))
            .map(|(index, _)| index)
            .collect();
        let position = keep
            .and_then(|name| {
                self.visible
                    .iter()
                    .position(|&index| self.rows[index].name == name)
            })
            .or_else(|| {
                self.list
                    .selected()
                    .map(|selected| selected.min(self.visible.len().saturating_sub(1)))
            })
            .or(Some(0));
        self.list
            .select((!self.visible.is_empty()).then_some(position.unwrap_or(0)));
    }

    pub fn selected_row(&self) -> Option<&Row> {
        let index = *self.visible.get(self.list.selected()?)?;
        self.rows.get(index)
    }

    pub fn mapped_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row.state, RowState::Mapped | RowState::Included))
            .count()
    }

    pub fn choices(&self) -> Vec<Choice> {
        let mut choices = self
            .sources
            .iter()
            .cloned()
            .map(Choice::Source)
            .collect::<Vec<_>>();
        choices.extend([
            Choice::Value,
            Choice::KeepBru,
            Choice::NewEnvFile,
            Choice::NewVault,
        ]);
        choices
    }

    /// Keys matching the picker filter, best matches first.
    pub fn matching_keys(keys: &[String], filter: &str) -> Vec<String> {
        let filter = normalize(filter);
        let mut matches = keys
            .iter()
            .filter(|key| normalize(key).contains(&filter))
            .cloned()
            .collect::<Vec<_>>();
        matches.sort_by_key(|key| (!normalize(key).starts_with(&filter), key.to_lowercase()));
        matches
    }

    /// Open the key picker with the key that best matches the variable selected.
    pub fn show_keys(&mut self, source: String, keys: Vec<String>) {
        let var = self
            .selected_row()
            .map(|row| normalize(&row.name))
            .unwrap_or_default();
        let selected = keys
            .iter()
            .position(|key| normalize(key) == var)
            .or_else(|| keys.iter().position(|key| normalize(key).contains(&var)))
            .unwrap_or(0);
        self.last_source = Some(source.clone());
        self.step = Step::Keys {
            source,
            keys,
            filter: String::new(),
            selected,
        };
    }

    /// Continue mapping the selected variable with a freshly added source.
    pub fn continue_with_source(&mut self, name: &str) -> Outcome {
        match self
            .sources
            .iter()
            .find(|source| source.name == name)
            .cloned()
        {
            Some(source) => self.pick_source(source),
            None => {
                self.step = Step::List;
                Outcome::None
            }
        }
    }

    fn pick_source(&mut self, source: SourceInfo) -> Outcome {
        self.last_source = Some(source.name.clone());
        match source.kind {
            SourceKind::EnvFile(_) => Outcome::LoadKeys {
                source: source.name,
            },
            SourceKind::OnePassword { vault } => {
                let text = match self.selected_row().and_then(|row| row.entry.clone()) {
                    Some(ConfigValue::Reference(reference))
                        if reference.starts_with(&format!("op://{vault}/")) =>
                    {
                        reference
                    }
                    _ => format!("op://{vault}/"),
                };
                self.step = Step::Input {
                    kind: InputKind::Reference {
                        source: source.name,
                    },
                    text,
                };
                Outcome::None
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        match self.step.clone() {
            Step::List => self.list_key(key),
            Step::Filter => {
                match key.code {
                    KeyCode::Esc => {
                        self.filter.clear();
                        self.step = Step::List;
                    }
                    KeyCode::Enter => self.step = Step::List,
                    KeyCode::Backspace => {
                        self.filter.pop();
                    }
                    KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.filter.push(ch)
                    }
                    _ => return Outcome::None,
                }
                self.refilter(None);
                Outcome::None
            }
            Step::Source { selected } => self.source_key(key, selected),
            Step::Keys {
                source,
                keys,
                mut filter,
                mut selected,
            } => {
                let matches = Self::matching_keys(&keys, &filter);
                let control = key.modifiers.contains(KeyModifiers::CONTROL);
                match key.code {
                    KeyCode::Esc => {
                        self.step = Step::Source { selected: 0 };
                        return Outcome::None;
                    }
                    KeyCode::Enter => {
                        let Some(chosen) = matches.get(selected) else {
                            return Outcome::None;
                        };
                        let var = self.selected_row().map(|row| row.name.clone());
                        self.step = Step::List;
                        return match var {
                            Some(var) => Outcome::Set {
                                var,
                                value: Some(ConfigValue::Reference(format!(
                                    "env://{source}/{chosen}"
                                ))),
                            },
                            None => Outcome::None,
                        };
                    }
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Char('p') if control => selected = selected.saturating_sub(1),
                    KeyCode::Down => selected = (selected + 1).min(matches.len().saturating_sub(1)),
                    KeyCode::Char('n') if control => {
                        selected = (selected + 1).min(matches.len().saturating_sub(1))
                    }
                    KeyCode::Backspace => {
                        filter.pop();
                        selected = 0;
                    }
                    KeyCode::Char(ch) if !control => {
                        filter.push(ch);
                        selected = 0;
                    }
                    _ => {}
                }
                self.step = Step::Keys {
                    source,
                    keys,
                    filter,
                    selected,
                };
                Outcome::None
            }
            Step::Input { kind, mut text } => match key.code {
                KeyCode::Esc => {
                    self.step = Step::Source { selected: 0 };
                    Outcome::None
                }
                KeyCode::Enter => self.submit_input(kind, text.trim().to_string()),
                KeyCode::Backspace => {
                    text.pop();
                    self.step = Step::Input { kind, text };
                    Outcome::None
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    text.push(ch);
                    self.step = Step::Input { kind, text };
                    Outcome::None
                }
                _ => Outcome::None,
            },
        }
    }

    fn list_key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
            KeyCode::Up | KeyCode::Char('k') => {
                let next = self.list.selected().unwrap_or(0).saturating_sub(1);
                self.list.select((!self.visible.is_empty()).then_some(next));
                Outcome::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = (self.list.selected().unwrap_or(0) + 1)
                    .min(self.visible.len().saturating_sub(1));
                self.list.select((!self.visible.is_empty()).then_some(next));
                Outcome::None
            }
            KeyCode::Char('/') => {
                self.step = Step::Filter;
                Outcome::None
            }
            KeyCode::Tab => {
                self.unmapped_only = !self.unmapped_only;
                let current = self.selected_row().map(|row| row.name.clone());
                self.refilter(current.as_deref());
                Outcome::None
            }
            KeyCode::Char('[') => Outcome::SwitchEnvironment(-1),
            KeyCode::Char(']') => Outcome::SwitchEnvironment(1),
            KeyCode::Char('u') => Outcome::Undo,
            KeyCode::Char('d') => match self.selected_row() {
                Some(row) if row.entry.is_some() => Outcome::Set {
                    var: row.name.clone(),
                    value: None,
                },
                Some(row) if row.state == RowState::Included => Outcome::Message(format!(
                    "{} comes from an included file ({}); map it to override",
                    row.name, row.origin
                )),
                Some(_) => Outcome::Message("Nothing mapped to remove".into()),
                None => Outcome::None,
            },
            KeyCode::Enter => {
                if self.selected_row().is_none() {
                    return Outcome::None;
                }
                let choices = self.choices();
                let selected = self
                    .last_source
                    .as_ref()
                    .and_then(|last| {
                        choices
                            .iter()
                            .position(|choice| matches!(choice, Choice::Source(source) if &source.name == last))
                    })
                    .unwrap_or(0);
                self.step = Step::Source { selected };
                Outcome::None
            }
            _ => Outcome::None,
        }
    }

    fn source_key(&mut self, key: KeyEvent, selected: usize) -> Outcome {
        let choices = self.choices();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.step = Step::List;
                Outcome::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.step = Step::Source {
                    selected: selected.saturating_sub(1),
                };
                Outcome::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.step = Step::Source {
                    selected: (selected + 1).min(choices.len() - 1),
                };
                Outcome::None
            }
            KeyCode::Enter => {
                let Some(row) = self.selected_row().cloned() else {
                    self.step = Step::List;
                    return Outcome::None;
                };
                match choices[selected.min(choices.len() - 1)].clone() {
                    Choice::Source(source) => self.pick_source(source),
                    Choice::Value => {
                        let text = match row.entry {
                            Some(ConfigValue::Value(value)) => value,
                            _ => String::new(),
                        };
                        self.step = Step::Input {
                            kind: InputKind::Value,
                            text,
                        };
                        Outcome::None
                    }
                    Choice::KeepBru => {
                        self.step = Step::List;
                        if row.entry.is_some() {
                            Outcome::Set {
                                var: row.name,
                                value: None,
                            }
                        } else {
                            Outcome::Message(format!("{} has no mapping", row.name))
                        }
                    }
                    Choice::NewEnvFile => {
                        self.step = Step::Input {
                            kind: InputKind::NewEnvFile,
                            text: String::new(),
                        };
                        Outcome::None
                    }
                    Choice::NewVault => {
                        self.step = Step::Input {
                            kind: InputKind::NewVault,
                            text: String::new(),
                        };
                        Outcome::None
                    }
                }
            }
            _ => Outcome::None,
        }
    }

    fn submit_input(&mut self, kind: InputKind, text: String) -> Outcome {
        if text.is_empty() {
            return Outcome::Message("Type a value first, or [Esc] to go back".into());
        }
        let Some(var) = self.selected_row().map(|row| row.name.clone()) else {
            self.step = Step::List;
            return Outcome::None;
        };
        match kind {
            InputKind::Reference { .. } => {
                if text
                    .trim_start_matches("op://")
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .count()
                    < 3
                    || !text.starts_with("op://")
                {
                    return Outcome::Message("A reference looks like op://vault/item/field".into());
                }
                self.step = Step::List;
                Outcome::Set {
                    var,
                    value: Some(ConfigValue::Reference(text)),
                }
            }
            InputKind::Value => {
                self.step = Step::List;
                Outcome::Set {
                    var,
                    value: Some(ConfigValue::Value(text)),
                }
            }
            InputKind::NewEnvFile => {
                let stem = std::path::Path::new(&text)
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().trim_start_matches('.').to_string())
                    .filter(|stem| !stem.is_empty())
                    .unwrap_or_else(|| "env".into());
                Outcome::AddSource {
                    name: self.unique_source_name(&stem),
                    source: NewSource::EnvFile(text.into()),
                }
            }
            InputKind::NewVault => Outcome::AddSource {
                name: self
                    .unique_source_name(&format!("op-{}", text.to_lowercase().replace(' ', "-"))),
                source: NewSource::OnePassword { vault: text },
            },
        }
    }

    fn unique_source_name(&self, base: &str) -> String {
        let taken = |name: &str| self.sources.iter().any(|source| source.name == name);
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|index| format!("{base}-{index}"))
            .find(|name| !taken(name))
            .expect("an unused name exists")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(state: &mut State, code: KeyCode) -> Outcome {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn row(name: &str, state: RowState) -> Row {
        Row {
            name: name.into(),
            origin: "—".into(),
            reference: String::new(),
            state,
            entry: None,
        }
    }

    fn sources() -> Vec<SourceInfo> {
        vec![
            SourceInfo {
                name: "op-prod".into(),
                kind: SourceKind::OnePassword {
                    vault: "Prod".into(),
                },
            },
            SourceInfo {
                name: "local".into(),
                kind: SourceKind::EnvFile("/s/local.env".into()),
            },
        ]
    }

    fn state() -> State {
        State::new(
            "MyApi".into(),
            "Production".into(),
            vec![
                row("tenant", RowState::Bru),
                row("serviceSecret", RowState::Unmapped),
                row("clientId", RowState::Unmapped),
                row("access_token", RowState::Runtime),
            ],
            sources(),
        )
    }

    #[test]
    fn unmapped_rows_come_first_and_tab_hides_the_rest() {
        let mut state = state();
        let names = |state: &State| {
            state
                .visible
                .iter()
                .map(|&index| state.rows[index].name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&state),
            ["clientId", "serviceSecret", "access_token", "tenant"]
        );
        press(&mut state, KeyCode::Tab);
        assert_eq!(names(&state), ["clientId", "serviceSecret"]);
        assert_eq!(state.mapped_count(), 0);
    }

    #[test]
    fn filter_typing_does_not_trigger_shortcuts() {
        let mut state = state();
        press(&mut state, KeyCode::Char('/'));
        for ch in "jdq".chars() {
            assert_eq!(press(&mut state, KeyCode::Char(ch)), Outcome::None);
        }
        assert_eq!(state.filter, "jdq");
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.filter, "");
        assert_eq!(state.step, Step::List);
    }

    #[test]
    fn env_file_flow_preselects_the_matching_key() {
        let mut state = state();
        // clientId is first; Enter opens the picker, j moves to the env file source.
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Char('j'));
        assert_eq!(
            press(&mut state, KeyCode::Enter),
            Outcome::LoadKeys {
                source: "local".into()
            }
        );
        state.show_keys("local".into(), vec!["API_KEY".into(), "CLIENT_ID".into()]);
        let Step::Keys { selected, .. } = &state.step else {
            panic!("key picker expected");
        };
        assert_eq!(*selected, 1);
        assert_eq!(
            press(&mut state, KeyCode::Enter),
            Outcome::Set {
                var: "clientId".into(),
                value: Some(ConfigValue::Reference("env://local/CLIENT_ID".into())),
            }
        );
        // The next variable preselects the source used last.
        press(&mut state, KeyCode::Char('j'));
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.step, Step::Source { selected: 1 });
    }

    #[test]
    fn key_picker_filters_as_you_type() {
        let keys = vec!["API_KEY".into(), "CLIENT_ID".into(), "CLIENT_SECRET".into()];
        assert_eq!(State::matching_keys(&keys, "secret"), ["CLIENT_SECRET"]);
        assert_eq!(
            State::matching_keys(&keys, "cl"),
            ["CLIENT_ID", "CLIENT_SECRET"]
        );
    }

    #[test]
    fn onepassword_flow_prefills_the_vault_and_validates() {
        let mut state = state();
        press(&mut state, KeyCode::Char('j'));
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Enter);
        assert_eq!(
            state.step,
            Step::Input {
                kind: InputKind::Reference {
                    source: "op-prod".into()
                },
                text: "op://Prod/".into()
            }
        );
        for ch in "item".chars() {
            press(&mut state, KeyCode::Char(ch));
        }
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Outcome::Message(_)
        ));
        for ch in "/secret".chars() {
            press(&mut state, KeyCode::Char(ch));
        }
        assert_eq!(
            press(&mut state, KeyCode::Enter),
            Outcome::Set {
                var: "serviceSecret".into(),
                value: Some(ConfigValue::Reference("op://Prod/item/secret".into())),
            }
        );
    }

    #[test]
    fn new_sources_get_unique_names() {
        let mut state = state();
        press(&mut state, KeyCode::Enter);
        for _ in 0..4 {
            press(&mut state, KeyCode::Char('j'));
        }
        press(&mut state, KeyCode::Enter);
        for ch in "~/secrets/local.env".chars() {
            press(&mut state, KeyCode::Char(ch));
        }
        assert_eq!(
            press(&mut state, KeyCode::Enter),
            Outcome::AddSource {
                name: "local-2".into(),
                source: NewSource::EnvFile("~/secrets/local.env".into()),
            }
        );
    }

    #[test]
    fn d_removes_only_explicit_entries() {
        let mut state = state();
        assert!(matches!(
            press(&mut state, KeyCode::Char('d')),
            Outcome::Message(_)
        ));
        let mut rows = state.rows.clone();
        rows[0].entry = Some(ConfigValue::Value("x".into()));
        rows[0].state = RowState::Mapped;
        let name = rows[0].name.clone();
        state.set_rows(rows);
        let index = state
            .visible
            .iter()
            .position(|&index| state.rows[index].name == name)
            .unwrap();
        state.list.select(Some(index));
        assert_eq!(
            press(&mut state, KeyCode::Char('d')),
            Outcome::Set {
                var: name,
                value: None
            }
        );
    }
}
