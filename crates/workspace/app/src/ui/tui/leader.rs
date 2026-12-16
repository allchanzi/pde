//! Space-leader key tree (which-key) and the status line, styled like the Neovim setup.
use ratatui::{Frame, layout::Rect, text::Line, widgets::Paragraph};
use rustline::{Palette, Rustline, Segment, Separators};
use tuikit::{Role, hint_line};
use whichkey::{Colors, Entry, Keymap, WhichKey};

use crate::ui::tui::{
    app::{App, Mode},
    shared::ui::details::DETAILS_KEYS,
};

pub fn which_key() -> WhichKey<&'static str> {
    WhichKey::new(Keymap::new(vec![
        Entry::action('?', "Help", "help").also('h'),
        Entry::action('q', "Quit", "quit"),
        Entry::action('o', "Open", "open"),
        Entry::action('a', "Add", "add"),
        Entry::action('e', "Edit project", "edit"),
        Entry::action('b', "Branches", "branches"),
        Entry::action('d', "Delete", "delete"),
        Entry::action('r', "Refresh", "refresh"),
        Entry::action('u', "Update PDE…", "update"),
        Entry::action('v', "Details", "details"),
        Entry::action('f', "Find", "find"),
    ]))
}

pub fn key_for(action: &str) -> Option<char> {
    // Keys fed back through the normal key handler.
    Some(match action {
        "open" => 'o',
        "add" => 'a',
        "edit" => 'e',
        "branches" => 'b',
        "delete" => 'd',
        "refresh" => 'r',
        "update" => 'u',
        "details" => 'v',
        _ => return None,
    })
}

pub fn draw_which_key(frame: &mut Frame<'_>, app: &App) {
    app.which_key
        .draw(frame, frame.area(), 1, "Space", Colors::themed(app.theme));
}

pub fn draw_status(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let theme = app.theme;
    let color = |role| theme.color(role);
    let mode_label = match &app.mode {
        Mode::Workspace => "NORMAL",
        Mode::CreateProject(state) => state.status_label(),
        Mode::Worktree(state) => state.status_label(),
    };
    let (label, accent) = if app.show_help {
        ("HELP", Role::Warning)
    } else if app.pending_command.is_some() {
        ("CONFIRM", Role::Danger)
    } else if app.workspace.search_input().is_some() && matches!(app.mode, Mode::Workspace) {
        ("SEARCH", Role::Warning)
    } else if app.details.open {
        ("DETAILS", Role::Accent)
    } else {
        match mode_label {
            "SEARCH" => ("SEARCH", Role::Warning),
            "INSERT" => ("INSERT", Role::Success),
            "CONFIRM" => ("CONFIRM", Role::Danger),
            _ => ("NORMAL", Role::Primary),
        }
    };
    let context = match &app.mode {
        Mode::Workspace => app.workspace.focus_title(),
        Mode::CreateProject(state) => state.title(),
        Mode::Worktree(_) => "Worktree",
    };
    let project = app
        .root()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let line = Rustline::new(
        Palette {
            base: color(Role::Base),
            text: color(Role::Text),
        },
        Separators::from_env(),
    )
    .left(
        Segment::new(label, color(Role::Base), color(accent))
            .required()
            .max_width(12),
    )
    .left(
        Segment::new(project, color(Role::Base), color(Role::Accent))
            .max_width(24)
            .min_width(3)
            .min_bar_width(100),
    )
    // The focused frame already names the pane; the room goes to its keys first.
    .left(Segment::new(context, color(Role::Text), color(Role::Surface)).min_bar_width(120))
    .right(
        Segment::new(
            format!("v{}", env!("CARGO_PKG_VERSION")),
            color(Role::Base),
            color(Role::Primary),
        )
        .required()
        .bold(false),
    );
    line.draw(frame, area);
    let center = line.center_area(area);
    let width = usize::from(center.width);
    let text = |text: String, role| Line::styled(tuikit::fit(&text, width), theme.style(role));
    let hints = if app.pending_command.is_some() || !matches!(app.mode, Mode::Workspace) {
        // The dialog or form shows its own keys.
        Line::default()
    } else if let Some(input) = app.workspace.search_input() {
        text(format!("/{input}"), Role::Warning)
    } else if app.details.open {
        hint_line(DETAILS_KEYS, width, theme)
    } else if app.which_key.is_open() {
        let keymap = app.which_key.keymap();
        hint_line(&keymap.bindings(app.which_key.path(), ""), width, theme)
    } else if app.workspace.nav_pending() {
        text("g …".into(), Role::Warning)
    } else if let Some(message) = &app.message {
        let span = message.span(theme);
        Line::styled(tuikit::fit(&span.content, width), span.style)
    } else {
        hint_line(&app.workspace.footer_keys(), width, theme)
    };
    frame.render_widget(Paragraph::new(hints).style(theme.style(Role::Base)), center);
}
