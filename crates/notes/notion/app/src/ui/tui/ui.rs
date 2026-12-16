//! Projection of `App` to the terminal: header, three numbered panels, status and hints.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use rustline::{Rustline, Segment, Separators};
use tuikit::{Role, Status, Theme};

use crate::ui::tui::app::App;
use crate::ui::tui::features::items::Container;
use crate::ui::tui::features::page::Target;
use crate::ui::tui::features::places::{Places, Row as PlaceRow};
use crate::ui::tui::shared::list::Cursor;
use crate::ui::tui::shared::time;

#[derive(Debug, PartialEq, Eq)]
pub enum Slot {
    Full(usize, Rect),
    Title(usize, Rect),
    Switcher(Rect),
}

/// Wide: [1] left, [2]/[3] right (side by side from 140 columns, stacked below).
/// Medium: unfocused panels shrink to title rows. Narrow: only the focused panel.
pub fn layout(body: Rect, height: u16, focus: usize) -> Vec<Slot> {
    if body.width >= 110 && height >= 28 {
        let [left, right] =
            Layout::horizontal([Constraint::Length(34), Constraint::Min(0)]).areas(body);
        let [list, page] = if body.width >= 140 {
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(right)
        } else {
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(right)
        };
        return vec![
            Slot::Full(0, left),
            Slot::Full(1, list),
            Slot::Full(2, page),
        ];
    }
    if body.width >= 80 && height >= 24 {
        if focus == 0 {
            let [places, t1, t2] = Layout::vertical([
                Constraint::Min(0),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(body);
            return vec![
                Slot::Full(0, places),
                Slot::Title(1, t1),
                Slot::Title(2, t2),
            ];
        }
        let [t0, rest] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
        let (a, b) = if focus == 1 { (60, 40) } else { (30, 70) };
        let [list, page] =
            Layout::vertical([Constraint::Percentage(a), Constraint::Percentage(b)]).areas(rest);
        return vec![Slot::Title(0, t0), Slot::Full(1, list), Slot::Full(2, page)];
    }
    let [switch, panel] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
    vec![Slot::Switcher(switch), Slot::Full(focus, panel)]
}

pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let theme = Theme::get();
    app.text_area.set(Rect::default());
    let area = frame.area();
    if tuikit::too_small(frame, area) {
        return;
    }
    let [header, body, status, hints] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_header(frame, app, header);
    for slot in layout(body, area.height, app.focus) {
        match slot {
            Slot::Full(panel, rect) => draw_panel(frame, app, panel, rect),
            Slot::Title(panel, rect) => frame.render_widget(
                Paragraph::new(format!(
                    "[{}] {}: {}",
                    panel + 1,
                    panel_name(panel),
                    summary(app, panel)
                ))
                .style(theme.style(Role::Muted)),
                rect,
            ),
            Slot::Switcher(rect) => frame.render_widget(
                Paragraph::new(format!("[1] [2] [3] | focus {}", app.focus + 1))
                    .style(theme.style(Role::Muted)),
                rect,
            ),
        }
    }
    draw_status(frame, app, status);
    frame.render_widget(
        tuikit::hint_line(&app.bindings(), hints.width.into(), theme),
        hints,
    );

    app.wk
        .draw(frame, area, 2, "Space", whichkey::Colors::themed(theme));
    if app.wk.is_open() {
        app.text_area.set(Rect::default());
    }
    if let Some(palette) = &app.palette {
        app.text_area.set(palette.render(frame, area));
    }
    if let Some(form) = &app.form {
        app.text_area.set(form.render(frame, area));
    }
    if let Some(help) = &app.help {
        help.render(
            frame,
            area,
            " Help ",
            app.help_lines(),
            theme.style(Role::Accent),
        );
        app.text_area.set(help.text_area.get());
    }
    if let Some((confirm, _)) = &app.confirm {
        confirm.render(frame, area, theme);
        app.text_area.set(Rect::default());
    }
}

fn panel_name(panel: usize) -> &'static str {
    ["Places", "Items", "Page"][panel]
}

fn summary(app: &App, panel: usize) -> String {
    match panel {
        0 => match &app.items.container {
            Some(c) => c.label(),
            None => "choose a place".into(),
        },
        1 => format!(
            "{} | {} loaded",
            app.items.current().map_or("-", |i| i.title.as_str()),
            app.items.items.len()
        ),
        _ => app
            .page
            .as_ref()
            .map_or_else(|| "-".into(), |p| p.title.clone()),
    }
}

fn breadcrumb(app: &App) -> String {
    let mut parts: Vec<String> = app.items.stack.iter().map(|(c, _, _)| short(c)).collect();
    if let Some(c) = &app.items.container {
        parts.push(short(c));
    }
    if let Some(page) = app.page.as_ref().filter(|p| p.blocks_mode) {
        parts.push(page.title.clone());
    }
    parts.join(" / ")
}

fn short(c: &Container) -> String {
    match c {
        Container::DataSource(r) | Container::Children(r) => r.title.clone(),
        other => other.label(),
    }
}

fn draw_header(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let crumb = breadcrumb(app);
    let first = if crumb.is_empty() {
        "ntui | Notion".to_owned()
    } else {
        format!("ntui | {crumb}")
    };
    let what = match (&app.page, &app.items.container) {
        (Some(p), _) if p.blocks_mode => format!("Page | {} blocks", p.blocks.len()),
        (_, Some(Container::DataSource(_))) => {
            format!("Data source | {}", app.items.filter.describe())
        }
        (_, Some(c)) => c.label(),
        _ => "Places".into(),
    };
    let theme = Theme::get();
    let muted = theme.style(Role::Muted);
    let lines = vec![
        Line::styled(first, theme.style(Role::Text).add_modifier(Modifier::BOLD)),
        Line::from(vec![
            Span::styled(format!("{what} | {} | ", time::clock()), muted),
            app.status().indicator(theme),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_panel(frame: &mut Frame<'_>, app: &App, panel: usize, rect: Rect) {
    let focused = app.focus == panel;
    let title = match panel {
        0 => "Places".to_owned(),
        1 => app
            .items
            .container
            .as_ref()
            .map_or("Items".into(), Container::label),
        _ => match &app.page {
            Some(p) if p.blocks_mode => format!("{} - blocks - list", p.title),
            Some(p) => format!("Preview - {} - text", p.title),
            None => "Page".into(),
        },
    };
    let theme = Theme::get();
    let block = panels::frame(
        &format!("[{}] {title}", panel + 1),
        focused,
        rect.width,
        theme,
    );
    let inner = block.inner(rect);
    if focused {
        app.text_area.set(inner);
    }
    frame.render_widget(block, rect);
    let matches = app.matches(panel);
    match panel {
        0 => {
            let rows = Places::rows(&app.state);
            let styled = rows
                .iter()
                .map(|r| {
                    (
                        Places::text(r, &app.state),
                        theme.style(if matches!(r, PlaceRow::Header(_)) {
                            Role::Muted
                        } else {
                            Role::Text
                        }),
                    )
                })
                .collect();
            list(
                frame,
                inner,
                styled,
                &app.places.cursor,
                focused,
                &matches,
                |_| true,
            );
        }
        1 => draw_items(frame, app, inner, focused, &matches),
        _ => draw_page(frame, app, inner, focused, &matches),
    }
}

fn row_style(selected: bool, focused: bool, matched: bool) -> Style {
    let theme = Theme::get();
    match (selected, focused, matched) {
        (true, true, _) => theme.style(Role::Selection),
        (true, false, _) => theme.style(Role::Text).add_modifier(Modifier::BOLD),
        (false, _, true) => theme
            .style(Role::Warning)
            .add_modifier(Modifier::UNDERLINED),
        _ => theme.style(Role::Text),
    }
}

fn list(
    frame: &mut Frame<'_>,
    area: Rect,
    rows: Vec<(String, Style)>,
    cursor: &Cursor,
    focused: bool,
    matches: &[usize],
    selectable: impl Fn(usize) -> bool,
) {
    let window = cursor.window(rows.len(), area.height as usize);
    let lines: Vec<Line> = window
        .map(|i| {
            let selected = i == cursor.index && selectable(i);
            let marker = if selected { "> " } else { "  " };
            let style = if selected || matches.contains(&i) {
                row_style(selected, focused, matches.contains(&i))
            } else {
                rows[i].1
            };
            Line::from(Span::styled(format!("{marker}{}", rows[i].0), style))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_items(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    let theme = Theme::get();
    let muted = theme.style(Role::Muted);
    let items = &app.items;
    let Some(container) = &items.container else {
        return frame.render_widget(
            Paragraph::new("Choose a place in [1] or Space s to search").style(muted),
            area,
        );
    };
    let filter = if matches!(container, Container::DataSource(_)) {
        format!("{} - ", items.filter.describe())
    } else {
        String::new()
    };
    // A failed load never claims "end of results": the count line becomes the error state.
    let head = match &items.error {
        Some(error) => vec![
            Line::styled(
                format!("{} load failed · [r]etry", Status::Error.glyph(theme.ascii)),
                theme.style(Role::Danger).add_modifier(Modifier::BOLD),
            ),
            Line::styled(error.clone(), theme.style(Role::Danger)),
        ],
        None if items.loading => vec![Line::styled(
            format!("{filter}{} loaded - loading…", items.items.len()),
            muted,
        )],
        None => vec![Line::styled(
            format!(
                "{filter}{} loaded - {}",
                items.items.len(),
                if items.next.is_some() {
                    "more available"
                } else {
                    "end of results"
                }
            ),
            muted,
        )],
    };
    let [top, rest] = Layout::vertical([
        Constraint::Length(head.len() as u16 + 1),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(head).wrap(ratatui::widgets::Wrap { trim: true }),
        top,
    );
    if items.items.is_empty() {
        let text = if items.error.is_some() {
            ""
        } else if items.loading {
            "Loading…"
        } else if matches!(container, Container::DataSource(_))
            && !items.filter.conditions.is_empty()
        {
            "No results for these filters  ·  [F] Edit filters"
        } else {
            "Nothing here. Only pages shared with the integration are visible (••• → Connections)."
        };
        return frame.render_widget(
            Paragraph::new(text)
                .style(muted)
                .wrap(ratatui::widgets::Wrap { trim: true }),
            rest,
        );
    }
    let width = rest.width.saturating_sub(2) as usize;
    let rows = (0..items.len())
        .map(|i| {
            (
                items.row_text(i, width),
                theme.style(if i < items.items.len() {
                    Role::Text
                } else {
                    Role::Muted
                }),
            )
        })
        .collect();
    list(frame, rest, rows, &items.cursor, focused, matches, |_| true);
}

fn draw_page(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    let Some(page) = &app.page else {
        return frame.render_widget(Paragraph::new(""), area);
    };
    let rows = page.rows();
    let selectable: Vec<bool> = rows
        .iter()
        .map(|r| page.blocks_mode && r.target != Target::None)
        .collect();
    let styled = rows
        .into_iter()
        .map(|r| {
            (
                r.text,
                Theme::get().style(if r.muted { Role::Muted } else { Role::Text }),
            )
        })
        .collect();
    list(frame, area, styled, &page.cursor, focused, matches, |i| {
        selectable[i]
    });
}

fn draw_status(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let theme = Theme::get();
    let text = theme.color(Role::Text);
    let mode = if app.confirm.is_some() {
        "CONFIRM"
    } else if app.search_input.is_some() || app.server_search.is_some() {
        "SEARCH"
    } else if let Some(form) = &app.form {
        form.mode()
    } else if app.palette.is_some() {
        "ACTIONS"
    } else if app.wk.is_open() {
        "SPACE"
    } else {
        "NORMAL"
    };
    let (center, color) = if let Some(input) = &app.server_search {
        (format!("Search workspace: {}_", input.text), text)
    } else if let Some(search) = &app.search_input {
        (format!("/{}", search.input.text), text)
    } else if app.wk.is_open() {
        (
            format!(
                "Space {} …  {}",
                app.wk.path().iter().collect::<String>(),
                app.wk.summary()
            ),
            text,
        )
    } else if let Some(message) = &app.message {
        let span = message.span(theme);
        (
            span.content.into_owned(),
            theme.color(message.status.role()),
        )
    } else if let Some(search) = app.search_status() {
        (search, text)
    } else {
        (String::new(), text)
    };
    let status = app.status();
    let base = theme.color(Role::Base);
    Rustline::new(rustline::Palette { base, text }, Separators::from_env())
        .left(
            Segment::new(mode, base, theme.color(Role::Primary))
                .required()
                .max_width(10),
        )
        .left(
            Segment::new(
                format!("focus {}", app.focus + 1),
                base,
                theme.color(Role::Accent),
            )
            .min_bar_width(60),
        )
        .left(
            Segment::new(app.cursor_label(), text, theme.color(Role::Surface))
                .max_width(32)
                .min_width(4)
                .min_bar_width(50),
        )
        .right(
            Segment::new(
                status.indicator(theme).content,
                base,
                theme.color(status.role()),
            )
            .required()
            .bold(status == Status::Error),
        )
        .center(center, color)
        .draw(frame, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tui::app::Msg;
    use crate::ui::tui::features::items::Item;
    use crate::ui::tui::shared::config::{Ref, State};
    use crate::ui::tui::shared::notion::ApiError;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;

    fn app() -> App {
        App::new("dummy".into(), "test", State::default()).unwrap()
    }

    fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE), true);
    }

    fn screen(app: &App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// A data source in [2] with one checkbox property and one unchecked row.
    fn tasks() -> App {
        let mut app = app();
        app.items.container = Some(Container::DataSource(Ref {
            id: "ds".into(),
            title: "Tasks".into(),
            data_source: true,
        }));
        app.items.schema = Some(json!({"Done": {"type": "checkbox"}, "Name": {"type": "title"}}));
        app.items.items = vec![Item {
            id: "p1".into(),
            title: "Write notes".into(),
            data_source: false,
            database: false,
            url: String::new(),
            object: json!({"properties": {"Done": {"type": "checkbox", "checkbox": false}}}),
        }];
        app.focus = 1;
        app
    }

    #[test]
    fn footer_at_80_columns_keeps_help_and_whole_hints() {
        let app = tasks();
        let rows = screen(&app, 80, 24);
        let footer = &rows[23];
        assert!(footer.ends_with("[Space] menu  [?] help"), "{footer}");
        assert!(
            footer.starts_with("[Enter] open  [a]dd  [x] toggle"),
            "{footer}"
        );
        for hint in footer.split("  ").filter(|h| h.starts_with('[')) {
            assert!(hint.contains(']'), "cut hint: {footer}");
        }
        assert!(!footer.contains("(Space p)"), "{footer}");
    }

    #[test]
    fn footer_only_advertises_bound_keys() {
        let mut app = app();
        app.focus = 1;
        let footer = screen(&app, 200, 30)[29].clone();
        assert!(footer.contains("[p]in"), "{footer}");
        // Bare p reaches Pin: on the Search row of [1] there is nothing to pin.
        app.focus = 0;
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.message.as_ref().unwrap().text, "Nothing to pin here");
    }

    #[test]
    fn load_error_shows_error_state_not_end_of_results() {
        let mut app = tasks();
        app.items.items.clear();
        app.items.seq = 7;
        app.items.loading = true;
        app.receive(Msg::Items {
            seq: 7,
            append: false,
            schema: None,
            res: Err(ApiError::Network("connection refused".into())),
        });
        let text = screen(&app, 130, 40).join("\n");
        assert!(text.contains("load failed · [r]etry"), "{text}");
        assert!(text.contains("connection refused"), "{text}");
        assert!(!text.contains("end of results"), "{text}");
        assert!(!text.contains("READY"), "{text}");
        assert!(text.contains("ERROR"), "{text}");
        assert!(screen(&app, 80, 24)[23].starts_with("[r]etry"));
    }

    #[test]
    fn errors_stay_until_esc() {
        let mut app = app();
        app.say("403 Forbidden", Status::Error);
        app.tick();
        assert_eq!(app.status(), Status::Error);
        press(&mut app, KeyCode::Char('j'));
        assert!(app.message.is_some(), "a key does not drop the error");
        press(&mut app, KeyCode::Esc);
        assert!(app.message.is_none());
        assert_eq!(app.status(), Status::Ready);
    }

    #[test]
    fn toggle_asks_before_writing_and_shows_the_checkbox() {
        let mut app = tasks();
        let unchecked = if Theme::get().ascii { "[ ] " } else { "☐ " };
        assert!(screen(&app, 130, 40).join("\n").contains(unchecked));
        press(&mut app, KeyCode::Char('x'));
        let (confirm, _) = app.confirm.as_ref().expect("x asks first");
        assert_eq!(confirm.title, "Check Done?");
        assert_eq!(confirm.target, "Write notes");
        assert!(screen(&app, 80, 24).join("\n").contains("Write notes"));
        press(&mut app, KeyCode::Esc); // inside the guard: ignored
        assert!(app.confirm.is_some());
        std::thread::sleep(tuikit::Confirm::GUARD);
        press(&mut app, KeyCode::Esc);
        assert!(app.confirm.is_none());
        assert!(app.message.as_ref().unwrap().text.starts_with("Cancelled"));
    }

    #[test]
    fn find_without_matches_keeps_the_cursor() {
        let mut app = app();
        app.places.cursor.index = 2;
        press(&mut app, KeyCode::Char('/'));
        for c in "zzz".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.places.cursor.index, 2);
        assert!(app.search[0].is_empty());
    }

    #[test]
    fn place_headers_are_not_cursor_stops() {
        let mut app = app();
        app.places.cursor.index = 3; // Data sources, just above "Pinned"
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.places.cursor.index, 3, "no row below the headers");
        app.state.recent.push(Ref {
            id: "r".into(),
            title: "Recent page".into(),
            data_source: false,
        });
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.places.cursor.index, 6, "skips Pinned and Recent");
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.places.cursor.index, 3);
    }

    #[test]
    fn layouts_follow_terminal_size() {
        assert!(matches!(layout(Rect::new(0, 2, 150, 28), 32, 1)[2], Slot::Full(2, r) if r.y == 2));
        assert!(matches!(layout(Rect::new(0, 2, 120, 28), 32, 1)[2], Slot::Full(2, r) if r.y > 2));
        assert!(matches!(
            layout(Rect::new(0, 2, 80, 20), 24, 0)[1],
            Slot::Title(1, _)
        ));
        assert_eq!(layout(Rect::new(0, 2, 40, 6), 10, 2).len(), 2);
    }
}
