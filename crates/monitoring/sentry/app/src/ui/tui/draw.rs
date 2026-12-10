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
use crate::ui::tui::features::event::{Target, Tone as RowTone};
use crate::ui::tui::features::issues;
use crate::ui::tui::features::trace::LogTab;
use crate::ui::tui::shared::list::Cursor;
use crate::ui::tui::shared::theme;

#[derive(Debug, PartialEq, Eq)]
pub enum Slot {
    Full(usize, Rect),
    Title(usize, Rect),
    Switcher(Rect),
}

/// Wide: [1] left, [2]/[3] stacked right. Medium: unfocused panels shrink to title rows.
/// Narrow: only the focused panel, with a `[1] [2] [3]` switcher.
pub fn layout(body: Rect, height: u16, focus: usize) -> Vec<Slot> {
    if body.width >= 110 && height >= 28 {
        let [left, right] =
            Layout::horizontal([Constraint::Length(34), Constraint::Min(0)]).areas(body);
        let [list, detail] =
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(right);
        return vec![
            Slot::Full(0, left),
            Slot::Full(1, list),
            Slot::Full(2, detail),
        ];
    }
    if body.width >= 80 && height >= 24 {
        if focus == 0 {
            let [ctx, t1, t2] = Layout::vertical([
                Constraint::Min(0),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(body);
            return vec![Slot::Full(0, ctx), Slot::Title(1, t1), Slot::Title(2, t2)];
        }
        let [t0, rest] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
        let (a, b) = if focus == 1 { (60, 40) } else { (40, 60) };
        let [list, detail] =
            Layout::vertical([Constraint::Percentage(a), Constraint::Percentage(b)]).areas(rest);
        return vec![
            Slot::Title(0, t0),
            Slot::Full(1, list),
            Slot::Full(2, detail),
        ];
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
                    panel_name(app, panel),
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

fn panel_name(app: &App, panel: usize) -> &'static str {
    match panel {
        1 if app.view_logs => "Logs",
        _ => ["Context", "Issues", "Details"][panel],
    }
}

fn summary(app: &App, panel: usize) -> String {
    match panel {
        0 => match &app.scope {
            Some(s) => format!(
                "{} / {} / {}",
                s.org.slug,
                s.project.slug,
                app.environment_label()
            ),
            None => "choose a project".into(),
        },
        1 if app.view_logs => format!("{} loaded", app.logs.items.len()),
        1 => format!(
            "{} | {} loaded",
            app.issues.current().map_or("-", |i| i.short_id.as_str()),
            app.issues.items.len()
        ),
        _ => app
            .detail
            .as_ref()
            .map_or_else(|| "preview".into(), |d| d.issue.short_id.clone()),
    }
}

fn draw_header(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let first = match &app.scope {
        Some(s) => format!(
            "sentui | {} / {} | {} | last {}",
            s.org.slug,
            s.project.slug,
            app.environment_label(),
            app.filters.period
        ),
        None => format!(
            "sentui | {} | choose a project in [1]",
            app.host.trim_start_matches("https://")
        ),
    };
    let view = match &app.detail {
        Some(d) => format!(
            "{} | event {} of {} | {}",
            d.issue.short_id,
            d.index + 1,
            issues::count(&d.issue.count),
            issues::state_label(&d.issue)
        ),
        None if app.view_logs => format!("Logs | {}", app.logs.describe()),
        None => format!("Issues | {}", app.filters.query),
    };
    let updated = if app.view_logs {
        &app.logs.updated
    } else {
        &app.issues.updated
    };
    let updated = updated
        .as_ref()
        .map(|t| format!(" | last updated {t}"))
        .unwrap_or_default();
    let lines = vec![
        Line::styled(first, theme::bold()),
        Line::styled(format!("{view}{updated} | {}", state(app)), theme::muted()),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn state(app: &App) -> &'static str {
    let loading = app.context.loading
        || app.issues.loading
        || app.logs.loading
        || app.trace.as_ref().is_some_and(|t| t.loading)
        || app.span.as_ref().is_some_and(|s| s.attrs.is_none())
        || app.detail.as_ref().is_some_and(|d| d.loading);
    if loading { "Loading…" } else { "READY" }
}

fn draw_panel(frame: &mut Frame<'_>, app: &App, panel: usize, rect: Rect) {
    let focused = app.focus == panel;
    let title = match (panel, &app.detail) {
        (2, Some(d)) => {
            let id: String = d
                .view
                .as_ref()
                .map(|v| v.id.chars().take(8).collect())
                .unwrap_or_default();
            format!("Event {id} - {} - list", d.section.label())
        }
        (2, None) if app.view_logs => "Log line".to_owned(),
        (2, None) => format!(
            "Preview - {} - text",
            app.issues.current().map_or("-", |i| i.short_id.as_str())
        ),
        _ => panel_name(app, panel).to_owned(),
    };
    let marker = if focused { "> " } else { "" };
    let color = if focused { theme::CYAN } else { theme::SUBTLE };
    let mut style = Style::new().fg(color);
    if focused {
        style = style.add_modifier(Modifier::BOLD);
    }
    // Tabs in a title, as gtui names its tabs: the active one underlined.
    let tab = |name: &'static str, active: bool| {
        if active {
            Span::styled(
                name,
                Style::new()
                    .fg(theme::CYAN)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
        } else {
            Span::styled(name, theme::muted())
        }
    };
    let block = Block::bordered()
        .title(if panel == 1 {
            // `[2]` names both views; `[`/`]` switch.
            Line::from(vec![
                Span::styled(format!(" {marker}[2] "), style),
                tab("Issues", !app.view_logs),
                Span::styled(" | ", theme::muted()),
                tab("Logs", app.view_logs),
                Span::styled(" ", style),
            ])
        } else if panel == 2 && app.view_logs && app.detail.is_none() {
            // `[3]` of a log line: Log line | Span | Trace; `[`/`]` switch while `[3]` is focused.
            let mut spans = vec![Span::styled(format!(" {marker}[3] "), style)];
            for (i, t) in LogTab::ALL.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::styled(" | ", theme::muted()));
                }
                spans.push(tab(t.label(), *t == app.log_tab));
            }
            spans.push(Span::styled(" ", style));
            Line::from(spans)
        } else {
            Line::styled(format!(" {marker}[{}] {title} ", panel + 1), style)
        })
        .border_style(Style::new().fg(color));
    let inner = block.inner(rect);
    if focused {
        app.text_area.set(inner);
    }
    frame.render_widget(block, rect);
    let matches = app.matches(panel);
    match panel {
        0 => draw_context(frame, app, inner, focused, &matches),
        1 if app.view_logs => draw_logs(frame, app, inner, focused, &matches),
        1 => draw_issues(frame, app, inner, focused, &matches),
        _ => draw_detail(frame, app, inner, focused, &matches),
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

/// A list row with a `●` column while anything is marked for Send to factory.
fn marked(app: &App, key: Option<String>, text: impl Fn(usize) -> String, width: usize) -> String {
    if app.marks.is_empty() {
        return text(width);
    }
    let mark = if key.is_some_and(|k| app.marked(&k)) {
        "● "
    } else {
        "  "
    };
    format!("{mark}{}", text(width.saturating_sub(2)))
}

/// Draw rows in a window that follows the cursor; `>` marks the cursor without color.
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

/// `list` for colored lines: the cursor and search matches restyle a whole line.
fn styled_list(
    frame: &mut Frame<'_>,
    area: Rect,
    lines: Vec<Line<'static>>,
    cursor: &Cursor,
    focused: bool,
    matches: &[usize],
) {
    let window = cursor.window(lines.len(), area.height as usize);
    let shown: Vec<Line> = window
        .map(|i| {
            let selected = i == cursor.index;
            let marker = if selected { "> " } else { "  " };
            if selected || matches.contains(&i) {
                let style = row_style(selected, focused, matches.contains(&i));
                let text = crate::ui::tui::shared::styled::text(&lines[i]);
                return Line::from(Span::styled(format!("{marker}{text}"), style));
            }
            let mut line = lines[i].clone();
            line.spans.insert(0, Span::raw(marker));
            line
        })
        .collect();
    frame.render_widget(Paragraph::new(shown), area);
}

fn notice(frame: &mut Frame<'_>, area: Rect, lines: Vec<Line<'static>>) {
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_context(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    if let Some(error) = &app.context.error {
        return notice(
            frame,
            area,
            vec![
                Line::styled(error.clone(), theme::error()),
                Line::styled("[r]efresh to retry", theme::muted()),
            ],
        );
    }
    if app.context.loading && app.context.orgs.is_empty() {
        return notice(
            frame,
            area,
            vec![Line::styled("Loading organizations…", theme::muted())],
        );
    }
    let rows = app
        .context
        .rows()
        .into_iter()
        .map(|r| (app.ctx_text(r), Style::new().fg(theme::TEXT)))
        .collect();
    list(
        frame,
        area,
        rows,
        &app.context.cursor,
        focused,
        matches,
        |_| true,
    );
}

fn draw_issues(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    if app.scope.is_none() {
        return notice(
            frame,
            area,
            vec![Line::styled("Choose a project in [1]", theme::muted())],
        );
    }
    let list_state = &app.issues;
    let more = if list_state.next.is_some() {
        "more available"
    } else {
        "end of results"
    };
    let mut head = vec![Line::styled(
        format!(
            "{} - {} - last {} - {} loaded - {more}",
            app.filters.query,
            app.environment_label(),
            app.filters.period,
            list_state.items.len()
        ),
        theme::muted(),
    )];
    if let Some(error) = &list_state.error {
        head.push(Line::styled(error.clone(), theme::error()));
    }
    let [top, rest] = Layout::vertical([
        Constraint::Length(head.len() as u16 + 1),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(head), top);
    if list_state.items.is_empty() {
        let text = if list_state.loading {
            "Loading issues…".to_owned()
        } else if list_state.error.is_some() {
            "[r]efresh to retry".to_owned()
        } else {
            format!(
                "No issues match these filters in last {}  ·  [F] Edit filters",
                app.filters.period
            )
        };
        return notice(frame, rest, vec![Line::styled(text, theme::muted())]);
    }
    let width = rest.width.saturating_sub(2) as usize;
    let rows = (0..list_state.len())
        .map(|i| {
            let style = match list_state.items.get(i) {
                Some(issue) if issue.status == "resolved" => {
                    theme::muted().add_modifier(Modifier::CROSSED_OUT)
                }
                Some(_) => Style::new().fg(theme::TEXT),
                None => theme::muted(),
            };
            let key = list_state
                .items
                .get(i)
                .map(|issue| format!("issue:{}", issue.id));
            (
                marked(app, key, |w| list_state.row_text(i, w), width),
                style,
            )
        })
        .collect();
    list(
        frame,
        rest,
        rows,
        &list_state.cursor,
        focused,
        matches,
        |_| true,
    );
}

fn draw_logs(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    if app.scope.is_none() {
        return notice(
            frame,
            area,
            vec![Line::styled("Choose a project in [1]", theme::muted())],
        );
    }
    let logs = &app.logs;
    let query = logs.describe();
    let mut head = vec![Line::styled(
        format!(
            "{query} - {} - last {} - {} loaded - {}",
            app.environment_label(),
            app.filters.period,
            logs.items.len(),
            if logs.next.is_some() {
                "more available"
            } else {
                "end of results"
            }
        ),
        theme::muted(),
    )];
    if let Some(error) = &logs.error {
        head.push(Line::styled(error.clone(), theme::error()));
    }
    let [top, rest] = Layout::vertical([
        Constraint::Length(head.len() as u16 + 1),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(head), top);
    if logs.items.is_empty() {
        let text = if logs.loading {
            "Loading logs…".to_owned()
        } else if logs.error.is_some() {
            "[r]efresh to retry".to_owned()
        } else {
            format!(
                "No log lines match in last {}  ·  [F] Search logs",
                app.filters.period
            )
        };
        return notice(frame, rest, vec![Line::styled(text, theme::muted())]);
    }
    let width = rest.width.saturating_sub(2) as usize;
    let rows = (0..logs.len())
        .map(|i| {
            let style = match logs
                .items
                .get(i)
                .map(|l| sentry_core::logs::field(l, "severity"))
            {
                Some(s) if matches!(s.as_str(), "error" | "fatal") => theme::error(),
                Some(s) if s == "warning" || s == "warn" => theme::warn(),
                Some(_) => Style::new().fg(theme::TEXT),
                None => theme::muted(),
            };
            let key = logs
                .items
                .get(i)
                .map(|l| format!("log:{}", sentry_core::logs::field(l, "sentry.item_id")));
            (marked(app, key, |w| logs.row_text(i, w), width), style)
        })
        .collect();
    list(frame, rest, rows, &logs.cursor, focused, matches, |_| true);
}

fn draw_detail(frame: &mut Frame<'_>, app: &App, area: Rect, focused: bool, matches: &[usize]) {
    if app.detail.is_none() && app.view_logs {
        // A log line's tabs: colored, with a cursor.
        let lines = app.log_tab_lines().into_iter().map(|l| l.line).collect();
        return styled_list(frame, area, lines, &app.preview, focused, matches);
    }
    let Some(detail) = &app.detail else {
        let rows = app
            .preview_rows()
            .into_iter()
            .map(|r| (r, Style::new().fg(theme::TEXT)))
            .collect();
        // A log line's tabs have a cursor in [3]; an issue preview is plain text.
        let logs = app.view_logs;
        return list(
            frame,
            area,
            rows,
            &app.preview,
            focused && logs,
            matches,
            |_| logs,
        );
    };
    let rows = detail.rows();
    let selectable: Vec<bool> = rows.iter().map(|r| detail.selectable(r)).collect();
    let styled = rows
        .into_iter()
        .map(|r| {
            let style = match r.tone {
                RowTone::Header => theme::bold(),
                RowTone::Muted => theme::muted(),
                RowTone::Code => Style::new().fg(theme::SUBTLE),
                RowTone::Current => theme::warn().add_modifier(Modifier::BOLD),
                RowTone::Plain
                    if matches!(r.target, Target::Frame(_)) && r.text.contains("IN APP") =>
                {
                    Style::new().fg(theme::BLUE)
                }
                RowTone::Plain => Style::new().fg(theme::TEXT),
            };
            (r.text, style)
        })
        .collect();
    list(frame, area, styled, &detail.cursor, focused, matches, |i| {
        selectable[i]
    });
}

fn draw_status(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let mode = if app.search_input.is_some() {
        "SEARCH"
    } else if let Some(form) = &app.form {
        form.mode()
    } else if app.palette.is_some() {
        "ACTIONS"
    } else {
        "NORMAL"
    };
    let (center, color) = if let Some(search) = &app.search_input {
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
            state(app),
            theme::BASE,
            if state(app) == "READY" {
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
    if let Some(form) = &app.form {
        return form.hint().into();
    }
    if app.search_input.is_some() {
        return "[Enter] Keep search  [Esc] Cancel".into();
    }
    let resolve = match app
        .detail
        .as_ref()
        .map(|d| &d.issue)
        .or_else(|| app.issues.current())
    {
        Some(issue) if issue.status == "resolved" => "un[s]olve",
        _ => "re[s]olve",
    };
    if app.view_logs && app.focus == 2 {
        return "[ ] Log line / Span / Trace  [Enter] Open  [Esc] Back  [y]ank  [r]efresh  [o]pen web  [/] Find  [Space] menu  [?] Help".into();
    }
    if app.view_logs && app.focus > 0 {
        return "[Enter] Line / load more  [F] Search logs  [ ] Issues  [/] Find loaded  [r]efresh  [y]ank message  [x] Mark  [S] Fix in factory  [Space] menu  [?] Help".into();
    }
    match (app.focus, &app.detail) {
        (0, _) => "[Enter] Open  [r]efresh  [F] Filters  [Space] menu  [?] Help".into(),
        (2, Some(_)) => format!(
            "[Enter] Toggle  [e]ditor  [J/K] Event  {resolve}  [y]ank  [o]pen web  [Space] menu  [?] Help"
        ),
        _ => format!(
            "[Enter] Details  {resolve}  [o]pen web  [y]ank  [x] Mark  [S] Fix in factory  [F] Filters  [ ] Logs  [Space] menu  [?] Help"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_follow_terminal_size() {
        let wide = layout(Rect::new(0, 2, 120, 28), 32, 1);
        assert!(matches!(wide[0], Slot::Full(0, r) if r.width == 34));
        let medium = layout(Rect::new(0, 2, 80, 20), 24, 2);
        assert!(matches!(medium[0], Slot::Title(0, _)));
        let narrow = layout(Rect::new(0, 2, 40, 6), 10, 2);
        assert_eq!(narrow.len(), 2);
        assert!(matches!(narrow[1], Slot::Full(2, _)));
    }
}
