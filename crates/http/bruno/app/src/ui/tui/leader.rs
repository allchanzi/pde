//! Space-leader key tree (which-key) and the status line, styled like the Neovim setup.
use ratatui::{Frame, layout::Rect};
use rustline::{Palette, Rustline, Segment, Separators};
use whichkey::{Colors, Entry, Keymap, WhichKey};

use crate::ui::tui::app::{App, Effect, Focus, Overlay};
use crate::ui::tui::features::{mappings::Mode as MappingMode, secrets::Mode as SecretMode};

pub fn which_key() -> WhichKey<&'static str> {
    WhichKey::new(Keymap::new(vec![
        Entry::action('s', "Send request", "send"),
        Entry::action('c', "Curl", "curl"),
        Entry::action('f', "Find", "find"),
        Entry::action('?', "Help", "help").also('h'),
        Entry::action('q', "Quit", "quit"),
        Entry::group(
            'e',
            "Edit",
            vec![
                Entry::action('r', "Request fields", "edit_request"),
                Entry::action('m', "Response mappings", "mappings"),
                Entry::action('M', "Collection mappings", "collection_mappings"),
                Entry::action('v', "Variables", "variables"),
                Entry::action('s', "Secrets", "secrets"),
                Entry::action('x', "Secret mapping", "secret_mapping"),
            ],
        ),
        Entry::group(
            'r',
            "Response",
            vec![
                Entry::action('h', "Toggle headers", "headers"),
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

fn focus_title(focus: Focus) -> &'static str {
    match focus {
        Focus::Environments => "Environments",
        Focus::Collections => "Collections",
        Focus::Request => "Request",
        Focus::Response => "Response",
    }
}

pub fn draw_which_key(frame: &mut Frame<'_>, app: &App) {
    let p = app.theme.palette;
    app.which_key.draw(
        frame,
        frame.area(),
        1,
        "Space",
        Colors {
            base: p.base,
            border: p.blue,
            title: p.lavender,
            key: p.yellow,
            group: p.blue,
            text: p.text,
            subtle: p.subtle,
        },
    );
}

pub fn draw_status(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let p = app.theme.palette;
    let editing = matches!(app.overlay, Overlay::None)
        && app.focus == Focus::Request
        && app.request_state.editing;
    let (label, accent) = match &app.overlay {
        _ if app.pending_quit || app.pending_send => ("CONFIRM", p.red),
        _ if app.search_input.is_some() => ("SEARCH", p.yellow),
        Overlay::None if editing => ("INSERT", p.green),
        Overlay::None => ("NORMAL", p.blue),
        Overlay::Help => ("HELP", p.yellow),
        Overlay::Prompt(_) => ("INSERT", p.green),
        Overlay::Curl(_) => ("CURL", p.pink),
        Overlay::Mappings(state) | Overlay::CollectionMappings(state) => {
            if state.delete_pending {
                ("CONFIRM", p.red)
            } else if matches!(state.mode, MappingMode::Edit { .. }) {
                ("INSERT", p.green)
            } else {
                ("MAPPINGS", p.pink)
            }
        }
        Overlay::Secrets(state) => {
            if state.delete_pending {
                ("CONFIRM", p.red)
            } else if matches!(state.mode, SecretMode::Edit { .. }) {
                ("INSERT", p.green)
            } else {
                ("SECRETS", p.pink)
            }
        }
        Overlay::SecretMapping(state) => match state.step {
            crate::ui::tui::features::secret_mapping::Step::List => ("MAPPING", p.pink),
            crate::ui::tui::features::secret_mapping::Step::Source { .. } => ("SOURCE", p.pink),
            crate::ui::tui::features::secret_mapping::Step::Keys { .. } => ("PICK", p.pink),
            _ => ("INSERT", p.green),
        },
        Overlay::Variables(state) if state.editing => ("INSERT", p.green),
        Overlay::Variables(_) => ("VARS", p.pink),
        Overlay::MappingValuePicker(_) | Overlay::ValuePicker(_) => ("PICK", p.pink),
    };
    let project = app.project.clone();
    let message = app.message.trim();
    let (center, center_color) = if let Some(input) = &app.search_input {
        (format!("/{input}"), p.yellow)
    } else if app.which_key.is_open() {
        (app.which_key.summary(), p.subtle)
    } else if app.nav_pending() {
        ("g …".to_string(), p.yellow)
    } else if message.is_empty() || message == app.help() {
        ("[Space] menu • [?] help • [q]uit".to_string(), p.subtle)
    } else {
        (message.to_string(), p.text)
    };
    let (state, state_color) = if app.sending {
        ("Sending…", p.yellow)
    } else {
        ("Ready", p.blue)
    };
    let mut line = Rustline::new(
        Palette {
            base: p.base,
            text: p.text,
        },
        Separators::from_env(),
    )
    .left(Segment::new(label, p.base, accent).required().max_width(12));
    // `s` sends to this environment with one key, so it stays visible at any width.
    if let Some((environment, danger)) = app.environment_status() {
        line = line.left(
            Segment::new(environment, p.base, if danger { p.red } else { p.yellow })
                .required()
                .max_width(28),
        );
    }
    line.left(
        Segment::new(project, p.base, p.pink)
            .max_width(24)
            .min_width(3),
    )
    .left(Segment::new(focus_title(app.focus), p.text, p.surface0).min_bar_width(80))
    .right(
        Segment::new(state, p.base, state_color)
            .required()
            .bold(false),
    )
    .center(center, center_color)
    .draw(frame, area);
}
