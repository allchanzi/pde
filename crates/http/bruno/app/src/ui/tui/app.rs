use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tuikit::{
    Confirm, Message, Nav, NavKeys, NavStep, ScrollPopup, Status, next_match, smart_contains,
};

use crate::ui::tui::features::collections::{self, Pane};
use crate::ui::tui::features::request::Field;
use crate::ui::tui::features::value_picker::Purpose;
use crate::ui::tui::features::{
    environments, mappings, prompt, request, response, secret_mapping, secrets, value_picker,
    variables,
};
use crate::ui::tui::shared::clipboard;
use crate::ui::tui::shared::ui::UiTheme;
use bruno_core::Runner;
use bruno_core::bruno::{self, Collection, Entry, Environment, Mapping, MappingTarget, VarContext};
use bruno_core::bruno_cli;
use bruno_core::collections::apply_user_config;
use bruno_core::curl;
use bruno_core::http::{Response, SendHandle};
use bruno_core::isolated::{self, Isolation};
use bruno_core::secret_map::{self, Binding, ConfigValue, EnvMapping, SourceInfo};
use bruno_core::send;
use bruno_core::variables::{
    collect_collection_placeholders, request_variables, runtime_variable_names,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Environments,
    Collections,
    Request,
    Response,
}

impl Focus {
    fn next(self) -> Self {
        match self {
            Self::Environments => Self::Collections,
            Self::Collections => Self::Request,
            Self::Request => Self::Response,
            Self::Response => Self::Environments,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Environments => Self::Response,
            Self::Collections => Self::Environments,
            Self::Request => Self::Collections,
            Self::Response => Self::Request,
        }
    }
}

pub enum Overlay {
    None,
    Help,
    Prompt(prompt::State),
    Curl(String),
    Mappings(mappings::State),
    CollectionMappings(mappings::State),
    MappingValuePicker(value_picker::State),
    Secrets(secrets::State),
    SecretMapping(secret_mapping::State),
    Variables(variables::State),
    ValuePicker(value_picker::State),
}

/// What a confirmation dialog guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmed {
    /// Send the loaded request to a production environment.
    Send,
    /// Quit with unsaved request edits or a request in flight.
    Quit,
}

/// Environment names that mean production, whatever the config says.
const PRODUCTION_NAMES: [&str; 4] = ["prod", "production", "prd", "live"];

/// `Production`, `prod-eu` or `LIVE` look like production; `preprod` or `delivery` do not.
pub fn looks_like_production(name: &str) -> bool {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            PRODUCTION_NAMES
                .iter()
                .any(|p| word.eq_ignore_ascii_case(p))
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    RevertRequest,
    None,
    Quit,
    ToggleHelp,
    NextFocus,
    PreviousFocus,
    FocusPane(Focus),
    TriggerSend,
    GenerateCurl,
    CaptureResponseEnv,
    CopyResponseBody,
    ClearSearchHighlight,
    OpenSecrets,
    ReloadSecrets,
    OpenSecretMapping,
    OpenMappings,
    OpenCollectionMappings,
    OpenVariables,
    OpenValuePicker,
    EnterSelectedCollection,
    BackToCollections,
    LoadSelectedRequest,
    ActivateEnvironment,
    PreviousRequestField,
    NextRequestField,
    StartRequestEdit,
    StopRequestEdit,
    EditRequest(KeyEvent),
    StartSearch,
    SearchNext,
    SearchPrevious,
    ToggleResponseHeaders,
    HandlePrompt(KeyEvent),
    HandleCurl(KeyEvent),
    HandleMappings(KeyEvent),
    HandleCollectionMappings(KeyEvent),
    HandleMappingValuePicker(KeyEvent),
    HandleSecrets(KeyEvent),
    HandleSecretMapping(KeyEvent),
    HandleVariables(KeyEvent),
    HandleValuePicker(KeyEvent),
}

pub struct App {
    pub text_area: std::cell::Cell<ratatui::layout::Rect>,
    pub theme: UiTheme,
    pub root: PathBuf,
    pub collections: Vec<Collection>,
    pub active_collection: Option<usize>,
    pub active_environment: Option<usize>,
    pub focus: Focus,
    pub overlay: Overlay,
    pub collections_state: collections::State,
    pub environments_state: environments::State,
    pub request_state: request::State,
    pub response_state: response::State,
    pub send: Option<SendHandle>,
    pub runner: Runner,
    pub bruno_cli: Option<bruno_cli::Client>,
    send_backend: Option<send::SendBackend>,
    pub pending_mappings: Vec<Mapping>,
    pub mapping_editor_stash: Option<(mappings::Scope, mappings::State)>,
    /// An editor closed with Esc mid-edit, with the context it belongs to; reopening the
    /// same editor there continues it.
    parked: Option<(String, Overlay)>,
    pub sending: bool,
    pub response: Option<Response>,
    pub error: Option<String>,
    pub overrides: HashMap<String, String>,
    /// The status-line message; errors stay until Esc or the next message.
    pub message: Option<Message>,
    pub which_key: whichkey::WhichKey<&'static str>,
    pub project: String,
    nav: NavKeys,
    pub help_popup: ScrollPopup,
    /// Inner height of the focused pane, written while rendering.
    pub pane_rows: usize,
    pub search_input: Option<String>,
    search_query: String,
    /// An open confirmation and what it guards.
    pub confirm: Option<(Confirm, Confirmed)>,
    send_confirmed: bool,
    /// The active environment's mapping with `include` expanded: references only.
    pub secret_bindings: BTreeMap<String, Binding>,
    /// Session values set for mapped names of the active environment; dropped with it.
    source_sessions: Vec<String>,
    /// How the isolated helper is started; tests point it at fakes.
    pub isolation: Isolation,
    /// Why the user config could not be read, shown again on reload.
    config_error: Option<String>,
    /// `~/.config/rtui/config.yaml`; tests point it elsewhere.
    pub config_path: Option<PathBuf>,
    /// Sources declared in the user config, offered by the mapping editor.
    pub secret_sources: Vec<SourceInfo>,
    /// Environment the mapping editor shows (it can differ from the active one).
    mapping_environment: Option<usize>,
    /// Undo stack of the mapping editor: `(environment, variable, previous entry)`.
    mapping_undo: Vec<(String, String, Option<ConfigValue>)>,
}

fn select_with(list: &mut ratatui::widgets::ListState, nav: Nav, len: usize, page: usize) {
    if len > 0 {
        list.select(Some(nav.apply(list.selected().unwrap_or(0), len, page)));
    }
}

impl App {
    /// Keep only the collections the branch changed (`--changed`).
    pub fn only_changed(&mut self, base: Option<&str>) {
        let text = match bruno::retain_changed(&self.root, base, &mut self.collections) {
            Ok(status) => status,
            Err(error) => format!("--changed: {error:#}; showing all collections"),
        };
        self.say(text);
    }
    pub fn new(root: PathBuf, runner: Runner, bruno_options: bruno_cli::Options) -> Result<Self> {
        let root_name = root
            .canonicalize()
            .unwrap_or_else(|_| root.clone())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut collections = bruno::discover(&root)?;
        let config_path = secret_map::user_config_path();
        let (secret_sources, user_config_error) =
            match apply_user_config(&mut collections, config_path.as_deref()) {
                Ok(sources) => (sources, None),
                Err(error) => (Vec::new(), Some(error)),
            };
        let collection_count = collections.len();
        let (bruno_cli, runtime_message) = send::detect_client(runner, bruno_options)?;
        Ok(Self {
            theme: UiTheme,
            root,
            collections,
            active_collection: None,
            active_environment: None,
            focus: Focus::Collections,
            overlay: Overlay::None,
            collections_state: collections::State::default(),
            environments_state: environments::State::default(),
            request_state: request::State::default(),
            response_state: response::State::default(),
            send: None,
            runner,
            bruno_cli,
            send_backend: None,
            pending_mappings: Vec::new(),
            mapping_editor_stash: None,
            parked: None,
            sending: false,
            response: None,
            error: None,
            overrides: HashMap::new(),
            message: Some(match &user_config_error {
                Some(error) => Message::new(
                    Status::Error,
                    format!("{collection_count} collection(s) found · {error}"),
                ),
                None => Message::new(
                    Status::Ready,
                    format!("{collection_count} collection(s) found · {runtime_message}"),
                ),
            }),
            which_key: crate::ui::tui::leader::which_key(),
            project: root_name,
            nav: NavKeys::default(),
            text_area: Default::default(),
            help_popup: ScrollPopup::default(),
            pane_rows: 10,
            search_input: None,
            search_query: String::new(),
            confirm: None,
            send_confirmed: false,
            secret_bindings: BTreeMap::new(),
            source_sessions: Vec::new(),
            isolation: Isolation::current(),
            config_error: user_config_error.clone(),
            config_path,
            secret_sources,
            mapping_environment: None,
            mapping_undo: Vec::new(),
        })
    }

    /// Say something in the status line.
    pub fn say(&mut self, text: impl Into<String>) {
        self.message = Some(Message::new(Status::Ready, text));
    }

    /// Report a failure; it stays until Esc or the next message.
    pub fn fail(&mut self, text: impl Into<String>) {
        self.message = Some(Message::new(Status::Error, text));
    }

    /// Report a clipboard copy.
    fn copied(&mut self, copied: bool, done: String) {
        if copied {
            self.say(done);
        } else {
            self.fail(
                "Clipboard copy failed (no pbcopy/wl-copy/xclip/xsel/clip, OSC 52 write failed)",
            );
        }
    }

    /// The text of the status-line message, empty when there is none.
    pub fn message_text(&self) -> &str {
        self.message
            .as_ref()
            .map_or("", |message| message.text.as_str())
    }

    pub fn active_collection(&self) -> Option<&Collection> {
        self.active_collection
            .and_then(|index| self.collections.get(index))
    }

    pub fn active_environment(&self) -> Option<&Environment> {
        let collection = self.active_collection()?;
        self.active_environment
            .and_then(|index| collection.environments.get(index))
    }

    pub fn poll_send(&mut self) -> Result<()> {
        let Some(handle) = &self.send else {
            return Ok(());
        };
        let Some(result) = handle.try_take() else {
            return Ok(());
        };

        self.send = None;
        self.sending = false;
        let backend = self
            .send_backend
            .take()
            .unwrap_or(send::SendBackend::Native);
        match result {
            Ok(response) => {
                self.say(format!(
                    "{} · {} ms · {}",
                    response.status,
                    response.time_ms,
                    backend.label()
                ));
                let applied = self.apply_response_mappings(&response)?;
                self.response = Some(response);
                self.response_state.reset();
                self.focus = Focus::Response;
                if applied > 0 {
                    self.say(format!(
                        "{} · {} mapping(s) applied",
                        self.message_text(),
                        applied
                    ));
                }
            }
            Err(error) => {
                self.fail(format!("Request failed: {error}"));
                self.error = Some(error);
            }
        }
        Ok(())
    }

    /// The pane beside the focused one in the two-column layout.
    fn neighbor(&self, direction: char) -> Option<Focus> {
        match (self.focus, direction) {
            (Focus::Environments, 'j') => Some(Focus::Collections),
            (Focus::Collections, 'k') => Some(Focus::Environments),
            (Focus::Request, 'j') => Some(Focus::Response),
            (Focus::Response, 'k') => Some(Focus::Request),
            (Focus::Environments, 'l') => Some(Focus::Request),
            (Focus::Collections, 'l') => Some(Focus::Response),
            (Focus::Request, 'h') => Some(Focus::Environments),
            (Focus::Response, 'h') => Some(Focus::Collections),
            _ => None,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Result<Effect> {
        if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            return self.cancel_pending();
        }
        if let Some((confirm, action)) = &mut self.confirm {
            let action = *action;
            match confirm.key(key) {
                None => return Ok(Effect::None),
                Some(false) => {
                    self.confirm = None;
                    self.say(match action {
                        Confirmed::Send => "Send cancelled",
                        Confirmed::Quit => "Quit cancelled",
                    });
                    return Ok(Effect::None);
                }
                Some(true) => {
                    self.confirm = None;
                    return Ok(match action {
                        Confirmed::Quit => Effect::Quit,
                        Confirmed::Send => {
                            self.send_confirmed = true;
                            self.trigger_send();
                            Effect::None
                        }
                    });
                }
            }
        }
        // Esc acknowledges an error message; it still does its usual job below.
        if key.code == KeyCode::Esc {
            self.message
                .take_if(|message| message.status == Status::Error);
        }
        if self.search_input.is_some() {
            self.search_key(key);
            return Ok(Effect::None);
        }
        if self.is_unbound_chord(key) {
            return Ok(Effect::None);
        }
        let leader_available = matches!(self.overlay, Overlay::None)
            && !(self.focus == Focus::Request && self.request_state.editing);
        if !leader_available {
            self.which_key.cancel();
        } else if self.which_key.is_open() {
            let outcome = match key.code {
                KeyCode::Backspace => self.which_key.back(),
                KeyCode::Char(character) => self.which_key.press(character),
                _ => {
                    self.which_key.cancel();
                    return Ok(Effect::None);
                }
            };
            return match outcome {
                whichkey::Outcome::Action(action) => {
                    self.apply_effect(crate::ui::tui::leader::effect_for(action))
                }
                whichkey::Outcome::Unknown => {
                    self.say("Unknown Space key");
                    Ok(Effect::None)
                }
                whichkey::Outcome::Pending | whichkey::Outcome::Cancelled => Ok(Effect::None),
            };
        } else if key.code == KeyCode::Char(' ') && key.modifiers.is_empty() {
            self.which_key.open();
            return Ok(Effect::None);
        }
        if matches!(self.overlay, Overlay::Help) {
            if self.help_popup.key(key) {
                return self.apply_effect(Effect::ToggleHelp);
            }
            return Ok(Effect::None);
        }
        if self.overlay_nav(key) || self.pane_nav(key) {
            return Ok(Effect::None);
        }
        let effect = match &self.overlay {
            Overlay::Help => Effect::None,
            Overlay::Prompt(_) => Effect::HandlePrompt(key),
            Overlay::Curl(_) => Effect::HandleCurl(key),
            Overlay::Mappings(_) => Effect::HandleMappings(key),
            Overlay::CollectionMappings(_) => Effect::HandleCollectionMappings(key),
            Overlay::MappingValuePicker(_) => Effect::HandleMappingValuePicker(key),
            Overlay::Secrets(_) => Effect::HandleSecrets(key),
            Overlay::SecretMapping(_) => Effect::HandleSecretMapping(key),
            Overlay::Variables(_) => Effect::HandleVariables(key),
            Overlay::ValuePicker(_) => Effect::HandleValuePicker(key),
            Overlay::None if self.focus == Focus::Request && self.request_state.editing => {
                self.request_edit_effect(key)
            }
            Overlay::None => self.main_effect(key),
        };
        self.apply_effect(effect)
    }

    /// Letter handlers match on the character alone, so a modifier chord must be
    /// stopped here or Ctrl+s would send the request and Ctrl+x would type an x.
    fn is_unbound_chord(&self, key: KeyEvent) -> bool {
        let KeyCode::Char(character) = key.code else {
            return false;
        };
        if !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        if key.modifiers != KeyModifiers::CONTROL {
            return true;
        }
        let paging = matches!(character, 'u' | 'd' | 'b' | 'f');
        match &self.overlay {
            Overlay::None => {
                (self.focus == Focus::Request && self.request_state.editing)
                    || !(paging || matches!(character, 'h' | 'j' | 'k' | 'l'))
            }
            Overlay::Mappings(state) | Overlay::CollectionMappings(state) => {
                if matches!(state.mode, mappings::Mode::Edit { .. }) {
                    !matches!(character, 't' | 'p' | 'y')
                } else {
                    !paging
                }
            }
            Overlay::Secrets(state) => matches!(state.mode, secrets::Mode::Edit { .. }) || !paging,
            Overlay::Variables(state) => state.editing || !paging,
            Overlay::SecretMapping(state) => match state.step {
                secret_mapping::Step::List => !paging,
                secret_mapping::Step::Keys { .. } => !matches!(character, 'n' | 'p'),
                _ => true,
            },
            Overlay::Help | Overlay::MappingValuePicker(_) | Overlay::ValuePicker(_) => !paging,
            Overlay::Prompt(_) | Overlay::Curl(_) => true,
        }
    }

    /// Ctrl+c mid-edit in an editor drops the edit and stays in the editor (Esc keeps it).
    fn discard_overlay_edit(&mut self) -> bool {
        match &mut self.overlay {
            Overlay::Secrets(state) if matches!(state.mode, secrets::Mode::Edit { .. }) => {
                state.cancel_edit()
            }
            Overlay::Mappings(state) | Overlay::CollectionMappings(state)
                if matches!(state.mode, mappings::Mode::Edit { .. }) =>
            {
                state.cancel_edit()
            }
            Overlay::Variables(state) if state.editing => state.cancel_edit(),
            Overlay::SecretMapping(state) if state.step != secret_mapping::Step::List => {
                if state.step == secret_mapping::Step::Filter {
                    state.filter.clear();
                }
                state.step = secret_mapping::Step::List
            }
            _ => return false,
        }
        true
    }

    /// Ctrl+c cancels what is open or pending, through the same path as Esc. It never quits.
    fn cancel_pending(&mut self) -> Result<Effect> {
        self.which_key.cancel();
        self.nav = NavKeys::default();
        if let Some((_, action)) = self.confirm.take() {
            self.say(match action {
                Confirmed::Send => "Send cancelled",
                Confirmed::Quit => "Quit cancelled",
            });
            return Ok(Effect::None);
        }
        if self.search_input.take().is_some() {
            return Ok(Effect::None);
        }
        if self.discard_overlay_edit() {
            self.say("Edit discarded");
            return Ok(Effect::None);
        }
        let editing = self.focus == Focus::Request && self.request_state.editing;
        if matches!(self.overlay, Overlay::None) && !editing {
            return Ok(Effect::None);
        }
        self.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
    }

    fn overlay_nav(&mut self, key: KeyEvent) -> bool {
        let list = match &mut self.overlay {
            Overlay::Mappings(state) | Overlay::CollectionMappings(state)
                if matches!(state.mode, mappings::Mode::Browse) && !state.delete_pending =>
            {
                Some((&mut state.list, state.entries.len()))
            }
            Overlay::Secrets(state)
                if matches!(state.mode, secrets::Mode::Browse) && !state.delete_pending =>
            {
                Some((&mut state.list, state.entries.len()))
            }
            Overlay::Variables(state) if !state.editing => {
                Some((&mut state.list, state.entries.len()))
            }
            Overlay::SecretMapping(state) if state.step == secret_mapping::Step::List => {
                Some((&mut state.list, state.visible.len()))
            }
            Overlay::MappingValuePicker(state) | Overlay::ValuePicker(state) => {
                Some((&mut state.list, state.entries.len()))
            }
            _ => None,
        };
        let Some((list, len)) = list else {
            return false;
        };
        match self.nav.press(key) {
            NavStep::Move(nav) => {
                if len > 0 {
                    list.select(Some(nav.apply(list.selected().unwrap_or(0), len, 10)));
                }
                true
            }
            NavStep::Pending => true,
            NavStep::Other => false,
        }
    }

    /// `j/k`, `gg/G` and paging in the focused pane. The request pane moves between
    /// fields with `j/k` only.
    fn pane_nav(&mut self, key: KeyEvent) -> bool {
        let editing = self.focus == Focus::Request && self.request_state.editing;
        if !matches!(self.overlay, Overlay::None) || editing || self.focus == Focus::Request {
            return false;
        }
        let nav = match self.nav.press(key) {
            NavStep::Move(nav) => nav,
            NavStep::Pending => return true,
            NavStep::Other => return false,
        };
        let page = self.pane_rows;
        match self.focus {
            Focus::Environments => {
                let len = self
                    .active_collection()
                    .map_or(0, |collection| collection.environments.len());
                select_with(&mut self.environments_state.list, nav, len, page);
            }
            Focus::Collections => match self.collections_state.pane {
                collections::Pane::Collections => select_with(
                    &mut self.collections_state.collections,
                    nav,
                    self.collections.len(),
                    page,
                ),
                collections::Pane::Requests => {
                    let len = self.collections_state.rows.len();
                    select_with(&mut self.collections_state.requests, nav, len, page);
                }
            },
            Focus::Response => {
                let state = &mut self.response_state;
                let max = state.max_scroll;
                state.scroll = nav.apply(state.scroll.min(max), max + 1, usize::from(state.rows));
            }
            Focus::Request => {}
        }
        true
    }

    pub fn nav_pending(&self) -> bool {
        self.nav.is_pending()
    }

    fn search_key(&mut self, key: KeyEvent) {
        let Some(input) = self.search_input.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.search_input = None,
            KeyCode::Enter => {
                self.search_query = self.search_input.take().unwrap_or_default();
                self.jump_to_match(response::Direction::Start);
            }
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                input.push(character);
            }
            _ => {}
        }
    }

    fn start_search(&mut self) {
        if !matches!(self.focus, Focus::Collections | Focus::Response) {
            self.focus = Focus::Collections;
        }
        self.search_input = Some(String::new());
    }

    fn jump_to_match(&mut self, direction: response::Direction) {
        let backwards = direction == response::Direction::Previous;
        let query = self.search_query.clone();
        if query.is_empty() {
            self.say("Nothing to repeat; search with [/] first");
            return;
        }
        let found = match self.focus {
            Focus::Collections => {
                let state = &mut self.collections_state;
                let (list, labels): (_, Vec<&str>) = match state.pane {
                    collections::Pane::Collections => (
                        &mut state.collections,
                        self.collections.iter().map(|c| c.name.as_str()).collect(),
                    ),
                    collections::Pane::Requests => (
                        &mut state.requests,
                        state.rows.iter().map(|row| row.label.as_str()).collect(),
                    ),
                };
                let from = list.selected().unwrap_or(0);
                let found = next_match(labels.len(), from, backwards, |index| {
                    smart_contains(labels[index], &query)
                });
                if let Some(index) = found {
                    list.select(Some(index));
                }
                found.is_some()
            }
            Focus::Response => self.jump_in_response(&query, direction),
            _ => {
                self.say("Search works in Collections and Response");
                return;
            }
        };
        if !found {
            self.say(format!("No match for \"{query}\""));
        }
    }

    fn jump_in_response(&mut self, query: &str, direction: response::Direction) -> bool {
        let Some(response) = &self.response else {
            return false;
        };
        let Some(found) = self.response_state.search(response, query, direction) else {
            return false;
        };
        let wrapped = match (found.wrapped, direction) {
            (false, _) => "",
            (true, response::Direction::Previous) => " · search hit TOP, continuing at BOTTOM",
            (true, _) => " · search hit BOTTOM, continuing at TOP",
        };
        self.say(format!(
            "/{query}  [{}/{}]{wrapped}",
            found.position, found.total
        ));
        true
    }

    fn request_edit_effect(&self, key: KeyEvent) -> Effect {
        match self.request_state.field {
            Field::Body => match key.code {
                KeyCode::Esc => Effect::StopRequestEdit,
                _ => Effect::EditRequest(key),
            },
            Field::Url => match key.code {
                KeyCode::Esc | KeyCode::Enter => Effect::StopRequestEdit,
                _ => Effect::EditRequest(key),
            },
            Field::Headers => match key.code {
                KeyCode::Esc => Effect::StopRequestEdit,
                _ => Effect::EditRequest(key),
            },
        }
    }

    fn main_effect(&self, key: KeyEvent) -> Effect {
        match key.code {
            KeyCode::Char(character) if key.modifiers.contains(KeyModifiers::CONTROL) => self
                .neighbor(character)
                .map_or(Effect::None, Effect::FocusPane),
            KeyCode::Char('h') | KeyCode::Left if self.focus != Focus::Collections => {
                self.neighbor('h').map_or(Effect::None, Effect::FocusPane)
            }
            KeyCode::Char('l') | KeyCode::Right if self.focus != Focus::Collections => {
                self.neighbor('l').map_or(Effect::None, Effect::FocusPane)
            }
            KeyCode::Char('/') => Effect::StartSearch,
            KeyCode::Char('n') => Effect::SearchNext,
            KeyCode::Char('N') => Effect::SearchPrevious,
            KeyCode::Char('q') => Effect::Quit,
            KeyCode::Char('?') => Effect::ToggleHelp,
            KeyCode::Tab => Effect::NextFocus,
            KeyCode::BackTab => Effect::PreviousFocus,
            KeyCode::Char('1') => Effect::FocusPane(Focus::Environments),
            KeyCode::Char('2') => Effect::FocusPane(Focus::Collections),
            KeyCode::Char('3') => Effect::FocusPane(Focus::Request),
            KeyCode::Char('4') => Effect::FocusPane(Focus::Response),
            KeyCode::Char('s') => Effect::TriggerSend,
            KeyCode::Char('m') => Effect::OpenMappings,
            KeyCode::Char('M') => Effect::OpenCollectionMappings,
            KeyCode::Char('U') => Effect::CaptureResponseEnv,
            KeyCode::Char('c') => Effect::GenerateCurl,
            _ => self.focus_effect(key),
        }
    }

    fn focus_effect(&self, key: KeyEvent) -> Effect {
        match self.focus {
            Focus::Environments => match key.code {
                KeyCode::Enter => Effect::ActivateEnvironment,
                KeyCode::Char('r') => Effect::ReloadSecrets,
                _ => Effect::None,
            },
            Focus::Collections => self.collections_effect(key),
            Focus::Request => match key.code {
                KeyCode::Up | KeyCode::Char('k') => Effect::PreviousRequestField,
                KeyCode::Down | KeyCode::Char('j') => Effect::NextRequestField,
                KeyCode::Char('v') => Effect::OpenVariables,
                KeyCode::Enter | KeyCode::Char('i') | KeyCode::Char('e') => {
                    Effect::StartRequestEdit
                }
                _ => Effect::None,
            },
            Focus::Response => match key.code {
                KeyCode::Char('t') => Effect::ToggleResponseHeaders,
                KeyCode::Char('y') => Effect::OpenValuePicker,
                KeyCode::Char('Y') => Effect::CopyResponseBody,
                KeyCode::Esc => Effect::ClearSearchHighlight,
                _ => Effect::None,
            },
        }
    }

    fn collections_effect(&self, key: KeyEvent) -> Effect {
        match self.collections_state.pane {
            Pane::Collections => match key.code {
                KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                    Effect::EnterSelectedCollection
                }
                _ => Effect::None,
            },
            Pane::Requests => match key.code {
                KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => Effect::LoadSelectedRequest,
                KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('h') | KeyCode::Left => {
                    Effect::BackToCollections
                }
                _ => Effect::None,
            },
        }
    }

    fn apply_effect(&mut self, effect: Effect) -> Result<Effect> {
        Ok(match effect {
            Effect::None => Effect::None,
            Effect::Quit if self.sending => {
                self.confirm = Some((
                    Confirm::new(
                        "Quit while a request is in flight?",
                        self.request_label(),
                        "the response is not waited for",
                    ),
                    Confirmed::Quit,
                ));
                Effect::None
            }
            Effect::Quit if self.request_state.is_modified() => {
                self.confirm = Some((
                    Confirm::new(
                        "Quit and discard request edits?",
                        self.request_label(),
                        "unsaved URL, header and body edits are lost",
                    ),
                    Confirmed::Quit,
                ));
                Effect::None
            }
            Effect::RevertRequest => {
                match self.request_state.source.clone() {
                    Some(request) if self.request_state.is_modified() => {
                        self.say(format!("Reverted {} to the file", request.name));
                        self.request_state.load(request);
                    }
                    Some(_) => self.say("No edits to revert"),
                    None => self.say("No request loaded"),
                }
                Effect::None
            }
            Effect::Quit => Effect::Quit,
            Effect::StartSearch => {
                self.start_search();
                Effect::None
            }
            Effect::SearchNext => {
                self.jump_to_match(response::Direction::Next);
                Effect::None
            }
            Effect::SearchPrevious => {
                self.jump_to_match(response::Direction::Previous);
                Effect::None
            }
            Effect::ClearSearchHighlight => {
                self.response_state.clear_highlight();
                Effect::None
            }
            Effect::ToggleHelp => {
                self.help_popup.reset();
                self.overlay = match self.overlay {
                    Overlay::Help => Overlay::None,
                    _ => Overlay::Help,
                };
                Effect::None
            }
            Effect::NextFocus => {
                self.focus = self.focus.next();
                Effect::None
            }
            Effect::PreviousFocus => {
                self.focus = self.focus.prev();
                Effect::None
            }
            Effect::FocusPane(focus) => {
                self.focus = focus;
                Effect::None
            }
            Effect::TriggerSend => {
                self.trigger_send();
                Effect::None
            }
            Effect::GenerateCurl => {
                self.generate_curl();
                Effect::None
            }
            Effect::OpenSecrets => {
                self.open_secrets();
                Effect::None
            }
            Effect::ReloadSecrets => {
                self.reload_secrets();
                Effect::None
            }
            Effect::OpenSecretMapping => {
                self.open_secret_mapping();
                Effect::None
            }
            Effect::HandleSecretMapping(key) => {
                self.handle_secret_mapping_key(key);
                Effect::None
            }
            Effect::OpenMappings => {
                self.open_mappings();
                Effect::None
            }
            Effect::OpenCollectionMappings => {
                self.open_collection_mappings();
                Effect::None
            }
            Effect::OpenVariables => {
                self.open_variables();
                Effect::None
            }
            Effect::OpenValuePicker => {
                self.open_value_picker();
                Effect::None
            }
            Effect::CaptureResponseEnv => {
                self.open_capture_picker();
                Effect::None
            }
            Effect::CopyResponseBody => {
                self.copy_response_body();
                Effect::None
            }
            Effect::EnterSelectedCollection => {
                self.enter_selected_collection();
                Effect::None
            }
            Effect::BackToCollections => {
                self.collections_state.back();
                Effect::None
            }
            Effect::LoadSelectedRequest => {
                self.load_selected_request();
                Effect::None
            }
            Effect::ActivateEnvironment => {
                self.active_environment = self.environments_state.selected();
                if let Some(environment) = self.active_environment() {
                    self.say(format!("Environment: {}", environment.name));
                }
                self.apply_mapping();
                Effect::None
            }
            Effect::PreviousRequestField => {
                self.request_state.previous_field();
                Effect::None
            }
            Effect::NextRequestField => {
                self.request_state.next_field();
                Effect::None
            }
            Effect::StartRequestEdit => {
                if self.request_state.has_request() {
                    self.request_state.editing = true;
                    self.say(format!(
                        "Editing {} • [Esc] stop",
                        self.request_state.field.label()
                    ));
                }
                Effect::None
            }
            Effect::StopRequestEdit => {
                self.request_state.editing = false;
                self.say("Editing stopped");
                Effect::None
            }
            Effect::EditRequest(key) => {
                self.edit_request(key);
                Effect::None
            }
            Effect::ToggleResponseHeaders => {
                self.response_state.toggle_headers(self.response.as_ref());
                Effect::None
            }
            Effect::HandlePrompt(key) => {
                self.handle_prompt_key(key);
                Effect::None
            }
            Effect::HandleCurl(key) => {
                self.handle_curl_key(key);
                Effect::None
            }
            Effect::HandleMappings(key) => {
                self.handle_mappings_key(key)?;
                Effect::None
            }
            Effect::HandleCollectionMappings(key) => {
                self.handle_collection_mappings_key(key)?;
                Effect::None
            }
            Effect::HandleMappingValuePicker(key) => {
                self.handle_mapping_value_picker_key(key);
                Effect::None
            }
            Effect::HandleSecrets(key) => {
                self.handle_secrets_key(key)?;
                Effect::None
            }
            Effect::HandleVariables(key) => {
                self.handle_variables_key(key)?;
                Effect::None
            }
            Effect::HandleValuePicker(key) => {
                self.handle_value_picker_key(key);
                Effect::None
            }
        })
    }

    /// Collection, environment and request an editor's unsaved edit belongs to.
    fn park_context(&self) -> String {
        format!(
            "{:?}|{:?}|{:?}|{:?}",
            self.active_collection,
            self.active_environment,
            self.environments_state.selected(),
            self.request_state.source.as_ref().map(|r| &r.path)
        )
    }

    /// Esc mid-edit: close the editor at once and keep it for the next open here.
    fn park_overlay(&mut self) {
        let overlay = std::mem::replace(&mut self.overlay, Overlay::None);
        self.parked = Some((self.park_context(), overlay));
        self.say("Edit kept · it comes back when you open this editor again");
    }

    /// Reopen a parked editor of this kind in the same context; one from elsewhere is dropped.
    fn unpark(&mut self, kind: fn(&Overlay) -> bool) -> bool {
        if !self.parked.as_ref().is_some_and(|(_, o)| kind(o)) {
            return false;
        }
        let (context, overlay) = self.parked.take().expect("checked above");
        if context != self.park_context() {
            self.say("An unsaved edit from another request or environment was dropped");
            return false;
        }
        self.overlay = overlay;
        self.say("Your unsaved edit is back · [Ctrl+c] discards it");
        true
    }

    fn open_secrets(&mut self) {
        if self.unpark(|o| matches!(o, Overlay::Secrets(_))) {
            return;
        }
        let Some(state) = self.secrets_overlay_state() else {
            self.say("Enter a collection first");
            return;
        };
        self.say(format!("Secrets: {}", state.title));
        self.overlay = Overlay::Secrets(state);
    }

    /// The active environment's mapping; no environment or none configured is empty.
    pub fn active_mapping(&self) -> EnvMapping {
        match (self.active_collection(), self.active_environment()) {
            (Some(collection), Some(environment)) => collection.secrets.mapping(&environment.name),
            _ => EnvMapping::default(),
        }
    }

    /// Apply the active environment's mapping: expand `include` into per-key
    /// references (keys are listed by the helper, values never come back), and tell
    /// interpolation which names stay placeholders. Session values set for the
    /// previous environment's mapped names are dropped.
    fn apply_mapping(&mut self) {
        let sessions = std::mem::take(&mut self.source_sessions);
        self.overrides.retain(|name, _| !sessions.contains(name));
        self.secret_bindings.clear();
        let Some(index) = self.active_collection else {
            return;
        };
        let mapping = self.active_mapping();
        let (bindings, errors) =
            bruno_core::environments::resolve_bindings(&mapping, &self.isolation);
        bruno_core::environments::apply_bindings(&mut self.collections[index].secrets, &bindings);
        self.secret_bindings = bindings;
        if let Some(error) = errors.into_iter().next() {
            self.fail(format!("Mapping: {error}"));
        }
    }

    /// Re-read the user config (it may have been edited) and re-apply the mapping.
    fn reload_secrets(&mut self) {
        if self.active_collection().is_none() {
            self.say("Enter a collection first");
            return;
        }
        self.reload_user_config();
        let previous = self.message.clone();
        self.apply_mapping();
        if let Some(error) = &self.config_error {
            self.fail(error.clone());
        } else if self.message == previous {
            self.say(format!(
                "Mapping reloaded · {} mapped",
                self.secret_bindings.len()
            ));
        }
        if let Overlay::Secrets(state) = &self.overlay
            && state.is_read_only()
            && let Some(state) = self.secrets_overlay_state()
        {
            self.overlay = Overlay::Secrets(state);
        }
    }

    fn reload_user_config(&mut self) {
        match apply_user_config(&mut self.collections, self.config_path.as_deref()) {
            Ok(sources) => {
                self.secret_sources = sources;
                self.config_error = None;
            }
            Err(error) => self.config_error = Some(error),
        }
    }

    fn open_secret_mapping(&mut self) {
        if self.unpark(|o| matches!(o, Overlay::SecretMapping(_))) {
            return;
        }
        let Some(collection) = self.active_collection() else {
            self.say("Enter a collection first");
            return;
        };
        if collection.environments.is_empty() {
            self.say("This collection has no environments to map");
            return;
        }
        if self.config_path.is_none() {
            self.say("Cannot locate ~/.config/rtui (HOME is not set)");
            return;
        }
        let index = self
            .environments_state
            .selected()
            .or(self.active_environment)
            .unwrap_or(0)
            .min(collection.environments.len() - 1);
        let (collection_name, environment_name) = (
            collection.name.clone(),
            collection.environments[index].name.clone(),
        );
        self.mapping_environment = Some(index);
        let state = secret_mapping::State::new(
            collection_name,
            environment_name,
            self.mapping_rows(index),
            self.secret_sources.clone(),
        );
        self.overlay = Overlay::SecretMapping(state);
        self.say(match &self.config_error {
            Some(error) => error.clone(),
            None => "Mapping editor · changes are saved to ~/.config/rtui/config.yaml".into(),
        });
    }

    /// Every variable the collection's requests use or the environment defines, with
    /// how the mapping currently provides it.
    fn mapping_rows(&self, environment_index: usize) -> Vec<secret_mapping::Row> {
        use secret_mapping::{Row, RowState};
        let Some(collection) = self.active_collection() else {
            return Vec::new();
        };
        let Some(environment) = collection.environments.get(environment_index) else {
            return Vec::new();
        };
        let mapping = collection.secrets.mapping(&environment.name);

        let mut names = Vec::new();
        collect_collection_placeholders(collection, &mut names);
        names.extend(environment.vars.iter().map(|entry| entry.name.clone()));
        names.extend(mapping.vars.keys().cloned());
        let mut included = BTreeMap::new();
        for (source, path) in &mapping.include {
            if let Ok(keys) = isolated::list_keys(&self.isolation, path) {
                for key in keys {
                    included.entry(key).or_insert_with(|| source.clone());
                }
            }
        }
        let runtime = runtime_variable_names(collection);
        let mut seen = std::collections::HashSet::new();
        names
            .into_iter()
            .filter(|name| !name.starts_with('?') && bruno::process_env_name(name).is_none())
            .filter(|name| seen.insert(name.clone()))
            .map(|name| {
                if let Some(binding) = mapping.vars.get(&name) {
                    let entry = match binding {
                        Binding::Value(value) => ConfigValue::Value(value.clone()),
                        other => ConfigValue::Reference(other.reference()),
                    };
                    return Row {
                        origin: binding.origin(),
                        reference: binding.reference(),
                        state: RowState::Mapped,
                        entry: Some(entry),
                        name,
                    };
                }
                if let Some(source) = included.get(&name) {
                    return Row {
                        origin: format!("env · {source}"),
                        reference: format!("include {source}"),
                        state: RowState::Included,
                        entry: None,
                        name,
                    };
                }
                let bru = environment
                    .vars
                    .iter()
                    .find(|entry| entry.name == name && entry.enabled && !entry.value.is_empty());
                let (origin, reference, state) = if runtime.contains(&name) {
                    (
                        "runtime",
                        "set by a response mapping".to_string(),
                        RowState::Runtime,
                    )
                } else if let Some(entry) = bru {
                    let shown = if environment.is_secret(&name) {
                        "<secret in .bru>".to_string()
                    } else {
                        entry.value.clone()
                    };
                    (".bru", shown, RowState::Bru)
                } else {
                    ("—", String::new(), RowState::Unmapped)
                };
                Row {
                    origin: origin.into(),
                    reference,
                    state,
                    entry: None,
                    name,
                }
            })
            .collect()
    }

    fn handle_secret_mapping_key(&mut self, key: KeyEvent) {
        use secret_mapping::Outcome;
        let Overlay::SecretMapping(state) = &mut self.overlay else {
            return;
        };
        let outcome = state.handle_key(key);
        match outcome {
            Outcome::None => {}
            Outcome::Close if state.step != secret_mapping::Step::List => self.park_overlay(),
            Outcome::Close => {
                self.overlay = Overlay::None;
                self.say("Mapping editor closed");
            }
            Outcome::Message(message) => self.say(message),
            Outcome::Set { var, value } => {
                if let Some(environment) = self.mapping_environment_name() {
                    self.write_mapping(&environment, &var, value.as_ref(), true);
                }
            }
            Outcome::Undo => match self.mapping_undo.pop() {
                Some((environment, var, previous)) => {
                    self.write_mapping(&environment, &var, previous.as_ref(), false);
                    if !self.message_text().starts_with("Mapping:") {
                        self.say(format!("Undone: {var} in {environment}"));
                    }
                }
                None => self.say("Nothing to undo"),
            },
            Outcome::LoadKeys { source } => {
                let path = self
                    .secret_sources
                    .iter()
                    .find_map(|info| match &info.kind {
                        secret_map::SourceKind::EnvFile(path) if info.name == source => {
                            Some(path.clone())
                        }
                        _ => None,
                    });
                let keys = match path {
                    Some(path) => isolated::list_keys(&self.isolation, &path),
                    None => Err(format!("no env file source named '{source}'")),
                };
                if let Overlay::SecretMapping(state) = &mut self.overlay {
                    match keys {
                        Ok(keys) if keys.is_empty() => {
                            self.say(format!("{source} has no keys yet"));
                        }
                        Ok(keys) => state.show_keys(source, keys),
                        Err(error) => self.fail(error),
                    }
                }
            }
            Outcome::AddSource { name, source } => {
                let Some(path) = self.config_path.clone() else {
                    return;
                };
                if let Err(error) = secret_map::add_source(&path, &name, &source) {
                    self.fail(format!("Mapping: {error}"));
                    return;
                }
                self.reload_user_config();
                self.say(format!("Source '{name}' added"));
                let sources = self.secret_sources.clone();
                let next = match &mut self.overlay {
                    Overlay::SecretMapping(state) => {
                        state.set_sources(sources);
                        state.continue_with_source(&name)
                    }
                    _ => Outcome::None,
                };
                if next != Outcome::None {
                    self.handle_secret_mapping_outcome(next);
                }
            }
            Outcome::SwitchEnvironment(offset) => {
                let Some(count) = self
                    .active_collection()
                    .map(|collection| collection.environments.len())
                else {
                    return;
                };
                let current = self.mapping_environment.unwrap_or(0) as isize;
                let next = (current + offset).rem_euclid(count as isize) as usize;
                self.mapping_environment = Some(next);
                self.refresh_mapping_editor();
            }
        }
    }

    /// Follow-up outcomes produced without a key press (e.g. after adding a source).
    fn handle_secret_mapping_outcome(&mut self, outcome: secret_mapping::Outcome) {
        if let secret_mapping::Outcome::LoadKeys { source } = outcome {
            let path = self
                .secret_sources
                .iter()
                .find_map(|info| match &info.kind {
                    secret_map::SourceKind::EnvFile(path) if info.name == source => {
                        Some(path.clone())
                    }
                    _ => None,
                });
            if let (Some(path), Overlay::SecretMapping(_)) = (path, &self.overlay) {
                match isolated::list_keys(&self.isolation, &path) {
                    Ok(keys) if !keys.is_empty() => {
                        if let Overlay::SecretMapping(state) = &mut self.overlay {
                            state.show_keys(source, keys);
                        }
                    }
                    Ok(_) => self.say(format!(
                        "Source '{source}' added · the file has no keys yet"
                    )),
                    Err(error) => self.fail(error),
                }
            }
        }
    }

    fn mapping_environment_name(&self) -> Option<String> {
        let collection = self.active_collection()?;
        collection
            .environments
            .get(self.mapping_environment?)
            .map(|environment| environment.name.clone())
    }

    /// Persist one entry, reload the config, re-apply the active mapping and refresh
    /// the editor. `record` pushes the previous entry onto the undo stack.
    fn write_mapping(
        &mut self,
        environment: &str,
        var: &str,
        value: Option<&ConfigValue>,
        record: bool,
    ) {
        let (Some(path), Some(collection)) = (
            self.config_path.clone(),
            self.active_collection()
                .map(|collection| collection.path.clone()),
        ) else {
            return;
        };
        match secret_map::set_var(&path, &collection, environment, var, value) {
            Ok(previous) => {
                if record {
                    self.mapping_undo
                        .push((environment.to_string(), var.to_string(), previous));
                }
                self.say(match value {
                    Some(_) => format!("Mapped {var} in {environment} · [u]ndo"),
                    None => format!("Unmapped {var} in {environment} · [u]ndo"),
                });
            }
            Err(error) => {
                self.fail(format!("Mapping: {error}"));
                return;
            }
        }
        let message = self.message.clone();
        self.reload_user_config();
        self.apply_mapping();
        self.message = message;
        self.refresh_mapping_editor();
    }

    fn refresh_mapping_editor(&mut self) {
        let Some(index) = self.mapping_environment else {
            return;
        };
        let rows = self.mapping_rows(index);
        let name = self.mapping_environment_name().unwrap_or_default();
        let sources = self.secret_sources.clone();
        if let Overlay::SecretMapping(state) = &mut self.overlay {
            state.environment = name;
            state.set_sources(sources);
            state.set_rows(rows);
        }
    }

    /// Set a session value for a mapped name; it wins over the mapping until the
    /// environment changes.
    fn set_source_session(&mut self, name: &str, value: String) {
        if !self.source_sessions.iter().any(|existing| existing == name) {
            self.source_sessions.push(name.to_string());
        }
        self.overrides.insert(name.to_string(), value);
    }

    pub fn environments_summary(&self) -> environments::Summary {
        let Some(collection) = self.active_collection() else {
            return environments::Summary::default();
        };
        let mut summary =
            bruno_core::environments::summary(collection, &self.secret_bindings, &self.overrides);
        for ((_, danger), environment) in summary.badges.iter_mut().zip(&collection.environments) {
            *danger |= looks_like_production(&environment.name);
        }
        summary
    }

    /// Status-line text for the active environment (`Production · 1p`) and whether it is
    /// marked `danger`.
    pub fn environment_status(&self) -> Option<(String, bool)> {
        let environment = self.active_environment()?;
        let mapping = self.active_mapping();
        let danger = self.is_danger();
        if mapping.is_empty() {
            return Some((environment.name.clone(), danger));
        }
        Some((
            format!("{} · {}", environment.name, mapping.badge()),
            danger,
        ))
    }

    fn secrets_overlay_state(&self) -> Option<secrets::State> {
        let collection = self.active_collection()?;
        let environment = self
            .active_environment()
            .map(|environment| environment.name.clone());
        if self.secret_bindings.is_empty() {
            let title = match &environment {
                Some(name) => format!("{name} · .env"),
                None => ".env".into(),
            };
            return Some(secrets::State::new(&collection.process_env).with_title(title));
        }
        let entries = self
            .secret_bindings
            .iter()
            .map(|(name, binding)| (name.clone(), binding.reference()))
            .collect();
        let status = self
            .secret_bindings
            .iter()
            .map(|(name, binding)| {
                let status = if self.overrides.contains_key(name) {
                    "session".to_string()
                } else {
                    binding.origin()
                };
                (name.clone(), status)
            })
            .collect();
        let config = self.config_path.as_ref().map_or_else(
            || "the rtui config".into(),
            |path| path.display().to_string(),
        );
        Some(secrets::State::read_only(
            format!("{} · mapping (read-only)", environment.unwrap_or_default()),
            entries,
            status,
            HashMap::new(),
            format!("Values are resolved only when sending. Edit {config}, then [r]eload."),
        ))
    }

    fn open_variables(&mut self) {
        if self.unpark(|o| matches!(o, Overlay::Variables(_))) {
            return;
        }
        let Some(request) = self.request_state.effective_request() else {
            self.say("Load a request first");
            return;
        };
        let Some(collection_index) = self.active_collection else {
            self.say("Enter a collection first");
            return;
        };

        let collection = &self.collections[collection_index];
        let environment = self
            .active_environment
            .and_then(|env_index| collection.environments.get(env_index));
        let context = VarContext::build(collection, environment, &self.overrides);
        let entries = request_variables(&request, &context);
        self.overlay = Overlay::Variables(variables::State::new(entries));
        self.say("Request variables opened");
    }

    fn open_mappings(&mut self) {
        if self.unpark(|o| matches!(o, Overlay::Mappings(_))) {
            return;
        }
        let Some(request) = &self.request_state.source else {
            self.say("Load a request first");
            return;
        };
        self.overlay = Overlay::Mappings(mappings::State::new(
            request.post_response_mappings.clone(),
            mappings::Scope::Request,
        ));
        self.say("Response mappings opened");
    }

    fn open_collection_mappings(&mut self) {
        if self.unpark(|o| matches!(o, Overlay::CollectionMappings(_))) {
            return;
        }
        let Some(collection) = self.active_collection() else {
            self.say("Enter a collection first");
            return;
        };
        self.overlay = Overlay::CollectionMappings(mappings::State::new(
            collection.post_response_mappings.clone(),
            mappings::Scope::Collection,
        ));
        self.say("Collection response mappings opened");
    }

    fn open_mapping_value_picker(&mut self) {
        let stashed = match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Mappings(state) => Some((mappings::Scope::Request, state)),
            Overlay::CollectionMappings(state) => Some((mappings::Scope::Collection, state)),
            other => {
                self.overlay = other;
                None
            }
        };
        if stashed.is_none() {
            self.say("Open the mapping editor first");
            return;
        }
        let Some(response) = &self.response else {
            if let Some((scope, state)) = stashed {
                self.restore_mapping_editor(scope, state);
            }
            self.say("No JSON response available for path picker");
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.body) else {
            if let Some((scope, state)) = stashed {
                self.restore_mapping_editor(scope, state);
            }
            self.say("Response body is not JSON");
            return;
        };
        let entries = mapping_source_entries(&value, response);
        if entries.is_empty() {
            if let Some((scope, state)) = stashed {
                self.restore_mapping_editor(scope, state);
            }
            self.say("No JSON scalar paths found");
            return;
        }
        self.mapping_editor_stash = stashed;
        self.overlay = Overlay::MappingValuePicker(value_picker::State::new(entries));
        self.say("Mapping JSON path picker opened");
    }

    fn open_value_picker(&mut self) {
        let Some(response) = &self.response else {
            self.say("No response yet");
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.body) else {
            self.say("Response body is not JSON");
            return;
        };
        let entries = json_value_entries(&value);
        if entries.is_empty() {
            self.say("Response JSON has no scalar values");
            return;
        }
        self.overlay = Overlay::ValuePicker(value_picker::State::new(entries));
        self.say("JSON value picker opened");
    }

    /// Select a saved request at startup; sending remains an explicit user action.
    pub fn open_request(&mut self, path: &std::path::Path) -> Result<()> {
        let wanted = path.canonicalize()?;
        for index in 0..self.collections.len() {
            self.collections_state.enter(&self.collections[index]);
            let row = self.collections_state.rows.iter().position(|row| {
                row.request.as_ref().is_some_and(|request| {
                    request.path.canonicalize().is_ok_and(|path| path == wanted)
                })
            });
            if let Some(row) = row {
                self.collections_state.collections.select(Some(index));
                self.enter_selected_collection();
                self.collections_state.requests.select(Some(row));
                self.load_selected_request();
                return Ok(());
            }
        }
        anyhow::bail!(
            "Request {} is not in a discovered collection",
            wanted.display()
        )
    }

    fn enter_selected_collection(&mut self) {
        let Some(index) = self.collections_state.selected_collection() else {
            return;
        };
        let Some(collection) = self.collections.get(index) else {
            return;
        };

        let env_len = collection.environments.len();
        self.collections_state.enter(collection);
        self.active_collection = Some(index);
        self.environments_state.clamp(env_len);
        self.active_environment =
            (env_len > 0).then(|| self.environments_state.selected().unwrap_or(0));
        self.say(match &self.config_error {
            Some(error) => format!("Collection: {} · {error}", collection.name),
            None => format!("Collection: {}", collection.name),
        });
        self.apply_mapping();
    }

    fn load_selected_request(&mut self) {
        let Some(request) = self.collections_state.selected_request().cloned() else {
            return;
        };
        self.say(format!("Loaded {}", request.name));
        self.request_state.load(request);
        self.focus = Focus::Request;
    }

    fn edit_request(&mut self, key: KeyEvent) {
        match self.request_state.field {
            Field::Body => {
                let _ = self.request_state.body.input(key);
            }
            Field::Url => match key.code {
                KeyCode::Backspace => {
                    self.request_state.url.pop();
                }
                KeyCode::Char(ch) => self.request_state.url.push(ch),
                _ => {}
            },
            Field::Headers => match key.code {
                KeyCode::Enter => self.request_state.headers.push('\n'),
                KeyCode::Backspace => {
                    self.request_state.headers.pop();
                }
                KeyCode::Char(ch) => self.request_state.headers.push(ch),
                _ => {}
            },
        }
    }

    fn trigger_send(&mut self) {
        let Some(request) = self.request_state.effective_request() else {
            self.say("No request loaded");
            return;
        };
        let Some(context) = self.send_context() else {
            self.say("Enter a collection first");
            return;
        };
        let outcome = send::plan(
            &context,
            request,
            self.request_state.is_modified(),
            self.runner,
            self.bruno_cli.as_ref(),
        );
        match outcome {
            send::Outcome::Rejected(reason) => self.say(reason),
            send::Outcome::Missing(missing) => {
                self.say("Missing variables — enter values");
                self.overlay = Overlay::Prompt(prompt::State::new(missing));
            }
            send::Outcome::Ready(job) => {
                if self.confirm_dispatch() {
                    self.start_send(job);
                }
            }
        }
    }

    /// The active collection and environment with the session state a send uses.
    fn send_context(&self) -> Option<send::Context<'_>> {
        Some(send::Context {
            collection: self.active_collection()?,
            environment: self.active_environment(),
            overrides: &self.overrides,
            bindings: &self.secret_bindings,
        })
    }

    /// `METHOD url` of the loaded request, for confirmations.
    fn request_label(&self) -> String {
        match &self.request_state.source {
            Some(request) => format!("{} {}", request.method.as_str(), self.request_state.url),
            None => "no request loaded".into(),
        }
    }

    /// The active environment is production: marked `danger` or named like it.
    pub fn is_danger(&self) -> bool {
        self.active_mapping().danger
            || self
                .active_environment()
                .is_some_and(|environment| looks_like_production(&environment.name))
    }

    /// The last step before a request leaves: production environments ask first.
    fn confirm_dispatch(&mut self) -> bool {
        if std::mem::take(&mut self.send_confirmed) || !self.is_danger() {
            return true;
        }
        let name = self
            .active_environment()
            .map(|environment| environment.name.clone())
            .unwrap_or_default();
        self.confirm = Some((
            Confirm::new(
                "Send to production?",
                self.request_label(),
                format!("environment {name}: the request really runs there"),
            ),
            Confirmed::Send,
        ));
        false
    }

    fn generate_curl(&mut self) {
        let Some(request) = self.request_state.effective_request() else {
            self.say("No request loaded");
            return;
        };
        let Some(context) = self.send_context() else {
            self.say("Enter a collection first");
            return;
        };
        let curl = curl::for_request(&context, &request);
        self.say(if curl.uses_env {
            "curl uses $RTUI_* for mapped secrets · run it in `rtui env` · [y]ank".into()
        } else if curl.missing == 0 {
            "curl generated with secrets masked · [y]ank  [Esc] close".into()
        } else {
            format!(
                "curl generated ({} unresolved var(s) left as placeholders)",
                curl.missing
            )
        });
        self.overlay = Overlay::Curl(curl.command);
    }

    fn handle_curl_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') => {
                if let Overlay::Curl(command) = &self.overlay {
                    let copied = clipboard::copy_to_clipboard(command);
                    self.copied(copied, "Copied curl to clipboard".into());
                }
            }
            KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('q') => {
                self.overlay = Overlay::None;
            }
            _ => {}
        }
    }

    fn start_send(&mut self, job: send::Job) {
        self.response = None;
        self.error = None;
        self.response_state.reset();
        // Keep rtui mappings as a session bridge between separate CLI invocations.
        // Bruno runs the real scripts; these parsed mappings mirror simple setVar and
        // setEnvVar assignments back into rtui's own variable viewer.
        self.pending_mappings = self.current_post_response_mappings();
        self.sending = true;
        self.send_backend = Some(job.backend);
        self.say(job.message.clone());
        let isolation = self.isolation.clone();
        self.send = Some(SendHandle::spawn_job(move || job.run(&isolation)));
    }

    fn current_post_response_mappings(&self) -> Vec<Mapping> {
        let mut mappings = Vec::new();
        if let Some(collection) = self.active_collection() {
            mappings.extend(collection.post_response_mappings.clone());
        }
        if let Some(request) = &self.request_state.source {
            mappings.extend(request.post_response_mappings.clone());
        }
        mappings
    }

    fn apply_response_mappings(&mut self, response: &Response) -> Result<usize> {
        let mappings = std::mem::take(&mut self.pending_mappings);
        if mappings.is_empty() {
            return Ok(0);
        }

        let mut applied = 0usize;
        let mut persist_env = false;

        for mapping in mappings {
            let Some(value) = bruno::apply_mapping(&mapping, response) else {
                continue;
            };
            match mapping.target {
                MappingTarget::Runtime => {
                    self.overrides.insert(mapping.name, value);
                    applied += 1;
                }
                // Same rule as the variables editor: secret and mapped names stay
                // in the session and are never written to the environment file.
                MappingTarget::Environment
                    if self.secret_bindings.contains_key(&mapping.name)
                        || self
                            .active_environment()
                            .is_some_and(|environment| environment.is_secret(&mapping.name)) =>
                {
                    self.overrides.insert(mapping.name, value);
                    applied += 1;
                }
                MappingTarget::Environment => {
                    self.set_environment_value(&mapping.name, &value);
                    if mapping.persist {
                        persist_env = true;
                    }
                    applied += 1;
                }
            }
        }

        if persist_env {
            self.persist_active_environment()?;
        }

        Ok(applied)
    }

    fn handle_prompt_key(&mut self, key: KeyEvent) {
        enum Outcome {
            Idle,
            Cancel,
            Entry(Option<(String, String)>, bool),
        }

        let outcome = match &mut self.overlay {
            Overlay::Prompt(state) => match key.code {
                KeyCode::Esc => Outcome::Cancel,
                KeyCode::Enter => {
                    let entry = state.take_current();
                    Outcome::Entry(entry, state.is_done())
                }
                KeyCode::Backspace => {
                    state.backspace();
                    Outcome::Idle
                }
                KeyCode::Char(ch) => {
                    state.push(ch);
                    Outcome::Idle
                }
                _ => Outcome::Idle,
            },
            _ => Outcome::Idle,
        };

        match outcome {
            Outcome::Idle => {}
            Outcome::Cancel => {
                self.overlay = Overlay::None;
                self.say("Cancelled");
            }
            Outcome::Entry(entry, done) => {
                if let Some((name, value)) = entry {
                    self.overrides.insert(name, value);
                }
                if done {
                    self.overlay = Overlay::None;
                    self.trigger_send();
                }
            }
        }
    }

    fn handle_secrets_key(&mut self, key: KeyEvent) -> Result<()> {
        enum Outcome {
            None,
            Park,
            Close,
            Save,
            Deleted(String),
            Error(String),
            Reload,
            Session(String, String),
        }

        let outcome = match &mut self.overlay {
            Overlay::Secrets(state) => match state.mode {
                secrets::Mode::Browse if state.is_read_only() => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.move_up();
                        Outcome::None
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.move_down();
                        Outcome::None
                    }
                    KeyCode::Char('r') => Outcome::Reload,
                    KeyCode::Enter => {
                        state.start_session_value();
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
                secrets::Mode::Edit { .. } if state.is_read_only() => match key.code {
                    KeyCode::Esc => Outcome::Park,
                    KeyCode::Enter => match state.take_session_value() {
                        Some((key, value)) => Outcome::Session(key, value),
                        None => Outcome::None,
                    },
                    KeyCode::Backspace => {
                        state.backspace();
                        Outcome::None
                    }
                    KeyCode::Char(ch) => {
                        state.push_char(ch);
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
                secrets::Mode::Browse if state.delete_pending => match key.code {
                    KeyCode::Char('y') => {
                        state.delete_pending = false;
                        match state.delete_selected() {
                            Some(key) => Outcome::Deleted(key),
                            None => Outcome::None,
                        }
                    }
                    KeyCode::Char('n') | KeyCode::Esc => {
                        state.delete_pending = false;
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
                secrets::Mode::Browse => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.move_up();
                        Outcome::None
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.move_down();
                        Outcome::None
                    }
                    KeyCode::Char('a') => {
                        state.start_add();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Enter | KeyCode::Char('e') => {
                        state.start_edit();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char('d') => {
                        state.delete_pending = state.list.selected().is_some();
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
                secrets::Mode::Edit { .. } => match key.code {
                    KeyCode::Esc => Outcome::Park,
                    KeyCode::Tab | KeyCode::BackTab => {
                        state.switch_field();
                        Outcome::None
                    }
                    KeyCode::Enter => match state.save_edit() {
                        Ok(()) => Outcome::Save,
                        Err(message) => Outcome::Error(message.to_string()),
                    },
                    KeyCode::Backspace => {
                        state.backspace();
                        Outcome::None
                    }
                    KeyCode::Char(ch) => {
                        state.push_char(ch);
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
            },
            _ => Outcome::None,
        };

        match outcome {
            Outcome::None => {}
            Outcome::Park => self.park_overlay(),
            Outcome::Close => {
                self.overlay = Overlay::None;
                self.say("Secrets editor closed");
            }
            Outcome::Reload => self.reload_secrets(),
            Outcome::Session(key, value) => {
                self.set_source_session(&key, value);
                self.say(format!(
                    "Session value set: {key} · the mapping is unchanged"
                ));
                if let Some(state) = self.secrets_overlay_state() {
                    self.overlay = Overlay::Secrets(state);
                }
            }
            Outcome::Save | Outcome::Deleted(_) => {
                let Some(file) = self.persist_secrets()? else {
                    return Ok(());
                };
                let saved: String = match outcome {
                    Outcome::Save => format!("Secrets saved to {}", file.display()),
                    Outcome::Deleted(key) => format!("Deleted secret: {key}"),
                    _ => unreachable!(),
                };
                self.say(self.with_gitignore_warning(saved, &file));
            }
            Outcome::Error(message) => {
                self.say(message);
            }
        }

        Ok(())
    }

    fn handle_mappings_key(&mut self, key: KeyEvent) -> Result<()> {
        enum Outcome {
            None,
            Park,
            Close,
            Save,
            Deleted(String),
            Error(String),
            OpenPicker,
        }

        let outcome = match &mut self.overlay {
            Overlay::Mappings(state) => match state.mode {
                mappings::Mode::Browse if state.delete_pending => match key.code {
                    KeyCode::Char('y') => {
                        state.delete_pending = false;
                        match state.delete_selected() {
                            Some(name) => Outcome::Deleted(name),
                            None => Outcome::None,
                        }
                    }
                    KeyCode::Char('n') | KeyCode::Esc => {
                        state.delete_pending = false;
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
                mappings::Mode::Browse => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.move_up();
                        Outcome::None
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.move_down();
                        Outcome::None
                    }
                    KeyCode::Char('a') => {
                        state.start_add();
                        Outcome::None
                    }
                    KeyCode::Enter | KeyCode::Char('e') => {
                        state.start_edit();
                        Outcome::None
                    }
                    KeyCode::Char('d') => {
                        state.delete_pending = state.list.selected().is_some();
                        Outcome::None
                    }
                    KeyCode::Char('y') => Outcome::OpenPicker,
                    _ => Outcome::None,
                },
                mappings::Mode::Edit { .. } => match key.code {
                    KeyCode::Esc => Outcome::Park,
                    KeyCode::Tab | KeyCode::BackTab => {
                        state.switch_field();
                        Outcome::None
                    }
                    KeyCode::Char('t') if key.modifiers == KeyModifiers::CONTROL => {
                        state.toggle_target();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => {
                        state.toggle_persist();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char('y') if key.modifiers == KeyModifiers::CONTROL => {
                        Outcome::OpenPicker
                    }
                    KeyCode::Enter => match state.save_edit() {
                        Ok(()) => Outcome::Save,
                        Err(message) => Outcome::Error(message.to_string()),
                    },
                    KeyCode::Backspace => {
                        state.backspace();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char(ch) => {
                        state.push_char(ch);
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
            },
            _ => Outcome::None,
        };

        match outcome {
            Outcome::None => {}
            Outcome::Park => self.park_overlay(),
            Outcome::Close => {
                self.overlay = Overlay::None;
                self.say("Response mappings closed");
            }
            Outcome::OpenPicker => {
                self.open_mapping_value_picker();
            }
            Outcome::Save | Outcome::Deleted(_) => {
                self.persist_request_mappings()?;
                self.say(match outcome {
                    Outcome::Save => "Response mappings saved to request .bru".into(),
                    Outcome::Deleted(name) => format!("Deleted mapping: {name}"),
                    _ => unreachable!(),
                });
            }
            Outcome::Error(message) => {
                self.say(message);
            }
        }

        Ok(())
    }

    fn handle_collection_mappings_key(&mut self, key: KeyEvent) -> Result<()> {
        enum Outcome {
            None,
            Park,
            Close,
            Save,
            Deleted(String),
            Error(String),
            OpenPicker,
        }

        let outcome = match &mut self.overlay {
            Overlay::CollectionMappings(state) => match state.mode {
                mappings::Mode::Browse if state.delete_pending => match key.code {
                    KeyCode::Char('y') => {
                        state.delete_pending = false;
                        match state.delete_selected() {
                            Some(name) => Outcome::Deleted(name),
                            None => Outcome::None,
                        }
                    }
                    KeyCode::Char('n') | KeyCode::Esc => {
                        state.delete_pending = false;
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
                mappings::Mode::Browse => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.move_up();
                        Outcome::None
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.move_down();
                        Outcome::None
                    }
                    KeyCode::Char('a') => {
                        state.start_add();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Enter | KeyCode::Char('e') => {
                        state.start_edit();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char('d') => {
                        state.delete_pending = state.list.selected().is_some();
                        Outcome::None
                    }
                    KeyCode::Char('y') => Outcome::OpenPicker,
                    _ => Outcome::None,
                },
                mappings::Mode::Edit { .. } => match key.code {
                    KeyCode::Esc => Outcome::Park,
                    KeyCode::Tab | KeyCode::BackTab => {
                        state.switch_field();
                        Outcome::None
                    }
                    KeyCode::Char('t') if key.modifiers == KeyModifiers::CONTROL => {
                        state.toggle_target();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => {
                        state.toggle_persist();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char('y') if key.modifiers == KeyModifiers::CONTROL => {
                        Outcome::OpenPicker
                    }
                    KeyCode::Enter => match state.save_edit() {
                        Ok(()) => Outcome::Save,
                        Err(message) => Outcome::Error(message.to_string()),
                    },
                    KeyCode::Backspace => {
                        state.backspace();
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    KeyCode::Char(ch) => {
                        state.push_char(ch);
                        self.refresh_mapping_preview();
                        Outcome::None
                    }
                    _ => Outcome::None,
                },
            },
            _ => Outcome::None,
        };

        match outcome {
            Outcome::None => {}
            Outcome::Park => self.park_overlay(),
            Outcome::Close => {
                self.overlay = Overlay::None;
                self.say("Collection response mappings closed");
            }
            Outcome::OpenPicker => {
                self.open_mapping_value_picker();
            }
            Outcome::Save | Outcome::Deleted(_) => {
                self.persist_collection_mappings()?;
                self.say(match outcome {
                    Outcome::Save => "Collection response mappings saved to collection.bru".into(),
                    Outcome::Deleted(name) => format!("Deleted collection mapping: {name}"),
                    _ => unreachable!(),
                });
            }
            Outcome::Error(message) => {
                self.say(message);
            }
        }

        Ok(())
    }

    fn handle_mapping_value_picker_key(&mut self, key: KeyEvent) {
        let mut should_close = false;
        let mut selected = None;

        if let Overlay::MappingValuePicker(state) = &mut self.overlay {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => should_close = true,
                KeyCode::Up | KeyCode::Char('k') => state.move_up(),
                KeyCode::Down | KeyCode::Char('j') => state.move_down(),
                KeyCode::Enter | KeyCode::Char('y') => selected = state.selected().cloned(),
                _ => {}
            }
        }

        if let Some(entry) = selected {
            let source = entry.path;
            if let Some((scope, mut state)) = self.mapping_editor_stash.take() {
                state.source_input = source.clone();
                state.preview = Some(format!("Preview: {}", entry.value));
                self.restore_mapping_editor(scope, state);
            } else {
                self.overlay = Overlay::None;
            }
            self.say(format!("Inserted mapping path: {source}"));
            return;
        }

        if should_close {
            if let Some((scope, state)) = self.mapping_editor_stash.take() {
                self.restore_mapping_editor(scope, state);
            } else {
                self.overlay = Overlay::None;
            }
            self.say("Mapping JSON path picker closed");
        }
    }

    fn restore_mapping_editor(&mut self, scope: mappings::Scope, state: mappings::State) {
        self.overlay = match scope {
            mappings::Scope::Request => Overlay::Mappings(state),
            mappings::Scope::Collection => Overlay::CollectionMappings(state),
        };
    }

    fn refresh_mapping_preview(&mut self) {
        let response = self.response.as_ref();
        match &mut self.overlay {
            Overlay::Mappings(state) | Overlay::CollectionMappings(state) => {
                state.preview = response.and_then(|response| {
                    let expr = bruno::parse_mapping_expr(state.source_input.trim())?;
                    bruno::apply_mapping(
                        &Mapping {
                            target: state.target,
                            name: state.name_input.clone(),
                            persist: state.persist,
                            expr,
                        },
                        response,
                    )
                    .map(|value| format!("Preview: {value}"))
                });
            }
            _ => {}
        }
    }

    fn handle_variables_key(&mut self, key: KeyEvent) -> Result<()> {
        enum Outcome {
            None,
            Park,
            Close,
            StartEdit,
            Save(String, String, bool),
        }

        let outcome = match &mut self.overlay {
            Overlay::Variables(state) if state.editing => match key.code {
                KeyCode::Esc => Outcome::Park,
                KeyCode::Enter => match state.save_edit() {
                    Some((name, value, secret)) => Outcome::Save(name, value, secret),
                    None => Outcome::None,
                },
                KeyCode::Backspace => {
                    state.backspace();
                    Outcome::None
                }
                KeyCode::Char(ch) => {
                    state.push_char(ch);
                    Outcome::None
                }
                _ => Outcome::None,
            },
            Overlay::Variables(state) => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                KeyCode::Up | KeyCode::Char('k') => {
                    state.move_up();
                    Outcome::None
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    state.move_down();
                    Outcome::None
                }
                KeyCode::Enter | KeyCode::Char('e') => Outcome::StartEdit,
                _ => Outcome::None,
            },
            _ => Outcome::None,
        };

        match outcome {
            Outcome::None => {}
            Outcome::Park => self.park_overlay(),
            Outcome::Close => {
                self.overlay = Overlay::None;
                self.say("Request variables closed");
            }
            Outcome::StartEdit => {
                let can_edit_without_environment = match &self.overlay {
                    Overlay::Variables(state) => state
                        .selected()
                        .map(|(_, entry)| {
                            entry.secret || bruno::process_env_name(&entry.name).is_some()
                        })
                        .unwrap_or(false),
                    _ => false,
                };
                if self.active_environment.is_none() && !can_edit_without_environment {
                    self.say("Select an environment first to save variable values");
                } else if let Overlay::Variables(state) = &mut self.overlay {
                    state.start_edit();
                }
            }
            Outcome::Save(name, value, secret) => {
                if self.secret_bindings.contains_key(&name) {
                    // Mapped names are never written anywhere from the TUI.
                    self.set_source_session(&name, value);
                    self.say(format!(
                        "Session value set: {name} · the mapping is unchanged"
                    ));
                } else if let Some(process_name) = bruno::process_env_name(&name) {
                    let file = self.persist_process_env_var(process_name, &value)?;
                    self.say(self.with_gitignore_warning(
                        format!("Saved secret to .env: {process_name}"),
                        &file,
                    ));
                } else if secret {
                    // Bruno's encrypted desktop secret store is not available to a
                    // standalone CLI process. Keep this value in the rtui session and
                    // pass it through a mode-0600 temporary environment at send time.
                    self.overrides.insert(name.clone(), value);
                    self.say(format!("Session secret set: {name}"));
                } else {
                    self.persist_environment_var(&name, &value)?;
                    self.overrides.insert(name.clone(), value);
                    self.say(format!("Saved variable: {name}"));
                }
            }
        }

        Ok(())
    }

    fn handle_value_picker_key(&mut self, key: KeyEvent) {
        let mut should_close = false;
        let mut copied = None;

        if let Overlay::ValuePicker(state) = &mut self.overlay {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => should_close = true,
                KeyCode::Up | KeyCode::Char('k') => state.move_up(),
                KeyCode::Down | KeyCode::Char('j') => state.move_down(),
                KeyCode::Enter | KeyCode::Char('y') => {
                    copied = state.selected().cloned();
                }
                _ => {}
            }
        }

        let purpose = match &self.overlay {
            Overlay::ValuePicker(state) => state.purpose,
            _ => Purpose::Copy,
        };

        if let Some(entry) = copied {
            match purpose {
                Purpose::Copy => {
                    let copied = clipboard::copy_to_clipboard(&entry.value);
                    if copied {
                        self.overlay = Overlay::None;
                    }
                    self.copied(copied, format!("Copied JSON value: {}", entry.path));
                }
                Purpose::Capture => {
                    self.overlay = Overlay::None;
                    self.save_capture(&capture_key(&entry.path), entry.value);
                }
            }
            return;
        }

        if should_close {
            self.overlay = Overlay::None;
            self.say(match purpose {
                Purpose::Copy => "JSON value picker closed",
                Purpose::Capture => "Capture cancelled · nothing saved",
            });
        }
    }

    /// Write the `.env` editor's values (only offered when no mapping is active).
    fn persist_secrets(&mut self) -> Result<Option<PathBuf>> {
        let Some(index) = self.active_collection else {
            return Ok(None);
        };
        let values = match &self.overlay {
            Overlay::Secrets(state) if !state.is_read_only() => state.as_map(),
            _ => return Ok(None),
        };
        self.overrides
            .retain(|name, _| bruno::process_env_name(name).is_none());
        let file = PathBuf::from(".env");
        let collection = &mut self.collections[index];
        bruno::store_dotenv_file(&collection.path, &file, &values)?;
        collection.process_env = values;
        Ok(Some(file))
    }

    /// Store one value in the collection `.env` (Bruno's `process.env`).
    fn persist_process_env_var(&mut self, name: &str, value: &str) -> Result<PathBuf> {
        let file = PathBuf::from(".env");
        let Some(index) = self.active_collection else {
            return Ok(file);
        };
        self.overrides
            .retain(|reference, _| bruno::process_env_name(reference) != Some(name));
        let collection = &mut self.collections[index];
        collection
            .process_env
            .insert(name.to_string(), value.to_string());
        bruno::store_dotenv_file(&collection.path, &file, &collection.process_env)?;
        Ok(file)
    }

    fn with_gitignore_warning(&self, message: String, file: &std::path::Path) -> String {
        let Some(collection) = self.active_collection() else {
            return message;
        };
        // Files outside the collection (the user's own config dir) are not in its repo.
        let inside = file.is_relative() || file.starts_with(&collection.path);
        let ignored = !inside || bruno::dotenv_file_is_gitignored(&collection.path, file);
        if ignored {
            message
        } else {
            format!(
                "{message} · WARNING: add {} to the collection .gitignore",
                file.display()
            )
        }
    }

    fn persist_request_mappings(&mut self) -> Result<()> {
        let mappings = match &self.overlay {
            Overlay::Mappings(state) => state.entries.clone(),
            _ => return Ok(()),
        };
        let Some(request) = &mut self.request_state.source else {
            return Ok(());
        };
        let path = request.path.clone();
        bruno::store_request_mappings(&path, &mappings)?;
        request.post_response_mappings = mappings.clone();
        self.update_loaded_request_mappings(&path, mappings);
        Ok(())
    }

    fn persist_collection_mappings(&mut self) -> Result<()> {
        let mappings = match &self.overlay {
            Overlay::CollectionMappings(state) => state.entries.clone(),
            _ => return Ok(()),
        };
        let Some(collection_index) = self.active_collection else {
            return Ok(());
        };
        let collection = &mut self.collections[collection_index];
        bruno::store_collection_mappings(&collection.path, &mappings)?;
        collection.post_response_mappings = mappings;
        Ok(())
    }

    fn update_loaded_request_mappings(
        &mut self,
        path: &std::path::Path,
        mappings: Vec<bruno_core::bruno::Mapping>,
    ) {
        if let Some(collection_index) = self.active_collection
            && let Some(collection) = self.collections.get_mut(collection_index)
        {
            update_request_nodes(&mut collection.nodes, path, &mappings);
        }
        for row in &mut self.collections_state.rows {
            if let Some(request) = &mut row.request
                && request.path == path
            {
                request.post_response_mappings = mappings.clone();
            }
        }
    }

    fn persist_environment_var(&mut self, name: &str, value: &str) -> Result<()> {
        self.set_environment_value(name, value);
        self.persist_active_environment()
    }

    fn set_environment_value(&mut self, name: &str, value: &str) {
        let Some(collection_index) = self.active_collection else {
            return;
        };
        let Some(environment_index) = self.active_environment else {
            return;
        };
        let collection = &mut self.collections[collection_index];
        let Some(environment) = collection.environments.get_mut(environment_index) else {
            return;
        };

        if let Some(entry) = environment.vars.iter_mut().find(|entry| entry.name == name) {
            entry.value = value.to_string();
            entry.enabled = true;
        } else {
            environment.vars.push(Entry::new(name, value, true));
            environment.vars.sort_by_key(|a| a.name.to_lowercase());
        }
    }

    fn persist_active_environment(&mut self) -> Result<()> {
        let Some(collection_index) = self.active_collection else {
            return Ok(());
        };
        let Some(environment_index) = self.active_environment else {
            return Ok(());
        };
        let collection = &mut self.collections[collection_index];
        let Some(environment) = collection.environments.get(environment_index) else {
            return Ok(());
        };
        bruno::store_environment(
            &environment.path,
            &environment.vars,
            &environment.secret_vars,
        )
    }

    /// `U`: pick the JSON value to keep as a secret. Nothing is written until the user
    /// confirms the shown name and value with Enter.
    fn open_capture_picker(&mut self) {
        if self.active_collection.is_none() {
            self.say("Enter a collection first");
            return;
        }
        let Some(response) = &self.response else {
            self.say("No response to capture from");
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.body) else {
            self.say("Response body is not JSON");
            return;
        };
        let entries = json_value_entries(&value);
        if entries.is_empty() {
            self.say("Response has no capture-able JSON value");
            return;
        }
        let selected = capture_candidate(&entries);
        self.overlay = Overlay::ValuePicker(value_picker::State::capture(entries, selected));
        self.say("Pick the value to save as a secret");
    }

    /// `Y`: the whole body (or the error) to the clipboard, JSON or not.
    fn copy_response_body(&mut self) {
        let (text, what) = match (&self.error, &self.response) {
            (Some(error), _) => (error.clone(), "error"),
            (None, Some(response)) => (response.body.clone(), "response body"),
            (None, None) => {
                self.say("No response yet");
                return;
            }
        };
        let copied = clipboard::copy_to_clipboard(&text);
        self.copied(copied, format!("Copied {what} ({} B)", text.len()));
    }

    fn save_capture(&mut self, key: &str, value: String) {
        if self.secret_bindings.contains_key(key) {
            self.set_source_session(key, value);
            self.say(format!(
                "{key} is mapped · captured value kept for this session"
            ));
            return;
        }
        let text = match self.persist_process_env_var(key, &value) {
            Ok(file) => self
                .with_gitignore_warning(format!("Captured {key} into {}", file.display()), &file),
            Err(error) => format!("Failed to save secret: {error:#}"),
        };
        self.say(text);
    }
}

/// The entry the capture picker starts on: a top-level token or id, else the first one.
fn capture_candidate(entries: &[value_picker::Entry]) -> usize {
    ["token", "access_token", "id", "uuid"]
        .iter()
        .find_map(|key| {
            let path = format!("$.{key}");
            entries.iter().position(|entry| entry.path == path)
        })
        .unwrap_or(0)
}

/// The secret name for a JSON path: its last field, upper-cased (`$.data.access_token`
/// becomes `ACCESS_TOKEN`, `$.items[0].id` becomes `ID`).
pub(crate) fn capture_key(path: &str) -> String {
    let field = path
        .rsplit('.')
        .map(|segment| segment.split('[').next().unwrap_or(""))
        .find(|segment| !segment.is_empty() && *segment != "$")
        .unwrap_or("value");
    let key: String = field
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if key.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{key}")
    } else {
        key
    }
}

fn json_scalar(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn json_value_entries(value: &serde_json::Value) -> Vec<value_picker::Entry> {
    let mut entries = Vec::new();
    collect_json_values(value, "$".to_string(), &mut entries);
    entries
}

fn mapping_source_entries(
    value: &serde_json::Value,
    response: &Response,
) -> Vec<value_picker::Entry> {
    let mut entries = vec![value_picker::Entry {
        path: "res.status".to_string(),
        value: "HTTP status code".to_string(),
    }];

    for (name, preview) in &response.headers {
        entries.push(value_picker::Entry {
            path: format!("res.getHeader({name:?})"),
            value: bruno_core::security::redact_header_value(name, preview),
        });
    }

    if let Some(object) = value.as_object() {
        for key in object.keys() {
            entries.push(value_picker::Entry {
                path: format!("res.body.{key}"),
                value: format!("JSON field $.{key}"),
            });
        }
    }

    for entry in json_value_entries(value) {
        entries.push(value_picker::Entry {
            path: entry.path.replacen("$.", "res.body.", 1),
            value: entry.value,
        });
    }

    entries
}

fn collect_json_values(
    value: &serde_json::Value,
    path: String,
    out: &mut Vec<value_picker::Entry>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                collect_json_values(value, format!("{path}.{key}"), out);
            }
        }
        serde_json::Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                collect_json_values(value, format!("{path}[{index}]"), out);
            }
        }
        serde_json::Value::Null => {}
        _ => {
            if let Some(value) = json_scalar(value) {
                out.push(value_picker::Entry { path, value });
            }
        }
    }
}

fn update_request_nodes(
    nodes: &mut [bruno_core::bruno::Node],
    path: &std::path::Path,
    mappings: &[bruno_core::bruno::Mapping],
) -> bool {
    for node in nodes {
        match node {
            bruno_core::bruno::Node::Folder { children, .. } => {
                if update_request_nodes(children, path, mappings) {
                    return true;
                }
            }
            bruno_core::bruno::Node::Request(request) => {
                if request.path == path {
                    request.post_response_mappings = mappings.to_vec();
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod key_tests {
    use super::*;

    fn app() -> App {
        let root = std::env::temp_dir().join(format!("rtui-key-tests-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let options = bruno_cli::Options {
            executable: "bru".into(),
            sandbox: bruno_core::BrunoSandbox::Safe,
            global_env: None,
            workspace_path: None,
            secrets_env_file: None,
        };
        App::new(root, Runner::Native, options).unwrap()
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
            .unwrap();
    }

    fn control(app: &mut App, character: char) {
        app.handle_key(KeyEvent::new(
            KeyCode::Char(character),
            KeyModifiers::CONTROL,
        ))
        .unwrap();
    }

    fn mapping_state(app: &App) -> &mappings::State {
        match &app.overlay {
            Overlay::Mappings(state) => state,
            _ => panic!("mappings overlay expected"),
        }
    }

    fn mappings_app(entries: Vec<Mapping>) -> App {
        let mut app = app();
        app.overlay = Overlay::Mappings(mappings::State::new(entries, mappings::Scope::Request));
        app
    }

    #[test]
    fn esc_mid_edit_closes_the_editor_and_keeps_the_edit_and_ctrl_c_discards() {
        let mut app = mappings_app(Vec::new());
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.overlay, Overlay::None));
        assert!(app.unpark(|o| matches!(o, Overlay::Mappings(_))));
        assert_eq!(mapping_state(&app).name_input, "x");
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(matches!(mapping_state(&app).mode, mappings::Mode::Browse));
        assert_eq!(mapping_state(&app).name_input, "");
    }

    #[test]
    fn mapping_form_types_letters_and_toggles_only_with_control() {
        let mut app = mappings_app(Vec::new());
        press(&mut app, KeyCode::Char('a'));
        for character in "typo".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        let state = mapping_state(&app);
        assert_eq!(state.name_input, "typo");
        assert_eq!(state.target, MappingTarget::Runtime);
        assert!(matches!(app.overlay, Overlay::Mappings(_)));

        control(&mut app, 't');
        let state = mapping_state(&app);
        assert_eq!(state.target, MappingTarget::Environment);
        assert_eq!(state.name_input, "typo");
        control(&mut app, 'p');
        assert!(mapping_state(&app).persist);
        control(&mut app, 'x');
        assert_eq!(mapping_state(&app).name_input, "typo");
    }

    #[test]
    fn deleting_a_mapping_needs_an_explicit_yes() {
        let entry = Mapping {
            target: MappingTarget::Runtime,
            name: "token".into(),
            persist: false,
            expr: bruno::parse_mapping_expr("res.body.token").unwrap(),
        };
        let mut app = mappings_app(vec![entry]);
        press(&mut app, KeyCode::Char('d'));
        assert!(mapping_state(&app).delete_pending);
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(mapping_state(&app).entries.len(), 1);
        press(&mut app, KeyCode::Char('n'));
        assert!(!mapping_state(&app).delete_pending);
        assert_eq!(mapping_state(&app).entries.len(), 1);
        press(&mut app, KeyCode::Char('d'));
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(mapping_state(&app).entries.is_empty());
    }

    #[test]
    fn deleting_a_secret_needs_an_explicit_yes() {
        let mut app = app();
        let values = HashMap::from([(String::from("API_KEY"), String::from("value"))]);
        app.overlay = Overlay::Secrets(secrets::State::new(&values));
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Esc);
        match &app.overlay {
            Overlay::Secrets(state) => {
                assert_eq!(state.entries.len(), 1);
                assert!(!state.delete_pending);
            }
            _ => panic!("Esc must cancel the deletion, not close the editor"),
        }
    }

    #[test]
    fn modifier_chords_do_not_trigger_letter_actions_and_ctrl_c_never_quits() {
        let mut app = app();
        for modifier in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            for character in ['q', 's'] {
                let effect = app
                    .handle_key(KeyEvent::new(KeyCode::Char(character), modifier))
                    .unwrap();
                assert_eq!(effect, Effect::None);
            }
        }
        assert!(!app.sending);
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
                .unwrap(),
            Effect::None
        );
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
                .unwrap(),
            Effect::Quit
        );
    }

    #[test]
    fn e_and_shift_s_no_longer_open_secret_editors() {
        let mut app = app();
        app.focus = Focus::Environments;
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Char('S'));
        assert!(matches!(app.overlay, Overlay::None));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(
            app.message_text(),
            "Unknown Space key",
            "no h alias for help"
        );
        assert!(matches!(app.overlay, Overlay::None));
    }

    #[test]
    fn ctrl_c_closes_what_is_open() {
        let mut app = app();
        press(&mut app, KeyCode::Char('?'));
        assert!(matches!(app.overlay, Overlay::Help));
        control(&mut app, 'c');
        assert!(matches!(app.overlay, Overlay::None));
        press(&mut app, KeyCode::Char('/'));
        assert!(app.search_input.is_some());
        control(&mut app, 'c');
        assert!(app.search_input.is_none());
    }

    #[test]
    fn q_asks_while_a_request_is_in_flight() {
        let mut app = app();
        app.sending = true;
        press(&mut app, KeyCode::Char('q'));
        assert!(app.confirm.is_some());
        std::thread::sleep(Confirm::GUARD);
        press(&mut app, KeyCode::Char('n'));
        assert!(app.confirm.is_none());
        press(&mut app, KeyCode::Char('q'));
        std::thread::sleep(Confirm::GUARD);
        let effect = app
            .handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(effect, Effect::Quit);
    }

    #[test]
    fn q_closes_popups_instead_of_quitting() {
        let mut app = mappings_app(Vec::new());
        let effect = app
            .handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(effect, Effect::None);
        assert!(matches!(app.overlay, Overlay::None));
    }

    #[test]
    fn h_and_l_move_between_columns_and_ctrl_keys_in_all_directions() {
        let mut app = app();
        app.focus = Focus::Request;
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(app.focus, Focus::Environments);
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(app.focus, Focus::Request);
        control(&mut app, 'j');
        assert_eq!(app.focus, Focus::Response);
        control(&mut app, 'h');
        assert_eq!(app.focus, Focus::Collections);
        control(&mut app, 'k');
        assert_eq!(app.focus, Focus::Environments);
    }

    fn response_app(body: &str) -> App {
        let mut app = app();
        app.focus = Focus::Response;
        app.response = Some(Response {
            status: 200,
            status_text: "OK".into(),
            headers: Vec::new(),
            body: body.into(),
            time_ms: 1,
            size: body.len(),
            content_type: None,
        });
        app.response_state.max_scroll = 40;
        app.response_state.rows = 10;
        app.response_state.width = 20;
        app
    }

    #[test]
    fn capture_key_uses_the_last_field_of_the_path() {
        assert_eq!(capture_key("$.token"), "TOKEN");
        assert_eq!(capture_key("$.data.access_token"), "ACCESS_TOKEN");
        assert_eq!(capture_key("$.items[0].id"), "ID");
        assert_eq!(capture_key("$.ids[2]"), "IDS");
        assert_eq!(capture_key("$.user-name"), "USER_NAME");
        assert_eq!(capture_key("$.2fa"), "_2FA");
        assert_eq!(capture_key("$"), "VALUE");
    }

    #[test]
    fn capture_picker_starts_on_a_token_and_cancel_saves_nothing() {
        let value = serde_json::json!({"name": "x", "nested": {"a": 1}, "access_token": "t"});
        let entries = json_value_entries(&value);
        let selected = capture_candidate(&entries);
        assert_eq!(entries[selected].path, "$.access_token");

        let mut app = response_app("{}");
        app.overlay = Overlay::ValuePicker(value_picker::State::capture(entries, selected));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.overlay, Overlay::None));
        assert_eq!(app.message_text(), "Capture cancelled · nothing saved");
    }

    #[test]
    fn capture_needs_a_collection_before_it_opens_a_picker() {
        let mut app = response_app(r#"{"token": "t"}"#);
        app.active_collection = None;
        press(&mut app, KeyCode::Char('U'));
        assert!(matches!(app.overlay, Overlay::None));
        assert_eq!(app.message_text(), "Enter a collection first");
    }

    #[test]
    fn uppercase_y_without_a_response_says_so() {
        let mut app = response_app("body");
        app.response = None;
        press(&mut app, KeyCode::Char('Y'));
        assert_eq!(app.message_text(), "No response yet");
    }

    #[test]
    fn t_toggles_headers_and_h_only_moves_focus() {
        let mut app = response_app("body");
        press(&mut app, KeyCode::Char('H'));
        assert!(!app.response_state.show_headers, "H is free");
        press(&mut app, KeyCode::Char('t'));
        assert!(app.response_state.show_headers);
        assert_eq!(app.focus, Focus::Response);
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(app.focus, Focus::Collections);
        assert!(app.response_state.show_headers);
    }

    #[test]
    fn response_scrolls_with_vim_keys_within_bounds() {
        let mut app = response_app("body");
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(app.response_state.scroll, 40);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.response_state.scroll, 40);
        press(&mut app, KeyCode::Char('g'));
        assert!(app.nav_pending());
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.response_state.scroll, 0);
        control(&mut app, 'd');
        assert_eq!(app.response_state.scroll, 5);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.response_state.scroll, 15);
    }

    #[test]
    fn search_in_response_scrolls_only_when_the_match_is_off_screen() {
        // Line 0 wraps to 3 rows at width 20, so "Needle" (line 2) starts at row 4.
        let mut app = response_app(&format!("{}\nmiddle\nNeedle\nend\nneedle", "x".repeat(50)));
        app.response_state.rows = 3;
        press(&mut app, KeyCode::Char('/'));
        for character in "needle".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.response_state.current_match(), Some(2));
        assert_eq!(
            app.response_state.scroll, 3,
            "a third of the view stays above the match"
        );
        assert_eq!(app.message_text(), "/needle  [1/2]");
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.response_state.current_match(), Some(4));
        assert_eq!(app.response_state.scroll, 4, "clamped to the last page");
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.response_state.current_match(), Some(2));
        assert_eq!(
            app.response_state.scroll, 4,
            "an on-screen match does not scroll"
        );
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.response_state.current_match(), Some(4));
        assert!(
            app.message_text()
                .ends_with("search hit TOP, continuing at BOTTOM"),
            "{}",
            app.message_text()
        );
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.response_state.highlight, None);
        press(&mut app, KeyCode::Char('/'));
        for character in "absent".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.message_text().contains("No match"),
            "{}",
            app.message_text()
        );
    }

    #[test]
    fn search_in_collections_selects_the_request_and_typing_stays_text() {
        let mut app = app();
        app.collections_state.pane = collections::Pane::Requests;
        app.collections_state.rows = ["list users", "get quote", "delete user"]
            .map(|label| collections::Row {
                depth: 0,
                label: label.into(),
                method: None,
                request: None,
            })
            .to_vec();
        app.collections_state.requests.select(Some(0));
        press(&mut app, KeyCode::Char('/'));
        for character in "quote".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.collections_state.requests.selected(), Some(1));
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(app.collections_state.requests.selected(), Some(2));
    }

    #[test]
    fn leader_has_find_and_no_pane_group() {
        let mut app = app();
        app.focus = Focus::Request;
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('f'));
        assert!(app.search_input.is_some());
        assert_eq!(app.focus, Focus::Collections);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.message_text(), "Unknown Space key");
    }
}

#[cfg(all(test, unix))]
mod secret_mapping_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    const FAKE_RTUI: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
case "$1" in
  __keys) sed -n 's/^\([A-Za-z_][A-Za-z0-9_]*\)=.*/\1/p' "$2" ;;
  __run)
    cp "$2" "$dir/plan.json"
    env | grep '^RTUI_OP_' > "$dir/op-env" || true
    printf '%s' '{"status":200,"status_text":"OK","time_ms":1,"size":2,"headers":[],"body":"{}","content_type":null}' ;;
esac
"#;

    /// Stands in for `op run`: exports the reference file and runs the command.
    const FAKE_OP: &str = r#"#!/bin/sh
echo "$@" > "$(dirname "$0")/op-args"
while [ "$1" != "--" ]; do
  [ "$1" = "--env-file" ] && file="$2"
  shift
done
shift
set -a; . "$file"; set +a
exec "$@"
"#;

    fn script(path: &std::path::Path, body: &str) {
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn fixture(name: &str) -> (App, PathBuf) {
        let root = std::env::temp_dir().join(format!("rtui-mapping-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("api");
        fs::create_dir_all(dir.join("environments")).unwrap();
        fs::write(
            dir.join("bruno.json"),
            r#"{"name":"api","version":"1","type":"collection"}"#,
        )
        .unwrap();
        for environment in ["local", "prod", "live"] {
            fs::write(
                dir.join("environments").join(format!("{environment}.bru")),
                "vars {\n  baseUrl: http://127.0.0.1:9\n  apiKey: plain-in-bru\n}\n",
            )
            .unwrap();
        }
        fs::write(
            dir.join("Get.bru"),
            "meta {\n  name: Get\n  type: http\n  seq: 1\n}\n\nget {\n  url: {{baseUrl}}/x?realm={{realm}}\n  body: none\n  auth: none\n}\n\nheaders {\n  x-key: {{apiKey}}\n}\n",
        )
        .unwrap();
        let tools = root.join("tools");
        fs::create_dir_all(&tools).unwrap();
        script(&tools.join("rtui"), FAKE_RTUI);
        script(&tools.join("op"), FAKE_OP);
        fs::write(tools.join("local.env"), "apiKey=from-file\nEXTRA=1\n").unwrap();
        let config = tools.join("config.yaml");
        fs::write(
            &config,
            format!(
                "sources:\n  op-prod: {{onepassword: {{vault: Prod}}}}\n  local: {{env_file: local.env}}\ncollections:\n  {}:\n    environments:\n      prod:\n        danger: true\n        vars:\n          apiKey: op://Prod/api/credential\n          realm: {{value: example}}\n      local:\n        include: [local]\n",
                dir.display()
            ),
        )
        .unwrap();

        let options = bruno_cli::Options {
            executable: "bru".into(),
            sandbox: bruno_core::BrunoSandbox::Safe,
            global_env: None,
            workspace_path: None,
            secrets_env_file: None,
        };
        let mut app = App::new(root, Runner::Native, options).unwrap();
        app.isolation = Isolation {
            exe: tools.join("rtui"),
            op: tools.join("op"),
        };
        app.config_path = Some(config.clone());
        app.reload_user_config();
        app.collections_state.collections.select(Some(0));
        app.enter_selected_collection();
        (app, tools)
    }

    #[test]
    fn startup_request_is_loaded_without_sending_and_unknown_paths_fail() {
        let (mut app, tools) = fixture("startup-request");
        let request = tools.parent().unwrap().join("api/Get.bru");
        app.open_request(&request).unwrap();
        assert_eq!(
            app.request_state
                .source
                .as_ref()
                .unwrap()
                .path
                .canonicalize()
                .unwrap(),
            request.canonicalize().unwrap()
        );
        assert!(app.response.is_none());
        assert_eq!(app.focus, Focus::Request);
        assert!(app.open_request(&tools.join("config.yaml")).is_err());
        assert!(app.open_request(&tools.join("missing.bru")).is_err());
    }

    fn activate(app: &mut App, name: &str) {
        let index = app
            .active_collection()
            .unwrap()
            .environments
            .iter()
            .position(|environment| environment.name == name)
            .unwrap();
        app.environments_state.list.select(Some(index));
        app.focus = Focus::Environments;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
    }

    fn load_request(app: &mut App) -> bruno::Request {
        let request = app
            .active_collection()
            .unwrap()
            .nodes
            .iter()
            .find_map(|node| match node {
                bruno::Node::Request(request) => Some(request.clone()),
                _ => None,
            })
            .unwrap();
        app.request_state.load(request.clone());
        request
    }

    fn wait_for_send(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.sending && Instant::now() < deadline {
            app.poll_send().unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.sending, "send did not finish: {}", app.message_text());
    }

    #[test]
    fn persisted_mappings_keep_secrets_out_of_the_file_and_other_blocks_in_it() {
        let (mut app, _) = fixture("persist");
        activate(&mut app, "local");
        let path = app.active_environment().unwrap().path.clone();
        fs::write(
            &path,
            "color {\n  value: red\n}\n\nvars {\n  baseUrl: http://x\n}\n\nvars:secret [\n  token\n]\n\nexternalSecrets {\n  provider: vault\n}\n",
        )
        .unwrap();
        let (collection, environment) = (
            app.active_collection.unwrap(),
            app.active_environment.unwrap(),
        );
        app.collections[collection].environments[environment].secret_vars = vec!["token".into()];
        let mapping = |name: &str, field: &str| Mapping {
            target: MappingTarget::Environment,
            name: name.into(),
            persist: true,
            expr: bruno_core::bruno::model::MappingExpr::ResponseBodyPath(vec![field.into()]),
        };
        app.pending_mappings = vec![mapping("token", "token"), mapping("userId", "id")];
        let response = Response {
            status: 200,
            status_text: "OK".into(),
            time_ms: 1,
            size: 1,
            headers: vec![],
            body: r#"{"token":"s3cr3t-token","id":"42"}"#.into(),
            content_type: Some("application/json".into()),
        };
        assert_eq!(app.apply_response_mappings(&response).unwrap(), 2);

        let stored = fs::read_to_string(&path).unwrap();
        assert!(!stored.contains("s3cr3t-token"), "{stored}");
        assert!(stored.contains("userId: 42"), "{stored}");
        assert!(
            stored.contains("externalSecrets {") && stored.contains("color {"),
            "{stored}"
        );
        assert!(stored.contains("vars:secret [\n  token\n]"), "{stored}");
        assert_eq!(
            app.overrides.get("token").map(String::as_str),
            Some("s3cr3t-token")
        );
    }

    #[test]
    fn mapped_names_stay_placeholders_and_plain_values_resolve() {
        let (mut app, _) = fixture("placeholders");
        activate(&mut app, "prod");
        let request = load_request(&mut app);
        let collection = app.active_collection().unwrap();
        let prepared = bruno::prepare(
            &request,
            collection,
            app.active_environment(),
            &app.overrides,
        );
        assert!(prepared.missing.is_empty(), "{:?}", prepared.missing);
        assert_eq!(prepared.request.url, "http://127.0.0.1:9/x?realm=example");
        assert!(
            prepared
                .request
                .headers
                .contains(&("x-key".into(), "{{apiKey}}".into()))
        );

        assert_eq!(
            app.environment_status().unwrap(),
            ("prod · 1p".into(), true)
        );
        let summary = app.environments_summary();
        assert_eq!(
            summary.badges,
            [
                ("stored".to_string(), true),
                ("env".to_string(), false),
                ("1p".to_string(), true)
            ],
            "live is production by name"
        );
        assert!(
            summary
                .secrets
                .contains(&("apiKey".into(), "1p · Prod".into()))
        );
    }

    #[test]
    fn include_lists_keys_through_the_helper() {
        let (mut app, _) = fixture("include");
        activate(&mut app, "local");
        assert_eq!(
            app.secret_bindings.keys().cloned().collect::<Vec<_>>(),
            ["EXTRA", "apiKey"]
        );
        let collection = app.active_collection().unwrap();
        assert!(collection.secrets.deferred.contains_key("apiKey"));
        assert!(
            collection.secrets.vars.is_empty(),
            "no values reach the TUI"
        );
    }

    #[test]
    fn a_send_hands_only_references_to_the_isolated_helper() {
        let (mut app, tools) = fixture("send");
        activate(&mut app, "prod");
        load_request(&mut app);
        app.trigger_send();
        assert!(app.confirm.is_some(), "danger asks first");
        // A habitual `y` (yank) right after `s` lands inside the guard and sends nothing.
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        assert!(app.confirm.is_some() && !app.sending);
        // Enter takes the focused button, which starts on Cancel.
        std::thread::sleep(Confirm::GUARD);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert!(app.confirm.is_none() && !app.sending, "default is Cancel");
        app.trigger_send();
        std::thread::sleep(Confirm::GUARD);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_send(&mut app);
        assert_eq!(
            app.response.as_ref().map(|response| response.status),
            Some(200)
        );
        assert!(
            app.message_text().contains("isolated"),
            "{}",
            app.message_text()
        );

        let plan = fs::read_to_string(tools.join("plan.json")).unwrap();
        assert!(
            plan.contains("{{apiKey}}") && !plan.contains("op://"),
            "{plan}"
        );
        let op_args = fs::read_to_string(tools.join("op-args")).unwrap();
        assert!(op_args.starts_with("run --env-file"), "{op_args}");
        let op_env = fs::read_to_string(tools.join("op-env")).unwrap();
        assert!(op_env.contains("op://Prod/api/credential"), "{op_env}");
    }

    #[test]
    fn environments_named_like_production_ask_before_sending_without_config() {
        let (mut app, _) = fixture("prod-name");
        activate(&mut app, "live");
        assert!(!app.active_mapping().danger, "the config does not mark it");
        assert!(app.is_danger());
        assert_eq!(
            app.environment_status().map(|(_, danger)| danger),
            Some(true)
        );
        load_request(&mut app);
        app.overrides.insert("realm".into(), "example".into());
        app.focus = Focus::Request;
        press(&mut app, KeyCode::Char('s'));
        assert!(
            app.confirm.is_some() && !app.sending,
            "{}",
            app.message_text()
        );
        std::thread::sleep(Confirm::GUARD);
        press(&mut app, KeyCode::Esc);
        assert!(app.confirm.is_none() && !app.sending);
        assert_eq!(app.message_text(), "Send cancelled");
        activate(&mut app, "local");
        assert!(!app.is_danger());
    }

    #[test]
    fn production_names_are_whole_words() {
        for name in [
            "prod",
            "Production",
            "PRD",
            "live",
            "prod-eu",
            "eu_live",
            "My Prod",
        ] {
            assert!(looks_like_production(name), "{name}");
        }
        for name in ["local", "preprod", "delivery", "staging", "product", ""] {
            assert!(!looks_like_production(name), "{name}");
        }
    }

    #[test]
    fn edited_requests_are_marked_and_quit_asks_and_revert_restores() {
        let (mut app, _) = fixture("dirty");
        activate(&mut app, "local");
        let request = load_request(&mut app);
        app.focus = Focus::Request;
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
                .unwrap(),
            Effect::Quit,
            "clean request quits at once"
        );
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('q'));
        press(&mut app, KeyCode::Esc);
        assert!(app.request_state.is_modified());
        assert!(app.request_state.url.ends_with('q'), "q typed into the URL");
        assert!(
            crate::ui::tui::leader::footer_bindings(&app)
                .iter()
                .any(|b| b.key == "Space e u")
        );
        press(&mut app, KeyCode::Char('q'));
        assert!(app.confirm.is_some(), "unsaved edits ask before quitting");
        std::thread::sleep(Confirm::GUARD);
        press(&mut app, KeyCode::Esc);
        assert!(app.confirm.is_none());
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Char('u'));
        assert!(!app.request_state.is_modified());
        assert_eq!(app.request_state.url, request.url);
    }

    #[test]
    fn session_values_win_and_are_dropped_with_the_environment() {
        let (mut app, _) = fixture("session");
        activate(&mut app, "prod");
        app.set_source_session("apiKey", "typed".into());
        let request = load_request(&mut app);
        let collection = app.active_collection().unwrap();
        let prepared = bruno::prepare(
            &request,
            collection,
            app.active_environment(),
            &app.overrides,
        );
        assert!(
            prepared
                .request
                .headers
                .contains(&("x-key".into(), "typed".into()))
        );
        assert!(
            send::deferred_bindings(&app.send_context().unwrap(), &["apiKey".into()]).is_empty()
        );

        activate(&mut app, "local");
        assert!(!app.overrides.contains_key("apiKey"));
    }

    #[test]
    fn curl_refers_to_mapped_secrets_by_variable() {
        let (mut app, _) = fixture("curl");
        activate(&mut app, "prod");
        load_request(&mut app);
        app.generate_curl();
        let Overlay::Curl(command) = &app.overlay else {
            panic!("curl overlay expected");
        };
        assert!(command.contains("\"${RTUI_apiKey}\""), "{command}");
        assert!(command.contains("# rtui env '"), "{command}");
        assert!(!command.contains("plain-in-bru"));
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
            .unwrap();
    }

    fn mapping_state(app: &App) -> &secret_mapping::State {
        match &app.overlay {
            Overlay::SecretMapping(state) => state,
            _ => panic!("mapping editor expected, message: {}", app.message_text()),
        }
    }

    fn select_row(app: &mut App, name: &str) {
        let Overlay::SecretMapping(state) = &mut app.overlay else {
            panic!("mapping editor expected");
        };
        let index = state
            .visible
            .iter()
            .position(|&index| state.rows[index].name == name)
            .unwrap();
        state.list.select(Some(index));
    }

    #[test]
    fn the_mapping_editor_maps_a_variable_to_an_env_key_and_undoes_it() {
        let (mut app, tools) = fixture("editor");
        fs::write(tools.join("local.env"), "apiKey=from-file\nREALM=r\n").unwrap();
        let config_path = tools.join("config.yaml");

        activate(&mut app, "prod");
        for key in [' ', 'e', 'x'] {
            press(&mut app, KeyCode::Char(key));
        }
        let state = mapping_state(&app);
        assert_eq!(state.environment, "prod");
        let rows = state
            .rows
            .iter()
            .map(|row| (row.name.as_str(), row.state))
            .collect::<Vec<_>>();
        assert!(rows.contains(&("apiKey", secret_mapping::RowState::Mapped)));
        assert!(rows.contains(&("baseUrl", secret_mapping::RowState::Bru)));

        // baseUrl › env file `local` › key REALM.
        select_row(&mut app, "baseUrl");
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            mapping_state(&app).step,
            secret_mapping::Step::Source { selected: 0 }
        );
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(mapping_state(&app).step, secret_mapping::Step::Keys { .. }),
            "{}",
            app.message_text()
        );
        for ch in "rea".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.message_text().starts_with("Mapped baseUrl"),
            "{}",
            app.message_text()
        );
        let config = fs::read_to_string(&config_path).unwrap();
        assert!(config.contains("baseUrl: env://local/REALM"), "{config}");
        assert!(
            app.secret_bindings.contains_key("baseUrl"),
            "the active mapping follows"
        );
        let row = mapping_state(&app)
            .rows
            .iter()
            .find(|row| row.name == "baseUrl")
            .unwrap();
        assert_eq!(row.state, secret_mapping::RowState::Mapped);

        press(&mut app, KeyCode::Char('u'));
        let config = fs::read_to_string(&config_path).unwrap();
        assert!(!config.contains("baseUrl"), "{config}");
        assert!(!app.secret_bindings.contains_key("baseUrl"));

        // ] switches the edited environment without leaving the editor.
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(mapping_state(&app).environment, "live");
    }

    #[test]
    fn the_secrets_overlay_shows_references_read_only() {
        let (mut app, _) = fixture("overlay");
        activate(&mut app, "prod");
        app.open_secrets();
        let Overlay::Secrets(state) = &app.overlay else {
            panic!("secrets overlay expected");
        };
        assert!(state.is_read_only());
        assert!(
            state
                .entries
                .iter()
                .any(|entry| entry.key == "apiKey" && entry.value == "op://Prod/api/credential")
        );
    }
}
