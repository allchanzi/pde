//! Space-leader key tree (which-key), the key tables behind the footer and help, and
//! the status line.
use ratatui::{Frame, layout::Rect, text::Line};
use rustline::{Palette, Rustline, Segment, Separators};
use tuikit::{Binding, PINNED, Role, Status, Theme};
use whichkey::{Colors, Entry, Keymap, WhichKey};

use crate::ui::tui::app::{App, Effect, Focus, Overlay};
use crate::ui::tui::features::collections::Pane;
use crate::ui::tui::features::request::Field;
use crate::ui::tui::features::{mappings::Mode as MappingMode, secrets::Mode as SecretMode};

pub fn which_key() -> WhichKey<&'static str> {
    WhichKey::new(Keymap::new(vec![
        Entry::action('s', "Send request", "send"),
        Entry::action('c', "Curl", "curl"),
        Entry::action('f', "Find", "find"),
        Entry::action('?', "Help", "help"),
        Entry::action('q', "Quit", "quit"),
        Entry::group(
            'e',
            "Edit",
            vec![
                Entry::action('r', "Request fields", "edit_request"),
                Entry::action('u', "Revert request edits", "revert_request"),
                Entry::action('m', "Response mappings", "mappings"),
                Entry::action('M', "Collection mappings", "collection_mappings"),
                Entry::action('v', "Variables", "variables"),
                Entry::action('s', "Secrets", "secrets"),
                Entry::action('x', "Secret mapping", "secret_mapping"),
            ],
        ),
        Entry::group(
            'o',
            "Output (response)",
            vec![
                Entry::action('t', "Toggle headers", "headers"),
                Entry::action('y', "Copy JSON value", "copy_json"),
                Entry::action('Y', "Copy whole body", "copy_body"),
                Entry::action('u', "Capture as secret", "capture_env"),
            ],
        ),
    ]))
}

pub fn effect_for(action: &str) -> Effect {
    match action {
        "send" => Effect::TriggerSend,
        "curl" => Effect::GenerateCurl,
        "find" => Effect::StartSearch,
        "help" => Effect::ToggleHelp,
        "quit" => Effect::Quit,
        "edit_request" => Effect::StartRequestEdit,
        "revert_request" => Effect::RevertRequest,
        "mappings" => Effect::OpenMappings,
        "collection_mappings" => Effect::OpenCollectionMappings,
        "variables" => Effect::OpenVariables,
        "secrets" => Effect::OpenSecrets,
        "secret_mapping" => Effect::OpenSecretMapping,
        "headers" => Effect::ToggleResponseHeaders,
        "copy_json" => Effect::OpenValuePicker,
        "capture_env" => Effect::CaptureResponseEnv,
        "copy_body" => Effect::CopyResponseBody,
        _ => Effect::None,
    }
}

const fn key(key: &'static str, label: &'static str, priority: u8) -> Binding {
    Binding::new(key, label).priority(priority)
}

const SEND: Binding = key("s", "send", 6);

const ENVIRONMENTS: &[Binding] = &[
    key("Enter", "use environment", 5),
    SEND,
    key("r", "reload mapping", 3),
    key("Space e x", "map secrets", 2),
    key("j/k", "move", 1),
];

const COLLECTIONS: &[Binding] = &[
    key("Enter/l", "open collection", 5),
    key("/", "search", 3),
    key("n/N", "next / previous match", 1),
];

const REQUESTS: &[Binding] = &[
    key("Enter/l", "load request", 5),
    key("h/Esc", "back to collections", 4),
    key("/", "search", 3),
    key("n/N", "next / previous match", 1),
];

const REQUEST: &[Binding] = &[
    key("Enter/i/e", "edit field", 5),
    SEND,
    key("j/k", "previous / next field", 2),
    key("v", "variables", 3),
    key("c", "curl", 2),
    key("Space e u", "revert edits", 4),
];

const RESPONSE: &[Binding] = &[
    key("y", "yank value", 5),
    key("Y", "yank body", 4),
    key("t", "toggle headers", 3),
    key("/", "search", 3),
    key("U", "capture as secret", 2),
    key("n/N", "next / previous match", 1),
    key("Esc", "clear highlight", 1),
    key("j/k", "scroll", 1),
];

/// Bindings shown in the help of every pane.
pub const EVERYWHERE: &[Binding] = &[
    Binding::new("Tab/S-Tab", "next / previous pane"),
    Binding::new("1-4", "jump to a pane"),
    Binding::new("h/l", "pane beside this one, or depth in Collections"),
    Binding::new("Ctrl+h/j/k/l", "pane in that direction"),
    Binding::new("gg/G", "first / last"),
    Binding::new("Ctrl+u/d", "half page; Ctrl+b/f full page"),
    Binding::new("s", "send the loaded request (production asks first)"),
    Binding::new("c", "curl popup; y copies"),
    Binding::new("m/M", "request / collection response mappings"),
    Binding::new("Space e s", "secrets of the active environment"),
    Binding::new("Mouse drag", "select text; y/Ctrl+c copy, Esc cancel"),
    Binding::new("Space", "action menu"),
    Binding::new("?", "this help; Esc closes"),
    Binding::new("Ctrl+c", "cancel what is open or pending"),
    Binding::new("q", "quit; asks with unsaved edits or a request in flight"),
];

const MENU: Binding = key("Space", "menu", PINNED);
const HELP: Binding = key("?", "help", PINNED);

/// The focused pane's title for help, and its key table.
pub fn pane_bindings(app: &App) -> (&'static str, &'static [Binding]) {
    match app.focus {
        Focus::Environments => ("Environments", ENVIRONMENTS),
        Focus::Collections if app.collections_state.pane == Pane::Requests => {
            ("Requests", REQUESTS)
        }
        Focus::Collections => ("Collections", COLLECTIONS),
        Focus::Request => ("Request", REQUEST),
        Focus::Response => ("Response", RESPONSE),
    }
}

/// What the footer offers right now. While text is typed, letters, Space and `?`
/// belong to the input, so only the way out is shown.
pub fn footer_bindings(app: &App) -> Vec<Binding> {
    if app.confirm.is_some() {
        return vec![key("y", "confirm", PINNED), key("Esc", "cancel", PINNED)];
    }
    if app.search_input.is_some() {
        return vec![key("Enter", "search", PINNED), key("Esc", "cancel", PINNED)];
    }
    match &app.overlay {
        Overlay::None => {}
        Overlay::Help => return vec![key("j/k", "scroll", 1), key("Esc", "close", PINNED)],
        _ => return vec![key("Esc", "close or keep the edit", PINNED)],
    }
    if app.focus == Focus::Request && app.request_state.editing {
        let mut keys = vec![key("Esc", "stop editing", PINNED)];
        if app.request_state.field == Field::Url {
            keys.insert(0, key("Enter", "done", PINNED));
        }
        return keys;
    }
    let (_, pane) = pane_bindings(app);
    let mut keys: Vec<Binding> = pane
        .iter()
        .filter(|b| b.key != "Space e u" || app.request_state.is_modified())
        .cloned()
        .collect();
    keys.extend([MENU, HELP]);
    keys
}

pub fn draw_hints(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let line: Line =
        tuikit::hint_line(&footer_bindings(app), usize::from(area.width), Theme::get());
    frame.render_widget(line, area);
}

fn focus_title(focus: Focus) -> &'static str {
    match focus {
        Focus::Environments => "Environments",
        Focus::Collections => "Collections",
        Focus::Request => "Request",
        Focus::Response => "Response",
    }
}

pub fn draw_which_key(frame: &mut Frame<'_>, app: &App) {
    app.which_key.draw(
        frame,
        frame.area(),
        2,
        "Space",
        Colors::themed(Theme::get()),
    );
}

pub fn draw_status(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let theme = Theme::get();
    let c = |role| theme.color(role);
    let editing = matches!(app.overlay, Overlay::None)
        && app.focus == Focus::Request
        && app.request_state.editing;
    let insert = ("INSERT", Role::Success);
    let picker = |label| (label, Role::Accent);
    let (label, accent) = match &app.overlay {
        _ if app.confirm.is_some() => ("CONFIRM", Role::Danger),
        _ if app.search_input.is_some() => ("SEARCH", Role::Warning),
        _ if app.which_key.is_open() => ("SPACE", Role::Primary),
        Overlay::None if editing => insert,
        Overlay::None => ("NORMAL", Role::Primary),
        Overlay::Help => ("HELP", Role::Warning),
        Overlay::Prompt(_) => insert,
        Overlay::Curl(_) => picker("CURL"),
        Overlay::Mappings(state) | Overlay::CollectionMappings(state) => {
            if state.delete_pending {
                ("CONFIRM", Role::Danger)
            } else if matches!(state.mode, MappingMode::Edit { .. }) {
                insert
            } else {
                picker("MAPPINGS")
            }
        }
        Overlay::Secrets(state) => {
            if state.delete_pending {
                ("CONFIRM", Role::Danger)
            } else if matches!(state.mode, SecretMode::Edit { .. }) {
                insert
            } else {
                picker("SECRETS")
            }
        }
        Overlay::SecretMapping(state) => match state.step {
            crate::ui::tui::features::secret_mapping::Step::List => picker("MAPPING"),
            crate::ui::tui::features::secret_mapping::Step::Source { .. } => picker("SOURCE"),
            crate::ui::tui::features::secret_mapping::Step::Keys { .. } => picker("PICK"),
            _ => insert,
        },
        Overlay::Variables(state) if state.editing => insert,
        Overlay::Variables(_) => picker("VARS"),
        Overlay::MappingValuePicker(_) | Overlay::ValuePicker(_) => picker("PICK"),
    };
    let project = app.project.clone();
    let (center, center_role) = if let Some(input) = &app.search_input {
        (format!("/{input}"), Role::Warning)
    } else if app.which_key.is_open() {
        (app.which_key.summary(), Role::Muted)
    } else if app.nav_pending() {
        ("g …".to_string(), Role::Warning)
    } else if let Some(message) = &app.message {
        let span = message.span(theme);
        (span.content.into_owned(), message.status.role())
    } else {
        (String::new(), Role::Muted)
    };
    // Sending, then a failed last send, then ready: the failure stays until the next success.
    let state = if app.sending {
        Status::Loading
    } else if app.error.is_some() {
        Status::Error
    } else {
        Status::Ready
    };
    let state_text = match state {
        Status::Loading => format!("{} SENDING", state.glyph(theme.ascii)),
        _ => format!("{} {}", state.glyph(theme.ascii), state.word()),
    };
    let mut line = Rustline::new(
        Palette {
            base: c(Role::Base),
            text: c(Role::Text),
        },
        Separators::from_env(),
    )
    .left(
        Segment::new(label, c(Role::Base), c(accent))
            .required()
            .max_width(12),
    );
    // `s` sends to this environment with one key, so it stays visible at any width.
    if let Some((environment, danger)) = app.environment_status() {
        let (text, role) = if danger {
            (
                format!("{} {environment}", Status::Warning.glyph(theme.ascii)),
                Role::Danger,
            )
        } else {
            (environment, Role::Warning)
        };
        line = line.left(
            Segment::new(text, c(Role::Base), c(role))
                .required()
                .max_width(28),
        );
    }
    if app.request_state.is_modified() {
        line = line.left(
            Segment::new(
                format!("{} modified", Status::Modified.glyph(theme.ascii)),
                c(Role::Base),
                c(Role::Accent),
            )
            .required(),
        );
    }
    line.left(
        Segment::new(project, c(Role::Base), c(Role::Primary))
            .max_width(24)
            .min_width(3),
    )
    .left(Segment::new(focus_title(app.focus), c(Role::Text), c(Role::Surface)).min_bar_width(80))
    .right(
        Segment::new(state_text, c(Role::Base), c(state.role()))
            .required()
            .bold(false),
    )
    .center(center, c(center_role))
    .draw(frame, area);
}
