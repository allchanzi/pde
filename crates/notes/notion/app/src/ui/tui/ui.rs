//! Projection of `App` to the terminal: header, three numbered panels, status and hints.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use rustline::{Rustline, Segment, Separators};

use crate::ui::tui::app::{App, Tone};
use crate::ui::tui::features::items::Container;
use crate::ui::tui::features::page::Target;
use crate::ui::tui::features::places::{Places, Row as PlaceRow};
use crate::ui::tui::shared::list::Cursor;
use crate::ui::tui::shared::{theme, time};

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
                .style(theme::muted()),
                rect,
            ),
            Slot::Switcher(rect) => frame.render_widget(
                Paragraph::new(format!("[1] [2] [3] | focus {}", app.focus + 1))
                    .style(theme::muted()),
                rect,
            ),
        }
    }
    draw_status(frame, app, status);
    frame.render_widget(Paragraph::new(hints_text(app)).style(theme::muted()), hints);

    app.wk.draw(frame, area, 2, "Space", theme::whichkey());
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
        let lines = app.help_lines().into_iter().map(Line::from).collect();
        help.render(frame, area, " Help ", lines, Style::new().fg(theme::CYAN));
        app.text_area.set(help.text_area.get());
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
    let state = if app.loading() { "Loading…" } else { "READY" };
    let lines = vec![
        Line::styled(first, theme::bold()),
        Line::styled(
            format!("{what} | {} | {state}", time::clock()),
            theme::muted(),
        ),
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
    let color = if focused { theme::CYAN } else { theme::SUBTLE };
    let mut style = Style::new().fg(color);
    if focused {
        style = style.add_modifier(Modifier::BOLD);
    }
    let marker = if focused { "> " } else { "" };
    let block = Block::bordered()
        .title(format!(" {marker}[{}] {title} ", panel + 1))
        .title_style(style)
        .border_style(Style::new().fg(color));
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
                        if matches!(r, PlaceRow::Header(_)) {
                            theme::muted()
                        } else {
                            Style::new().fg(theme::TEXT)
                        },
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
    match (selected, focused, matched) {
        (true, true, _) => theme::cursor(),
        (true, false, _) => theme::bold(),
        (false, _, true) => theme::matched(),
        _ => Style::new().fg(theme::TEXT),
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
    let items = &app.items;
    let Some(container) = &items.container else {
        return frame.render_widget(
            Paragraph::new("Choose a place in [1] or Space s to search").style(theme::muted()),
            area,
        );
    };
    let more = if items.next.is_some() {
        "more available"
    } else {
        "end of results"
    };
    let filter = if matches!(container, Container::DataSource(_)) {
        format!("{} - ", items.filter.describe())
    } else {
        String::new()
    };
    let mut head = vec![Line::styled(
        format!("{filter}{} loaded - {more}", items.items.len()),
        theme::muted(),
    )];
    if let Some(error) = &items.error {
        head.push(Line::styled(error.clone(), theme::error()));
    }
    let [top, rest] = Layout::vertical([
        Constraint::Length(head.len() as u16 + 1),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(head), top);
    if items.items.is_empty() {
        let text = if items.loading {
            "Loading…"
        } else if items.error.is_some() {
            "[r]efresh to retry"
        } else if matches!(container, Container::DataSource(_))
            && !items.filter.conditions.is_empty()
        {
            "No results for these filters  ·  [F] Edit filters"
        } else {
            "Nothing here. Only pages shared with the integration are visible (••• → Connections)."
        };
        return frame.render_widget(
            Paragraph::new(text)
                .style(theme::muted())
                .wrap(ratatui::widgets::Wrap { trim: true }),
            rest,
        );
    }
    let width = rest.width.saturating_sub(2) as usize;
    let rows = (0..items.len())
        .map(|i| {
            (
                items.row_text(i, width),
                if i < items.items.len() {
                    Style::new().fg(theme::TEXT)
                } else {
                    theme::muted()
                },
            )
        })
        .collect();
    list(frame, rest, rows, &items.cursor, focused, matches, |_| true);
}

fn draw_page(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    let Some(page) = &app.page else {
        return frame.render_widget(Paragraph::new("").style(theme::muted()), area);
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
                if r.muted {
                    theme::muted()
                } else {
                    Style::new().fg(theme::TEXT)
                },
            )
        })
        .collect();
    list(frame, area, styled, &page.cursor, focused, matches, |i| {
        selectable[i]
    });
}

fn draw_status(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let mode = if app.search_input.is_some() || app.server_search.is_some() {
        "SEARCH"
    } else if let Some(form) = &app.form {
        form.mode()
    } else if app.palette.is_some() {
        "ACTIONS"
    } else {
        "NORMAL"
    };
    let (center, color) = if let Some(input) = &app.server_search {
        (format!("Search workspace: {}_", input.text), theme::TEXT)
    } else if let Some(search) = &app.search_input {
        (format!("/{}", search.input.text), theme::TEXT)
    } else if app.wk.is_open() {
        (
            format!(
                "Space {} …  {}",
                app.wk.path().iter().collect::<String>(),
                app.wk.summary()
            ),
            theme::TEXT,
        )
    } else if let Some((text, tone)) = &app.message {
        (
            text.clone(),
            match tone {
                Tone::Ok => theme::GREEN,
                Tone::Error => theme::RED,
                Tone::Info => theme::TEXT,
            },
        )
    } else if let Some(search) = app.search_status() {
        (search, theme::TEXT)
    } else {
        (String::new(), theme::TEXT)
    };
    let state = if app.loading() { "Loading…" } else { "READY" };
    Rustline::new(
        rustline::Palette {
            base: theme::BASE,
            text: theme::TEXT,
        },
        Separators::from_env(),
    )
    .left(
        Segment::new(mode, theme::BASE, theme::BLUE)
            .required()
            .max_width(10),
    )
    .left(
        Segment::new(format!("focus {}", app.focus + 1), theme::BASE, theme::PINK)
            .min_bar_width(60),
    )
    .left(
        Segment::new(app.cursor_label(), theme::TEXT, theme::SURFACE)
            .max_width(32)
            .min_width(4)
            .min_bar_width(50),
    )
    .right(
        Segment::new(
            state,
            theme::BASE,
            if state == "READY" {
                theme::GREEN
            } else {
                theme::YELLOW
            },
        )
        .required()
        .bold(false),
    )
    .center(center, color)
    .draw(frame, area);
}

fn hints_text(app: &App) -> String {
    if app.form.is_some() {
        return "[Tab] Next field  [Esc] Leave field / close  [Enter] on a button acts".into();
    }
    if app.search_input.is_some() || app.server_search.is_some() {
        return "[Enter] Search  [Esc] Cancel".into();
    }
    let data_source = matches!(app.items.container, Some(Container::DataSource(_)));
    match app.focus {
        0 => "[Enter] Open  [Space s] Search  [Space n i] Inbox item  [Space] menu  [?] Help".into(),
        1 if data_source => "[Enter] Open  [a]dd  [x] Toggle  [F] Filters  [-] Parent  [o]pen web  [Space] menu  [?] Help".into(),
        1 => "[Enter] Open  [-] Parent  [o]pen web  [y]ank  [p] Pin (Space p)  [Space] menu  [?] Help".into(),
        _ if app.page.as_ref().is_some_and(|p| p.blocks_mode) => "[Enter] Open/expand  [x] Toggle  [o]pen web  [y]ank  [Esc] Back  [Space] menu  [?] Help".into(),
        _ => "[Enter] Blocks  [o]pen web  [y]ank  [Space] menu  [?] Help".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
