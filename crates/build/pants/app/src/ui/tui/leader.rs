//! Space-leader key tree (which-key), the key tables, and the status line.
//!
//! The footer hints and the `?` help both render from the tables below, so they
//! always name the same keys that `App::handle_key` acts on.
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
};
use rustline::{Palette, Rustline, Segment, Separators};
use tuikit::{Binding, PINNED, Role, Theme, help_lines, hint_line};
use whichkey::{Colors, Entry, Keymap, WhichKey};

use crate::ui::tui::{app::App, entities::Panel, shared::ui::spinner};

pub fn which_key() -> WhichKey<&'static str> {
    WhichKey::new(Keymap::new(vec![
        Entry::action('?', "Help", "help").also('h'),
        Entry::action('q', "Quit", "quit"),
        Entry::action('f', "Filter targets", "filter"),
        Entry::action('v', "Cycle target view", "view"),
        Entry::action('R', "Refresh targets", "refresh"),
        Entry::group(
            'r',
            "Run",
            vec![
                Entry::action('t', "Tests under selection", "run_tests"),
                Entry::action('a', "All visible tests (asks)", "run_all"),
                Entry::action('g', "Selected goal", "run_goal"),
            ],
        ),
        Entry::group(
            'a',
            "Affected",
            vec![
                Entry::action('l', "Load affected tests", "affected_load"),
                Entry::action('r', "Run affected tests", "affected_run"),
            ],
        ),
    ]))
}

const TREE: &[Binding] = &[
    Binding::new("r", "run tests").priority(9),
    Binding::new("/", "filter").priority(8),
    Binding::new("o", "output").priority(5),
    Binding::new("v", "view").priority(4),
    Binding::new("h/l", "fold").priority(2),
    Binding::new("Enter", "toggle folder"),
];

const DETAILS: &[Binding] = &[
    Binding::new("r", "run tests").priority(9),
    Binding::new("j/k", "scroll").priority(2),
];

const GOALS: &[Binding] = &[
    Binding::new("Enter", "run goal").priority(9),
    Binding::new("j/k", "select").priority(2),
];

const RUNS: &[Binding] = &[
    Binding::new("o", "output").priority(9),
    Binding::new("Enter", "output"),
    Binding::new("j/k", "select run").priority(2),
];

const VERSION: &[Binding] = &[
    Binding::new("h/l", "section").priority(8),
    Binding::new("j/k", "scroll").priority(2),
];

/// Keys that work from every panel; the footer ends with these.
const GLOBAL: &[Binding] = &[
    Binding::new("a", "find affected").priority(6),
    Binding::new("T", "run affected").priority(3),
    Binding::new("A", "run all visible (asks)").priority(1),
    Binding::new("R", "refresh targets").priority(2),
    Binding::new("Esc", "clear filter / message").priority(1),
    Binding::new("q", "quit").priority(7),
    Binding::new("Space", "menu").priority(PINNED),
    Binding::new("?", "help").priority(PINNED),
];

/// Keys that only the help lists; they are too general for the footer.
const HELP_ONLY: &[Binding] = &[
    Binding::new("Tab/S-Tab", "next / previous panel"),
    Binding::new("1-5", "jump to a panel"),
    Binding::new("Ctrl+h/j/k/l", "focus the panel in that direction"),
    Binding::new("gg/G", "first / last"),
    Binding::new("Ctrl+u/d", "half page; Ctrl+b/f full page"),
    Binding::new("Ctrl+c", "cancel what is open or pending"),
    Binding::new("Mouse drag", "select text; y/Ctrl+c copy"),
];

fn panel_bindings(panel: Panel) -> &'static [Binding] {
    match panel {
        Panel::FileExplorer => TREE,
        Panel::Main => DETAILS,
        Panel::Mode => GOALS,
        Panel::Runs => RUNS,
        Panel::Version => VERSION,
    }
}

/// The focused panel's keys, then the global ones.
pub fn footer_bindings(panel: Panel) -> Vec<Binding> {
    [panel_bindings(panel), GLOBAL].concat()
}

pub fn help_lines_for(app: &App) -> Vec<Line<'static>> {
    let theme = Theme::get();
    let heading = |text: String| {
        Line::from(Span::styled(
            format!("{} {text}", theme.glyph("◆", "*")),
            theme.style(Role::Accent).add_modifier(Modifier::BOLD),
        ))
    };
    let panel = app.state.active_panel;
    let keymap = app.which_key.keymap();
    let mut space = keymap.bindings(&[], "Space ");
    space.extend(keymap.bindings(&['r'], "Space r "));
    space.extend(keymap.bindings(&['a'], "Space a "));

    let mut lines = vec![heading(panel.title().to_uppercase())];
    lines.extend(help_lines(panel_bindings(panel), theme));
    lines.push(Line::default());
    lines.push(heading(String::from("EVERYWHERE")));
    lines.extend(help_lines(&[GLOBAL, HELP_ONLY].concat(), theme));
    lines.push(Line::default());
    lines.push(heading(String::from("SPACE MENU")));
    lines.extend(help_lines(&space, theme));
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        format!(
            "Runs of more than {} tests, or of ::, ask first.",
            crate::ui::tui::app::CONFIRM_ABOVE
        ),
        theme.style(Role::Muted),
    )));
    lines
}

pub fn draw_which_key(frame: &mut Frame<'_>, app: &App) {
    app.which_key.draw(
        frame,
        frame.area(),
        1,
        "Space",
        Colors::themed(Theme::get()),
    );
}

pub fn draw_status(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let theme = Theme::get();
    let color = |role| theme.color(role);
    let (label, accent) = if app.show_help {
        ("HELP", Role::Warning)
    } else if app.has_pending_confirm() {
        ("CONFIRM", Role::Danger)
    } else if app.output_view.is_some() {
        ("OUTPUT", Role::Warning)
    } else if app.filter_mode {
        ("FILTER", Role::Warning)
    } else {
        ("NORMAL", Role::Primary)
    };
    let running = app.running_count();
    let (state, state_role) = if running > 0 {
        (
            format!("{} running {running}", spinner(app.tick())),
            Role::Warning,
        )
    } else if app.loading() {
        (format!("{} loading", spinner(app.tick())), Role::Accent)
    } else {
        ("idle".to_string(), Role::Primary)
    };
    let panel = app.state.active_panel.title();
    let confirm = app.has_pending_confirm();
    let mut line = Rustline::new(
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
    );
    // A confirmation names its target and choices, so it gets the whole bar.
    if !confirm {
        line = line
            .left(
                Segment::new(&app.project, color(Role::Base), color(Role::Accent))
                    .max_width(24)
                    .min_width(3),
            )
            .left(Segment::new(panel, color(Role::Text), color(Role::Selection)).min_bar_width(80));
    }
    let width = usize::from(area.width);
    let (center, center_role) = if app.filter_mode {
        (format!("/{}", app.state.target_panel.filter), Role::Warning)
    } else if app.which_key.is_open() {
        (app.which_key.summary(), Role::Muted)
    } else if app.nav_pending() {
        ("g …".to_string(), Role::Warning)
    } else if let Some(message) = &app.message {
        (
            message.span(theme).content.into_owned(),
            message.status.role(),
        )
    } else if confirm {
        (String::new(), Role::Muted)
    } else {
        // Cells the segments around the center take; a generous guess keeps
        // the hints whole instead of letting the bar cut the last one.
        let project = app.project.chars().count().min(24) + 3;
        let panel = if area.width >= 80 { panel.len() + 3 } else { 0 };
        let used = label.len() + 3 + project + panel + state.chars().count() + 5;
        let hints = hint_line(
            &footer_bindings(app.state.active_panel),
            width.saturating_sub(used),
            theme,
        );
        let text = hints
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        (text, Role::Muted)
    };
    line.right(
        Segment::new(state, color(Role::Base), color(state_role))
            .required()
            .bold(false),
    )
    .center(center, color(center_role))
    .draw(frame, area);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bindings: &[Binding]) -> String {
        let theme = Theme::get();
        hint_line(bindings, 400, theme)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn case_pairs_have_distinct_labels() {
        let footer = text(&footer_bindings(Panel::FileExplorer));
        for hint in [
            "[r]un tests",
            "[R] refresh targets",
            "find [a]ffected",
            "[A] run all visible (asks)",
            "[T] run affected",
            "[?] help",
        ] {
            assert!(footer.contains(hint), "{hint}: {footer}");
        }
        assert!(!footer.contains("[t]"), "t is no longer an alias: {footer}");
    }

    #[test]
    fn run_is_only_offered_where_it_acts() {
        for panel in [Panel::Mode, Panel::Runs, Panel::Version] {
            assert!(
                !text(&footer_bindings(panel)).contains("[r]un"),
                "{panel:?}"
            );
        }
        assert!(text(&footer_bindings(Panel::Main)).contains("[r]un tests"));
    }

    #[test]
    fn the_space_menu_has_no_duplicate_top_level_test_run() {
        let keymap = which_key();
        let top = keymap.keymap().bindings(&[], "");
        assert!(!top.iter().any(|binding| binding.key == "t"));
    }
}
