//! Drawing. Layout follows the terminal size; focus, cursor, scroll and drafts
//! live in the state, never in widget order, so resizing loses nothing.
use ratatui::Frame as TermFrame;
use ratatui::layout::{Constraint, Layout as Split, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use rustline::{Rustline, Segment, Separators};

use super::detail::Frame;
use super::filter_form::FilterForm;
use super::overlay::Overlay;
use super::{App, Layout, Panel, Workspace};
use crate::ui::tui::list::{ListState, Load, More};
use crate::ui::tui::search::Search;
use crate::ui::tui::text::{fit, middle, pad, skip_cells, width};
use crate::ui::tui::theme::{
    self, BASE, BLUE, CYAN, GREEN, LAVENDER, MAUVE, OVERLAY0, PEACH, RED, SURFACE0, SURFACE1, TEXT,
    YELLOW,
};
use forge_core::shared::doc::{Cell, Row, RowData, TextLine, Tone, Width, WorkView};
use forge_core::shared::form::FieldKind;
use forge_core::shared::identity::RepoRef;
use forge_core::shared::time;

pub fn draw(frame: &mut TermFrame<'_>, app: &mut App) {
    app.text_area.set(Rect::default());
    let area = frame.area();
    app.layout = Layout::for_size(area.width, area.height);
    if app.layout == Layout::TooSmall {
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("Enlarge terminal — minimum 40 x 10"),
                Line::styled("[q] quit", theme::muted()),
            ])
            .wrap(ratatui::widgets::Wrap { trim: true }),
            area,
        );
        return;
    }
    let [header, body, status, hints] = Split::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_header(frame, header, app);
    match app.layout {
        Layout::Wide => wide(frame, body, app),
        Layout::Medium => medium(frame, body, app),
        _ => single(frame, body, app),
    }
    draw_status(frame, status, app);
    let line = app.hints().join("  ");
    frame.render_widget(
        Paragraph::new(fit(&line, hints.width as usize)).style(theme::text()),
        hints,
    );

    draw_overlays(frame, area, app);
    if app.overlays.is_empty() {
        if app.which_key.is_open() {
            app.text_area.set(Rect::default());
        }
        app.which_key.draw(
            frame,
            area,
            2,
            "Space",
            whichkey::Colors {
                base: BASE,
                border: BLUE,
                title: LAVENDER,
                key: PEACH,
                group: MAUVE,
                text: TEXT,
                subtle: OVERLAY0,
            },
        );
    }
}

// ---- layouts ----------------------------------------------------------------------

fn wide(frame: &mut TermFrame<'_>, body: Rect, app: &mut App) {
    let [left, right] =
        Split::horizontal([Constraint::Length(34), Constraint::Min(20)]).areas(body);
    let [context, repos] = Split::vertical([Constraint::Length(7), Constraint::Min(3)]).areas(left);
    let [work, detail] =
        Split::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(right);
    draw_panel(frame, context, app, Panel::Context);
    draw_panel(frame, repos, app, Panel::Repos);
    draw_panel(frame, work, app, Panel::Work);
    draw_panel(frame, detail, app, Panel::Detail);
}

fn medium(frame: &mut TermFrame<'_>, body: Rect, app: &mut App) {
    match app.focus {
        Panel::Context | Panel::Repos => {
            // The focused one gets the content area; the others stay as titles.
            let [a, b, c, d] = Split::vertical([
                Constraint::Length(if app.focus == Panel::Context {
                    body.height.saturating_sub(3)
                } else {
                    1
                }),
                Constraint::Length(if app.focus == Panel::Repos {
                    body.height.saturating_sub(3)
                } else {
                    1
                }),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(body);
            for (area, panel) in [(a, Panel::Context), (b, Panel::Repos)] {
                if panel == app.focus {
                    draw_panel(frame, area, app, panel);
                } else {
                    draw_title_line(frame, area, app, panel);
                }
            }
            draw_title_line(frame, c, app, Panel::Work);
            draw_title_line(frame, d, app, Panel::Detail);
        }
        Panel::Work | Panel::Detail => {
            let [a, b, rest] = Split::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(4),
            ])
            .areas(body);
            draw_title_line(frame, a, app, Panel::Context);
            draw_title_line(frame, b, app, Panel::Repos);
            let (w, d) = if app.focus == Panel::Work {
                (60, 40)
            } else {
                (40, 60)
            };
            let [work, detail] =
                Split::vertical([Constraint::Percentage(w), Constraint::Percentage(d)]).areas(rest);
            draw_panel(frame, work, app, Panel::Work);
            draw_panel(frame, detail, app, Panel::Detail);
        }
    }
}

fn single(frame: &mut TermFrame<'_>, body: Rect, app: &mut App) {
    let [switcher, panel] =
        Split::vertical([Constraint::Length(1), Constraint::Min(2)]).areas(body);
    let mut spans: Vec<Span> = Vec::new();
    for p in Panel::ALL {
        let style = if p == app.focus {
            Style::new().fg(CYAN).add_modifier(Modifier::BOLD)
        } else {
            theme::muted()
        };
        spans.push(Span::styled(format!("[{}]", p.number()), style));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        format!("| focus {}", app.focus.number()),
        theme::muted(),
    ));
    frame.render_widget(Paragraph::new(Line::from(spans)), switcher);
    draw_panel(frame, panel, app, app.focus);
}

// ---- header and status ------------------------------------------------------------

fn account_of(app: &App, repo: &RepoRef) -> String {
    format!(
        "{} / {}",
        repo.provider.name(),
        app.me(&repo.host_ref())
            .unwrap_or_else(|| repo.host.clone())
    )
}

fn draw_header(frame: &mut TermFrame<'_>, area: Rect, app: &App) {
    let w = area.width as usize;
    let ws = app.active.as_ref();
    let small = app.layout == Layout::Small;
    let first = match ws {
        Some(ws) if small => format!(
            "{} {} | {}",
            ws.repo.provider.short(),
            ws.repo.path,
            ws.view.name()
        ),
        Some(ws) => format!("gtui | {} | {}", ws.repo.full(), account_of(app, &ws.repo)),
        None => format!("gtui | no active repository | {}", app.scope.label()),
    };
    let second = match ws {
        Some(ws) => {
            let mut parts = vec![ws.view.name().to_owned()];
            if let Some(state) = ws.current() {
                let summary = state.filters.summary();
                if !summary.is_empty() {
                    parts.push(summary);
                }
            }
            if let Some(branch) = &ws.branch {
                parts.push(format!("branch {branch}"));
            }
            parts.push(list_state_text(
                ws.current().map(|v| &v.list),
                &ws.title().to_lowercase(),
            ));
            parts.push(if app.busy() > 0 {
                format!("{} loading", app.busy())
            } else {
                "no operations running".into()
            });
            parts.join(" | ")
        }
        None => "Choose a repository in [2] and press Enter".into(),
    };
    let mut lines = vec![Line::styled(
        fit(&first, w),
        Style::new().fg(LAVENDER).add_modifier(Modifier::BOLD),
    )];
    if area.height > 1 {
        lines.push(Line::styled(fit(&second, w), theme::muted()));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// `last updated 14:32`, `Loading pull requests…`, `STALE · last updated …`.
fn list_state_text(list: Option<&ListState>, noun: &str) -> String {
    let Some(list) = list else {
        return "not loaded".into();
    };
    let updated = list
        .updated
        .map(|t| format!("last updated {}", time::clock(t)));
    match &list.load {
        Load::Loading => format!("Loading {noun}…"),
        Load::Refreshing => format!("Refreshing · {}", updated.unwrap_or_default()),
        Load::Failed(_) if !list.rows.is_empty() => {
            format!("STALE · {}", updated.unwrap_or_default())
        }
        Load::Failed(error) => error.title().into(),
        Load::Idle => "not loaded".into(),
        Load::Ready => updated.unwrap_or_else(|| "ready".into()),
    }
}

fn mode(app: &App) -> &'static str {
    match app.overlays.last() {
        Some(Overlay::Text { title, .. }) if title.contains("Help") => "HELP",
        Some(Overlay::Text { .. }) => "SETTINGS",
        Some(Overlay::Palette(p)) if p.browse => "BROWSE",
        Some(Overlay::Palette(_)) => "SEARCH",
        Some(Overlay::Filter { form, .. }) => form.mode(),
        Some(Overlay::Activity(_)) => "ACTIVITY",
        Some(Overlay::Action(view)) => view.form.mode(),
        Some(Overlay::Quit { .. }) => "CONFIRM",
        None => {
            let editing = match app.focus {
                Panel::Context => app.context.search.is_editing(),
                Panel::Repos => app.repos.search.is_editing(),
                Panel::Work => app.current_list().is_some_and(|l| l.search.is_editing()),
                Panel::Detail => app.detail.shown().is_some_and(|f| f.search().is_editing()),
            };
            if editing { "SEARCH" } else { "NORMAL" }
        }
    }
}

fn cursor_label(app: &App) -> String {
    match app.focus {
        Panel::Context => app
            .context
            .selected()
            .map(|r| r.label.clone())
            .unwrap_or_default(),
        Panel::Repos => app
            .repos
            .selected()
            .map(|r| r.label.clone())
            .unwrap_or_default(),
        Panel::Work => app
            .current_list()
            .and_then(ListState::selected)
            .map(|r| r.label.clone())
            .unwrap_or_default(),
        Panel::Detail => app
            .detail
            .shown()
            .map(|f| match f.list.selected().filter(|_| f.is_list()) {
                Some(row) if !row.label.is_empty() => format!("{} / {}", f.detail.title, row.label),
                _ => f.detail.title.clone(),
            })
            .unwrap_or_default(),
    }
}

fn search_text(app: &App) -> String {
    let (search, hay, position): (Option<&Search>, Vec<String>, usize) = match app.focus {
        Panel::Context => (
            Some(&app.context.search),
            app.context.haystack(),
            app.context.cursor,
        ),
        Panel::Repos => (
            Some(&app.repos.search),
            app.repos.haystack(),
            app.repos.cursor,
        ),
        Panel::Work => match app.current_list() {
            Some(l) => (Some(&l.search), l.haystack(), l.cursor),
            None => (None, Vec::new(), 0),
        },
        Panel::Detail => match app.detail.shown() {
            Some(f) if f.is_list() => (Some(&f.list.search), f.list.haystack(), f.list.cursor),
            Some(f) => (
                Some(&f.search),
                f.haystack(),
                f.jump_line.unwrap_or(f.top_line.get()),
            ),
            None => (None, Vec::new(), 0),
        },
    };
    let Some(search) = search else {
        return String::new();
    };
    if let Some(input) = search.input() {
        return format!("/{}▏", input.value());
    }
    search.status(&hay, position)
}

fn draw_status(frame: &mut TermFrame<'_>, area: Rect, app: &App) {
    let mode = mode(app);
    let mode_bg = match mode {
        "NORMAL" => BLUE,
        "SEARCH" | "BROWSE" => YELLOW,
        "INSERT" => GREEN,
        "FILTER" => PEACH,
        _ => MAUVE,
    };
    let mut bar = Rustline::new(
        rustline::Palette {
            base: SURFACE0,
            text: TEXT,
        },
        Separators::from_env(),
    )
    .left(Segment::new(mode, BASE, mode_bg).required().max_width(10));
    bar = bar.left(
        Segment::new(format!("focus {}", app.focus.number()), TEXT, SURFACE1).min_bar_width(50),
    );
    let label = cursor_label(app);
    if !label.is_empty() {
        bar = bar.left(
            Segment::new(label, TEXT, SURFACE0)
                .max_width(36)
                .min_width(6),
        );
    }
    let prefix = if app.which_key.is_open() {
        let mut keys = vec!["Space".to_owned()];
        keys.extend(app.which_key.path().iter().map(char::to_string));
        format!("{} …", keys.join(" "))
    } else {
        String::new()
    };
    let search = search_text(app);
    let center = if !prefix.is_empty() {
        prefix
    } else if let Some((message, _)) = &app.message {
        if search.is_empty() {
            message.clone()
        } else {
            format!("{search} · {message}")
        }
    } else {
        search
    };
    let message_tone = app.message.as_ref().map_or(Tone::Normal, |(_, t)| *t);
    let center_color = match message_tone {
        Tone::Bad => RED,
        Tone::Warn => YELLOW,
        Tone::Good => GREEN,
        Tone::Muted => OVERLAY0,
        _ => TEXT,
    };
    let (state, color) = state_word(app);
    bar = bar
        .right(Segment::new(state, BASE, color).required())
        .center(center, center_color);
    bar.draw(frame, area);
}

fn state_word(app: &App) -> (String, ratatui::style::Color) {
    if app.detail.opening.is_some() || app.busy() > 0 {
        return ("LOADING".into(), YELLOW);
    }
    let failed = match app.focus {
        Panel::Repos => matches!(app.repos.load, Load::Failed(_)),
        Panel::Work => app
            .current_list()
            .is_some_and(|l| matches!(l.load, Load::Failed(_))),
        Panel::Detail => app.detail.preview.error.is_some() && app.detail.stack.is_empty(),
        Panel::Context => false,
    };
    if failed {
        ("ERROR".into(), RED)
    } else {
        ("READY".into(), GREEN)
    }
}

// ---- panels -------------------------------------------------------------------------

fn panel_title(app: &App, panel: Panel) -> String {
    match panel {
        Panel::Context => "Context".into(),
        Panel::Repos => "Repositories".into(),
        Panel::Work => match &app.active {
            Some(ws) => format!("{} - {}", ws.title(), ws.repo.path),
            None => "Work".into(),
        },
        Panel::Detail => match (app.detail.top(), app.detail.preview.frame.as_ref()) {
            (Some(f), _) => format!("{} - {}", f.detail.title, f.detail.kind()),
            (None, Some(f)) => format!("Preview - {} - {}", f.detail.title, f.detail.kind()),
            (None, None) if app.detail.preview.loading => "Preview - loading".into(),
            _ => "Preview".into(),
        },
    }
}

fn block(app: &App, panel: Panel) -> Block<'static> {
    let focused = app.focus == panel;
    let marker = if focused { "> " } else { "" };
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(theme::border(focused));
    // `[3]` on one of its tabs names all of them; `[`/`]` cycle.
    if panel == Panel::Work
        && let Some(ws) = app.active.as_ref()
        && WorkView::TABS.contains(&ws.view)
    {
        let mut spans = vec![Span::styled(
            format!("{marker}[3] "),
            theme::border(focused),
        )];
        for (i, tab) in WorkView::TABS.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" | ", theme::muted()));
            }
            let name = match tab {
                WorkView::Requests => ws.repo.provider.requests_title(),
                WorkView::Registry => "Registry",
                other => other.name(),
            };
            spans.push(if *tab == ws.view {
                Span::styled(
                    name,
                    Style::new()
                        .fg(CYAN)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                )
            } else {
                Span::styled(name, theme::muted())
            });
        }
        spans.push(Span::styled(
            format!(" - {} ", ws.repo.path),
            theme::border(focused),
        ));
        return block.title(Line::from(spans));
    }
    block.title(Span::styled(
        format!("{marker}[{}] {}", panel.number(), panel_title(app, panel)),
        theme::border(focused),
    ))
}

fn draw_title_line(frame: &mut TermFrame<'_>, area: Rect, app: &App, panel: Panel) {
    if area.height == 0 {
        return;
    }
    let detail = match panel {
        Panel::Context => app.scope.label(),
        Panel::Repos => match &app.active {
            Some(ws) => format!(
                "* {} {} | {}",
                ws.repo.provider.short(),
                ws.repo.path,
                app.repos.count_text()
            ),
            None => app.repos.count_text(),
        },
        Panel::Work => app
            .current_list()
            .and_then(ListState::selected)
            .map(|r| r.label.clone())
            .unwrap_or_else(|| panel_title(app, panel)),
        Panel::Detail => panel_title(app, panel),
    };
    let name = match panel {
        Panel::Work => app.active.as_ref().map_or("Work".into(), Workspace::title),
        Panel::Detail => "Details".into(),
        other => panel_title(app, other),
    };
    let text = format!("[{}] {name}: {detail}", panel.number());
    frame.render_widget(
        Paragraph::new(fit(&text, area.width as usize)).style(theme::muted()),
        area,
    );
}

fn draw_panel(frame: &mut TermFrame<'_>, area: Rect, app: &mut App, panel: Panel) {
    if area.height < 2 {
        return draw_title_line(frame, area, app, panel);
    }
    let block = block(app, panel);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let focused = app.focus == panel;
    if focused {
        app.text_area.set(inner);
    }
    match panel {
        Panel::Context => {
            let rows = draw_list(
                frame,
                inner,
                &mut app.context,
                Vec::new(),
                None,
                focused,
                "No hosts",
            );
            app.page_rows[0] = rows;
        }
        Panel::Repos => {
            let mut header = vec![TextLine::tone(
                {
                    let summary = app.repo_filters.summary();
                    let count = app.repos.count_text();
                    if summary.is_empty() {
                        count
                    } else {
                        format!("{summary} · {count}")
                    }
                },
                Tone::Muted,
            )];
            if let Some(ws) = &app.active {
                let listed = app
                    .repos
                    .rows
                    .iter()
                    .any(|r| matches!(&r.data, RowData::Repo(repo) if *repo == ws.repo));
                if !listed && app.repos.load == Load::Ready && !app.repos.rows.is_empty() {
                    header.push(TextLine::tone(
                        "Active repository outside this scope",
                        Tone::Warn,
                    ));
                }
            }
            let active = app.active.as_ref().map(|w| w.repo.clone());
            let empty = match app.scope {
                super::Scope::Pinned => "No pinned repositories · Space Space → Pin repository",
                super::Scope::Recent => "No recent repositories yet",
                _ => "No repositories",
            };
            let rows = draw_list(
                frame,
                inner,
                &mut app.repos,
                header,
                active.as_ref(),
                focused,
                empty,
            );
            app.page_rows[1] = rows;
        }
        Panel::Work => {
            let Some(ws) = app.active.as_mut() else {
                let lines = vec![
                    Line::styled("No active repository.", theme::muted()),
                    Line::from(""),
                    Line::from("Move in [2] with j/k and press Enter to activate a repository."),
                    Line::styled(
                        "Moving the cursor alone never switches the project.",
                        theme::muted(),
                    ),
                ];
                frame.render_widget(
                    Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
                    inner,
                );
                return;
            };
            let view = ws.view;
            let provider = ws.repo.provider;
            let Some(state) = ws.views.get_mut(&view) else {
                return;
            };
            let summary = state.filters.summary();
            let filtered = summary != state.filters.defaults().summary();
            let count = if state.list.markable {
                let hidden = state
                    .list
                    .marked
                    .iter()
                    .filter(|marked| !state.list.rows.iter().any(|row| row.key == marked.key))
                    .count();
                format!(
                    "{} marked ({} hidden) · {}",
                    state.list.marked.len(),
                    hidden,
                    state.list.count_text()
                )
            } else {
                state.list.count_text()
            };
            let mut header = vec![TextLine::tone(
                if summary.is_empty() {
                    count
                } else if state.list.markable {
                    format!("{count} · {summary}")
                } else {
                    format!("{summary} · {count}")
                },
                Tone::Muted,
            )];
            if let (Load::Failed(error), false) = (&state.list.load, state.list.rows.is_empty()) {
                header.push(TextLine::tone(format!("STALE · {error}"), Tone::Bad));
            }
            let empty = if filtered {
                "No results for these filters · Space Space → Edit filters / Clear filters"
                    .to_owned()
            } else {
                empty_text(view, provider, &state.filters)
            };
            let rows = draw_list(frame, inner, &mut state.list, header, None, focused, &empty);
            app.page_rows[2] = rows;
        }
        Panel::Detail => {
            let preview_error = app.detail.preview.error.clone();
            let loading = app.detail.preview.loading;
            let opening = app
                .detail
                .opening
                .as_ref()
                .map(|(_, label, _)| label.clone());
            match app.detail.shown_mut() {
                Some(f) => {
                    let rows = draw_frame(frame, inner, f, focused);
                    app.page_rows[3] = rows;
                }
                None => {
                    let text = if let Some(label) = opening {
                        vec![Line::styled(format!("Opening {label}…"), theme::muted())]
                    } else if let Some(error) = preview_error {
                        error_lines(&error)
                    } else if loading {
                        vec![Line::styled("Loading preview…", theme::muted())]
                    } else if app.active.is_some() {
                        vec![Line::styled(
                            "Move in [3] to preview; Enter opens the detail here.",
                            theme::muted(),
                        )]
                    } else {
                        vec![Line::styled(
                            "Details of the selected object appear here.",
                            theme::muted(),
                        )]
                    };
                    frame.render_widget(
                        Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: true }),
                        inner,
                    );
                }
            }
        }
    }
}

fn empty_text(
    view: WorkView,
    provider: forge_core::shared::identity::Provider,
    filters: &forge_core::shared::form::Filters,
) -> String {
    let state = filters.get("state").to_lowercase();
    let state = if state.is_empty() || state == "all" {
        String::new()
    } else {
        format!("{state} ")
    };
    match view {
        WorkView::Overview => "Nothing here".into(),
        WorkView::Requests => format!(
            "No {state}{} · Space n p creates one in M1 · Space v o for Overview",
            provider.requests_title().to_lowercase()
        ),
        WorkView::Issues => format!("No {state}issues"),
        WorkView::Branches => "No branches".into(),
        WorkView::Cicd => format!(
            "No {}",
            forge_core::features::cicd::title(provider, filters).to_lowercase()
        ),
        WorkView::Registry => forge_core::features::registry::empty_text(filters).into(),
    }
}

fn error_lines(error: &forge_core::shared::cli::CliError) -> Vec<Line<'static>> {
    vec![
        Line::styled(
            error.title().to_owned(),
            Style::new().fg(RED).add_modifier(Modifier::BOLD),
        ),
        Line::from(error.detail().to_owned()),
        Line::from(""),
        Line::styled(error.recovery().to_owned(), theme::muted()),
    ]
}

fn to_line(line: &TextLine) -> Line<'static> {
    Line::from(
        line.spans
            .iter()
            .map(|(text, tone)| Span::styled(text.clone(), theme::tone(*tone)))
            .collect::<Vec<_>>(),
    )
}

/// Draws a list body; returns how many rows fit (for paging).
fn draw_list(
    frame: &mut TermFrame<'_>,
    area: Rect,
    list: &mut ListState,
    header: Vec<TextLine>,
    active: Option<&RepoRef>,
    focused: bool,
    empty: &str,
) -> usize {
    let header_rows = header.len().min(area.height.saturating_sub(1) as usize) as u16;
    let [head, body] =
        Split::vertical([Constraint::Length(header_rows), Constraint::Min(1)]).areas(area);
    frame.render_widget(
        Paragraph::new(
            header
                .iter()
                .map(|l| to_line(&fit_line(l, head.width as usize)))
                .collect::<Vec<_>>(),
        ),
        head,
    );
    let height = body.height as usize;
    if list.rows.is_empty() && list.footer().is_none() {
        let lines = match &list.load {
            Load::Loading => vec![Line::styled("Loading…", theme::muted())],
            Load::Failed(error) => error_lines(error),
            Load::Idle => vec![Line::styled("Not loaded · r loads", theme::muted())],
            _ => vec![Line::styled(empty.to_owned(), theme::muted())],
        };
        frame.render_widget(
            Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
            body,
        );
        return height;
    }
    list.scroll_into_view(height);
    let width = body.width as usize;
    let query = list.search.query().to_owned();
    let mut lines = Vec::new();
    for index in list.offset..(list.offset + height).min(list.len()) {
        let selected = index == list.cursor;
        let cursor = if selected { "> " } else { "  " };
        let marker = if list.markable && index < list.rows.len() {
            let marked = list
                .marked
                .iter()
                .any(|row| row.key == list.rows[index].key);
            format!("{cursor}[{}] ", if marked { "x" } else { " " })
        } else {
            cursor.to_owned()
        };
        let line = match list.rows.get(index) {
            Some(row) => row_line(row, width, &marker, &query, active),
            None => {
                let text = match list.more {
                    More::Failed(ref e) => format!("[Enter] Retry loading · {}", e.title()),
                    _ => list
                        .footer()
                        .map(|f| f.text().to_owned())
                        .unwrap_or_default(),
                };
                Line::from(vec![
                    Span::raw(marker),
                    Span::styled(text, Style::new().fg(BLUE)),
                ])
            }
        };
        let line = if selected && focused {
            line.style(theme::selected())
        } else {
            line
        };
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(lines), body);
    height
}

fn fit_line(line: &TextLine, max: usize) -> TextLine {
    let mut used = 0;
    let mut out = TextLine::default();
    for (text, tone) in &line.spans {
        if used >= max {
            break;
        }
        let piece = fit(text, max - used);
        used += width(&piece);
        out.spans.push((piece, *tone));
    }
    out
}

/// Which cells fit, dropping optional ones (priority 1 first) on narrow panels.
fn plan_cells(cells: &[Cell], available: usize) -> Vec<(usize, usize)> {
    let mut shown: Vec<usize> = (0..cells.len()).collect();
    loop {
        let fixed: usize = shown
            .iter()
            .map(|&i| match cells[i].width {
                Width::Fixed(w) => w as usize,
                _ => 0,
            })
            .sum::<usize>()
            + shown.len().saturating_sub(1);
        let flex = shown
            .iter()
            .filter(|&&i| !matches!(cells[i].width, Width::Fixed(_)))
            .count();
        let fits = fixed + flex * 8 <= available;
        let drop = shown
            .iter()
            .enumerate()
            .filter(|(_, i)| cells[**i].priority > 0)
            .min_by_key(|(_, i)| cells[**i].priority)
            .map(|(pos, _)| pos);
        match (fits, drop) {
            (true, _) | (false, None) => {
                let rest = available.saturating_sub(fixed);
                let each = rest.checked_div(flex).unwrap_or(0);
                let mut given = 0;
                let mut flex_seen = 0;
                return shown
                    .iter()
                    .map(|&i| {
                        let w = match cells[i].width {
                            Width::Fixed(w) => w as usize,
                            _ => {
                                flex_seen += 1;
                                let w = if flex_seen == flex {
                                    rest - given
                                } else {
                                    each
                                };
                                given += w;
                                w
                            }
                        };
                        (i, w)
                    })
                    .collect();
            }
            (false, Some(pos)) => {
                shown.remove(pos);
            }
        }
    }
}

fn row_line(
    row: &Row,
    width_cells: usize,
    marker: &str,
    query: &str,
    active: Option<&RepoRef>,
) -> Line<'static> {
    let mut spans = vec![Span::raw(marker.to_owned())];
    let is_active = matches!((&row.data, active), (RowData::Repo(r), Some(a)) if r == a);
    let heading = row.data == RowData::Heading;
    let plan = plan_cells(&row.cells, width_cells.saturating_sub(width(marker)));
    for (n, (i, w)) in plan.iter().enumerate() {
        if n > 0 {
            spans.push(Span::raw(" "));
        }
        let cell = &row.cells[*i];
        let text = if n == 0 && is_active && cell.text.trim().is_empty() {
            "*".to_owned()
        } else {
            cell.text.clone()
        };
        let shown = match cell.width {
            Width::FlexMiddle => middle(&text, *w),
            _ => fit(&text, *w),
        };
        let mut style = theme::tone(cell.tone);
        if heading {
            style = theme::tone(Tone::Heading);
        }
        let last = n + 1 == plan.len();
        let padded = if last { shown } else { pad(&shown, *w) };
        spans.extend(highlight(&padded, query, style));
    }
    Line::from(spans)
}

/// Splits `text` into spans with the smartcase matches of `query` highlighted.
fn highlight(text: &str, query: &str, style: Style) -> Vec<Span<'static>> {
    if query.is_empty() {
        return vec![Span::styled(text.to_owned(), style)];
    }
    let case = query.chars().any(char::is_uppercase);
    let norm = |c: char| {
        if case {
            c
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    };
    let chars: Vec<char> = text.chars().collect();
    let q: Vec<char> = query.chars().map(norm).collect();
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < chars.len() {
        if i + q.len() <= chars.len()
            && chars[i..i + q.len()]
                .iter()
                .map(|c| norm(*c))
                .eq(q.iter().copied())
        {
            if !plain.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut plain), style));
            }
            spans.push(Span::styled(
                chars[i..i + q.len()].iter().collect::<String>(),
                theme::highlight(),
            ));
            i += q.len();
        } else {
            plain.push(chars[i]);
            i += 1;
        }
    }
    if !plain.is_empty() {
        spans.push(Span::styled(plain, style));
    }
    spans
}

/// Word-wraps a styled line to `max` cells.
fn wrap_line(line: &TextLine, max: usize) -> Vec<TextLine> {
    let max = max.max(1);
    let chars: Vec<(char, Tone)> = line
        .spans
        .iter()
        .flat_map(|(t, tone)| t.chars().map(move |c| (c, *tone)))
        .collect();
    let cw = |c: char| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
    if chars.iter().map(|(c, _)| cw(*c)).sum::<usize>() <= max {
        return vec![line.clone()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut used = 0;
        let mut end = start;
        while end < chars.len() && used + cw(chars[end].0) <= max {
            used += cw(chars[end].0);
            end += 1;
        }
        if end < chars.len()
            && let Some(space) = (start + 1..end).rev().find(|&i| chars[i].0 == ' ')
        {
            end = space + 1;
        }
        if end == start {
            end = start + 1;
        }
        let mut piece = TextLine::default();
        for &(c, tone) in &chars[start..end] {
            match piece.spans.last_mut() {
                Some((text, t)) if *t == tone => text.push(c),
                _ => piece.spans.push((c.to_string(), tone)),
            }
        }
        out.push(piece);
        start = end;
        while start < chars.len() && chars[start].0 == ' ' {
            start += 1;
        }
    }
    out
}

/// Draws an opened or preview detail; returns the page height.
fn draw_frame(frame: &mut TermFrame<'_>, area: Rect, f: &mut Frame, focused: bool) -> usize {
    let mut top: Vec<TextLine> = Vec::new();
    if let Some(notice) = &f.detail.notice {
        top.push(TextLine::tone(notice.clone(), Tone::Warn));
    }
    if f.is_list() {
        let (mut header, footer) = match &f.detail.body {
            forge_core::shared::doc::Body::List { header, footer, .. } => {
                (header.clone(), footer.clone())
            }
            _ => (Vec::new(), Vec::new()),
        };
        if !f.filter.is_empty() {
            header.push(TextLine::tone(
                format!("Filter: contains {} · F changes it", f.filter),
                Tone::Accent,
            ));
        }
        top.extend(header);
        let footer_rows = footer.len().min(area.height.saturating_sub(3) as usize / 2) as u16;
        let [main, foot] =
            Split::vertical([Constraint::Min(2), Constraint::Length(footer_rows)]).areas(area);
        let page = draw_list(
            frame,
            main,
            &mut f.list,
            top,
            None,
            focused,
            "Nothing to show",
        );
        frame.render_widget(
            Paragraph::new(
                footer
                    .iter()
                    .map(|l| to_line(&fit_line(l, foot.width as usize)))
                    .collect::<Vec<_>>(),
            ),
            foot,
        );
        f.page.set(page);
        return page;
    }

    let status_row = u16::from(f.detail.log);
    let top_rows = top.len().min(2) as u16;
    let [head, body, status] = Split::vertical([
        Constraint::Length(top_rows),
        Constraint::Min(1),
        Constraint::Length(status_row),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(
            top.iter()
                .map(|l| to_line(&fit_line(l, head.width as usize)))
                .collect::<Vec<_>>(),
        ),
        head,
    );
    let width_cells = body.width as usize;
    let height = body.height as usize;
    let wraps = f.wraps();
    let mut visual: Vec<(usize, TextLine)> = Vec::new();
    for (i, line) in f.lines().iter().enumerate() {
        if wraps {
            visual.extend(wrap_line(line, width_cells).into_iter().map(|l| (i, l)));
        } else {
            let mut shifted = TextLine::default();
            let mut skip = f.hscroll;
            for (text, tone) in &line.spans {
                let w = width(text);
                if skip >= w {
                    skip -= w;
                    continue;
                }
                shifted.spans.push((skip_cells(text, skip), *tone));
                skip = 0;
            }
            visual.push((i, fit_line(&shifted, width_cells)));
        }
    }
    let max = visual.len().saturating_sub(height);
    if let Some(line) = f.jump_line.take() {
        if let Some(pos) = visual.iter().position(|(l, _)| *l == line) {
            f.scroll = pos.saturating_sub(height / 3);
        }
        f.jump_line = None;
        f.top_line.set(line);
    }
    if f.follow {
        f.scroll = max;
        f.new_lines = 0;
    }
    f.scroll = f.scroll.min(max);
    f.max_scroll.set(max);
    f.page.set(height.max(1));
    if let Some((logical, _)) = visual.get(f.scroll)
        && (f.search().query().is_empty() || f.top_line.get() < *logical)
    {
        f.top_line.set(*logical);
    }
    let query = f.search().query().to_owned();
    let lines: Vec<Line> = visual
        .iter()
        .skip(f.scroll)
        .take(height)
        .map(|(_, l)| {
            let mut spans = Vec::new();
            for (text, tone) in &l.spans {
                spans.extend(highlight(text, &query, theme::tone(*tone)));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    if status_row == 1 {
        let text = if f.follow {
            "FOLLOW on · k or / stops following".to_owned()
        } else if f.new_lines > 0 {
            format!("FOLLOW off · +{} new lines · G follows", f.new_lines)
        } else {
            "FOLLOW off · G follows".to_owned()
        };
        let style = if f.follow {
            Style::new().fg(GREEN)
        } else {
            Style::new().fg(YELLOW)
        };
        frame.render_widget(
            Paragraph::new(fit(&text, status.width as usize)).style(style),
            status,
        );
    }
    height
}

// ---- overlays ------------------------------------------------------------------------

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2)).max(10);
    let h = h.min(area.height.saturating_sub(2)).max(3);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 3,
        width: w,
        height: h,
    }
}

fn overlay_block(title: &str) -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(CYAN))
        .title(Span::styled(
            title.to_owned(),
            Style::new().fg(LAVENDER).add_modifier(Modifier::BOLD),
        ))
}

fn draw_overlays(frame: &mut TermFrame<'_>, area: Rect, app: &App) {
    // Only the top layer is interactive; the layers below stay visible.
    for overlay in &app.overlays {
        app.text_area.set(Rect::default());
        match overlay {
            Overlay::Text {
                title,
                lines,
                popup,
            } => {
                let lines: Vec<Line> = lines.iter().map(to_line).collect();
                popup.render(frame, area, title, lines, Style::new().fg(CYAN));
                app.text_area.set(popup.text_area.get());
            }
            Overlay::Palette(palette) => app.text_area.set(draw_palette(frame, area, palette)),
            Overlay::Action(view) => app.text_area.set(draw_action(frame, area, &view.form)),
            Overlay::Quit { focus } => app.text_area.set(draw_quit(frame, area, app, *focus)),
            Overlay::Filter { form, .. } => app.text_area.set(draw_form(frame, area, form)),
            Overlay::Activity(view) => app.text_area.set(draw_activity(frame, area, app, view)),
        }
    }
}

fn draw_palette(frame: &mut TermFrame<'_>, area: Rect, palette: &super::overlay::Palette) -> Rect {
    let rect = centered(area, 76, 22);
    frame.render_widget(Clear, rect);
    let block = overlay_block(" Actions ");
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let w = inner.width as usize;
    let (shown, cursor) = palette.input.view(w.saturating_sub(3));
    let mut lines = vec![
        Line::styled(fit(&palette.target, w), theme::muted()),
        Line::from(vec![
            Span::styled("> ", Style::new().fg(PEACH)),
            Span::raw(shown),
        ]),
    ];
    let visible = palette.visible();
    let rows = inner.height.saturating_sub(2) as usize;
    let start = palette.selected.saturating_sub(rows.saturating_sub(1));
    if visible.is_empty() {
        lines.push(Line::styled(
            "No matching action · Enter does nothing",
            theme::muted(),
        ));
    }
    for (n, &index) in visible.iter().enumerate().skip(start).take(rows) {
        let entry = &palette.entries[index];
        let selected = n == palette.selected;
        let mut spans = vec![Span::raw(if selected { "> " } else { "  " })];
        match &entry.blocked {
            None => spans.push(Span::styled(entry.label.clone(), theme::text())),
            Some(reason) => {
                spans.push(Span::styled(entry.label.clone(), theme::muted()));
                spans.push(Span::styled(
                    format!(" — {reason}"),
                    Style::new().fg(SURFACE1),
                ));
            }
        }
        let line = Line::from(spans);
        lines.push(if selected {
            line.style(theme::selected())
        } else {
            line
        });
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if !palette.browse {
        frame.set_cursor_position(Position::new(inner.x + 2 + cursor as u16, inner.y + 1));
    }
    inner
}

fn draw_form(frame: &mut TermFrame<'_>, area: Rect, form: &FilterForm) -> Rect {
    let height = form.draft.fields.len() as u16
        + 7
        + u16::from(form.naming.is_some())
        + u16::from(form.note.is_some());
    let rect = centered(area, 68, height);
    frame.render_widget(Clear, rect);
    let block = overlay_block(&format!(" {} ", form.title));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let w = inner.width as usize;
    let label_w = form
        .draft
        .fields
        .iter()
        .map(|f| width(f.label))
        .max()
        .unwrap_or(8)
        .min(w / 2);
    let mut lines = vec![
        Line::styled(fit(&format!("Target: {}", form.target), w), theme::muted()),
        Line::from(""),
    ];
    let mut cursor_at = None;
    for (i, field) in form.draft.fields.iter().enumerate() {
        let focused = form.focus == i;
        let marker = if focused { "> " } else { "  " };
        let label = pad(field.label, label_w);
        let value_w = w.saturating_sub(label_w + 4);
        let mut spans = vec![
            Span::raw(marker),
            Span::styled(label, Style::new().fg(BLUE)),
            Span::raw("  "),
        ];
        match (&field.kind, &field.unsupported) {
            (_, Some(reason)) => spans.push(Span::styled(
                fit(&format!("unsupported — {reason}"), value_w),
                theme::muted(),
            )),
            (FieldKind::Choice { options, selected }, None) => {
                let text = format!(
                    "‹ {} ›",
                    options.get(*selected).cloned().unwrap_or_default()
                );
                spans.push(Span::styled(text, theme::text()));
            }
            (FieldKind::Text(_), None) => {
                let input = form.inputs[i].clone().unwrap_or_default();
                let (shown, cursor) = input.view(value_w.max(1));
                if focused && form.inserting {
                    cursor_at = Some((label_w + 4 + cursor) as u16);
                }
                let shown = if shown.is_empty() && !(focused && form.inserting) {
                    "—".to_owned()
                } else {
                    shown
                };
                spans.push(Span::styled(shown, theme::text()));
            }
        }
        let line = Line::from(spans);
        lines.push(if focused {
            line.style(theme::selected())
        } else {
            line
        });
    }
    lines.push(Line::from(""));
    let mut buttons = vec![Span::raw("  ")];
    for (n, name) in form.buttons().iter().enumerate() {
        let focused = form.focus == form.draft.fields.len() + n;
        let style = if focused {
            Style::new().fg(BASE).bg(CYAN).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(BLUE)
        };
        buttons.push(Span::styled(format!("[{name}]"), style));
        buttons.push(Span::raw("   "));
    }
    lines.push(Line::from(buttons));
    if let Some(input) = &form.naming {
        let (shown, cursor) = input.view(w.saturating_sub(12).max(1));
        cursor_at = None;
        frame.set_cursor_position(Position::new(
            inner.x + 10 + cursor as u16,
            inner.y + lines.len() as u16,
        ));
        lines.push(Line::from(vec![
            Span::styled("Save as   ", Style::new().fg(BLUE)),
            Span::styled(shown, theme::selected()),
        ]));
    }
    if let Some(note) = &form.note {
        lines.push(Line::styled(fit(note, w), Style::new().fg(YELLOW)));
    }
    if form.is_dirty() {
        lines.push(Line::styled(
            "Changed · applies only with [Apply]",
            Style::new().fg(YELLOW),
        ));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if let Some(col) = cursor_at {
        frame.set_cursor_position(Position::new(
            inner.x + col,
            inner.y + 2 + form.focus as u16,
        ));
    }
    if let (Some(highlight), Some(field)) = (form.dropdown, form.field())
        && let FieldKind::Choice { options, .. } = &field.kind
    {
        let drop = Rect {
            x: (inner.x + label_w as u16 + 4).min(area.width.saturating_sub(10)),
            y: (inner.y + 3 + form.focus as u16).min(area.height.saturating_sub(3)),
            width: options.iter().map(|o| width(o)).max().unwrap_or(4) as u16 + 4,
            height: (options.len() as u16 + 2)
                .min(area.height.saturating_sub(inner.y + 3 + form.focus as u16)),
        };
        frame.render_widget(Clear, drop);
        let block = overlay_block("");
        let list_area = block.inner(drop);
        frame.render_widget(block, drop);
        let lines: Vec<Line> = options
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let line = Line::from(format!("{} {o}", if i == highlight { ">" } else { " " }));
                if i == highlight {
                    line.style(theme::selected())
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), list_area);
    }
    inner
}

fn draw_activity(
    frame: &mut TermFrame<'_>,
    area: Rect,
    app: &App,
    view: &super::overlay::ActivityView,
) -> Rect {
    if let Some((index, popup)) = &view.viewing
        && let Some(entry) = app.activity.get(*index)
    {
        let mut lines = vec![
            Line::styled(
                format!("{} · {}", entry.action, entry.target),
                Style::new().fg(LAVENDER),
            ),
            Line::from(format!(
                "{} · started {} · finished {}",
                entry.state,
                time::clock(entry.started),
                entry.finished.map_or("—".into(), time::clock)
            )),
            Line::from(""),
        ];
        if let Some(handle) = &entry.handle {
            lines.extend(handle.text().lines().map(|l| Line::from(l.to_owned())));
            if entry.state == "RUNNING" {
                let hint = if handle.cancellable() {
                    "Running · c cancels the local process (remote work may continue)"
                } else {
                    "Running · a remote request cannot be cancelled from here"
                };
                lines.push(Line::styled(hint, Style::new().fg(YELLOW)));
            }
        }
        lines.extend(entry.output.lines().map(|l| Line::from(l.to_owned())));
        popup.render(
            frame,
            area,
            " Activity output ",
            lines,
            Style::new().fg(CYAN),
        );
        return popup.text_area.get();
    }
    let rect = centered(area, 90, 20);
    frame.render_widget(Clear, rect);
    let block = overlay_block(" Activity · local operations, not remote CI ");
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let w = inner.width as usize;
    let mut lines = Vec::new();
    if app.activity.is_empty() {
        lines.push(Line::styled(
            "No local operations yet. Copy and Open web are recorded here.",
            theme::muted(),
        ));
    }
    let rows = inner.height as usize;
    let start = view.cursor.saturating_sub(rows.saturating_sub(1));
    for (i, entry) in app.activity.iter().enumerate().skip(start).take(rows) {
        let tone = forge_core::shared::doc::state_tone(entry.state);
        let text = format!(
            " {} {}",
            time::clock(entry.started),
            fit(
                &format!("{} · {}", entry.action, entry.target),
                w.saturating_sub(22)
            )
        );
        let line = Line::from(vec![
            Span::raw(if i == view.cursor { ">" } else { " " }),
            Span::styled(pad(entry.state, 10), theme::tone(tone)),
            Span::raw(text),
        ]);
        lines.push(if i == view.cursor {
            line.style(theme::selected())
        } else {
            line
        });
    }
    frame.render_widget(Paragraph::new(lines), inner);
    inner
}

// ---- action forms -------------------------------------------------------------------

fn button_spans(buttons: &[String], focused: Option<usize>, commit: &str) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw("  ")];
    for (i, name) in buttons.iter().enumerate() {
        let is_commit = name == commit && name != "Cancel" && name != "Back";
        let style = if focused == Some(i) {
            Style::new()
                .fg(BASE)
                .bg(if is_commit { PEACH } else { CYAN })
                .add_modifier(Modifier::BOLD)
        } else if is_commit {
            Style::new().fg(PEACH)
        } else {
            Style::new().fg(BLUE)
        };
        let marker = if focused == Some(i) { "> " } else { "" };
        spans.push(Span::styled(format!("{marker}[{name}]"), style));
        spans.push(Span::raw("   "));
    }
    spans
}

fn wrapped(lines: &[TextLine], width: usize) -> Vec<Line<'static>> {
    lines
        .iter()
        .flat_map(|l| wrap_line(l, width))
        .map(|l| to_line(&l))
        .collect()
}

fn draw_action(frame: &mut TermFrame<'_>, area: Rect, form: &crate::ui::tui::form::Form) -> Rect {
    use super::form::{Editor, Stage};
    use forge_core::shared::action::Kind;
    let rect = centered(area, 92, area.height.saturating_sub(2));
    frame.render_widget(Clear, rect);
    let block = overlay_block(&format!(" {} ", form.spec.title));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let w = inner.width as usize;
    let mut lines: Vec<Line> = form
        .spec
        .target
        .iter()
        .map(|t| Line::styled(fit(t, w), Style::new().fg(LAVENDER)))
        .collect();
    if !form.spec.summary.is_empty() {
        lines.push(Line::from(""));
        lines.extend(wrapped(&form.spec.summary, w));
    }
    if let Some(notice) = &form.notice {
        lines.push(Line::styled(fit(notice, w), Style::new().fg(YELLOW)));
    }
    if let Some(error) = &form.error {
        lines.extend(wrapped(&[TextLine::tone(error.clone(), Tone::Bad)], w));
    }
    lines.push(Line::from(""));
    let mut cursor = None;
    let button_focus = form.focus.checked_sub(form.spec.fields.len());
    match &form.stage {
        Stage::Review(review) => {
            lines.push(Line::styled(
                "Review — nothing has been sent yet",
                Style::new().fg(PEACH).add_modifier(Modifier::BOLD),
            ));
            let room = (inner.height as usize).saturating_sub(lines.len() + 3);
            let body = wrapped(review, w);
            let shown = body.len().min(room);
            lines.extend(body.into_iter().take(shown));
            if shown < wrapped(review, w).len() {
                lines.push(Line::styled(
                    "… more not shown; enlarge the terminal",
                    theme::muted(),
                ));
            }
        }
        _ => {
            let label_w = form
                .spec
                .fields
                .iter()
                .map(|f| width(f.label))
                .max()
                .unwrap_or(8)
                .min(w / 3);
            let value_w = w.saturating_sub(label_w + 4).max(4);
            for (i, field) in form.spec.fields.iter().enumerate() {
                let focused = form.focus == i;
                let marker = if focused { "> " } else { "  " };
                let mut spans = vec![
                    Span::raw(marker),
                    Span::styled(pad(field.label, label_w), Style::new().fg(BLUE)),
                    Span::raw("  "),
                ];
                if let Some(reason) = &field.unsupported {
                    spans.push(Span::styled(
                        fit(&format!("unsupported — {reason}"), value_w),
                        theme::muted(),
                    ));
                    lines.push(Line::from(spans));
                    continue;
                }
                match (&field.kind, &form.editors[i]) {
                    (Kind::Text(_), Editor::Line(input)) => {
                        let (shown, col) = input.view(value_w);
                        if focused && form.inserting {
                            cursor = Some((label_w + 4 + col, lines.len()));
                        }
                        let shown = if shown.is_empty() && !(focused && form.inserting) {
                            "—".to_owned()
                        } else {
                            shown
                        };
                        spans.push(Span::styled(shown, theme::text()));
                        let line = Line::from(spans);
                        lines.push(if focused {
                            line.style(theme::selected())
                        } else {
                            line
                        });
                    }
                    (Kind::Multiline(_), Editor::Area(area_input)) => {
                        let line = Line::from(spans);
                        lines.push(if focused {
                            line.style(theme::selected())
                        } else {
                            line
                        });
                        let (row, col) = area_input.cursor();
                        let height = 6usize;
                        let start = row.saturating_sub(height - 1);
                        for (n, text) in area_input
                            .lines()
                            .iter()
                            .enumerate()
                            .skip(start)
                            .take(height)
                        {
                            if focused && form.inserting && n == row {
                                let visible = col.min(w.saturating_sub(6));
                                cursor = Some((4 + visible, lines.len()));
                            }
                            lines.push(Line::from(vec![
                                Span::styled("  │ ", theme::muted()),
                                Span::styled(fit(text, w.saturating_sub(6)), theme::text()),
                            ]));
                        }
                        if area_input.lines().len() > height {
                            lines.push(Line::styled(
                                format!("  │ {} lines", area_input.lines().len()),
                                theme::muted(),
                            ));
                        }
                    }
                    (Kind::Choice { options, selected }, _) => {
                        spans.push(Span::styled(
                            fit(
                                &format!(
                                    "‹ {} ›",
                                    options.get(*selected).cloned().unwrap_or_default()
                                ),
                                value_w,
                            ),
                            theme::text(),
                        ));
                        let line = Line::from(spans);
                        lines.push(if focused {
                            line.style(theme::selected())
                        } else {
                            line
                        });
                    }
                    (Kind::Toggle(on), _) => {
                        spans.push(Span::styled(
                            if *on { "[x] ON" } else { "[ ] OFF" },
                            Style::new().fg(if *on { YELLOW } else { TEXT }),
                        ));
                        let line = Line::from(spans);
                        lines.push(if focused {
                            line.style(theme::selected())
                        } else {
                            line
                        });
                    }
                    (Kind::Multi { .. }, _) => {
                        let value = field.value();
                        let text = if value.is_empty() {
                            "none · Enter chooses".to_owned()
                        } else {
                            value.replace(',', ", ")
                        };
                        spans.push(Span::styled(fit(&text, value_w), theme::text()));
                        let line = Line::from(spans);
                        lines.push(if focused {
                            line.style(theme::selected())
                        } else {
                            line
                        });
                    }
                    (Kind::Info(text), _) => {
                        spans.push(Span::styled(fit(text, value_w), theme::muted()));
                        lines.push(Line::from(spans));
                    }
                    // Form::new gives every text field its buffer.
                    (Kind::Text(_) | Kind::Multiline(_), _) => lines.push(Line::from(spans)),
                }
            }
        }
    }
    lines.push(Line::from(""));
    let buttons = match &form.stage {
        Stage::Closing { .. } => {
            // Buttons of the edit stage stay visible under the dialog.
            if form.spec.style == forge_core::shared::action::Style::Write
                && form.spec.review.is_some()
            {
                vec!["Cancel".to_owned(), "Review".to_owned()]
            } else {
                vec!["Cancel".to_owned(), form.spec.commit.clone()]
            }
        }
        _ => form.buttons(),
    };
    let focus = if matches!(form.stage, Stage::Closing { .. } | Stage::Submitting) {
        None
    } else {
        button_focus
    };
    lines.push(Line::from(button_spans(&buttons, focus, &form.spec.commit)));
    let total = lines.len();
    frame.render_widget(Paragraph::new(lines), inner);
    if let Some((col, row)) = cursor.filter(|(_, row)| *row < total && *row < inner.height as usize)
    {
        frame.set_cursor_position(Position::new(inner.x + col as u16, inner.y + row as u16));
    }

    // Layers inside the form: value picker, option list, unsaved-changes dialog.
    if let (Some((highlight, _)), Some(field)) = (&form.picker, form.field())
        && let Kind::Multi { options, chosen } = &field.kind
    {
        let rows: Vec<Line> = options
            .iter()
            .zip(chosen)
            .enumerate()
            .map(|(i, (o, c))| {
                let line = Line::from(format!(
                    "{} [{}] {o}",
                    if i == *highlight { ">" } else { " " },
                    if *c { "x" } else { " " }
                ));
                if i == *highlight {
                    line.style(theme::selected())
                } else {
                    line
                }
            })
            .collect();
        draw_list_popup(
            frame,
            area,
            &format!(
                " {} · Space marks · Enter applies · Esc reverts ",
                field.label
            ),
            rows,
            *highlight,
        );
    }
    if let (Some(highlight), Some(field)) = (form.dropdown, form.field())
        && let Kind::Choice { options, .. } = &field.kind
    {
        let rows: Vec<Line> = options
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let line = Line::from(format!("{} {o}", if i == highlight { ">" } else { " " }));
                if i == highlight {
                    line.style(theme::selected())
                } else {
                    line
                }
            })
            .collect();
        draw_list_popup(frame, area, &format!(" {} ", field.label), rows, highlight);
    }
    if let Stage::Closing { focus } = &form.stage {
        let rect = centered(area, 60, 6);
        frame.render_widget(Clear, rect);
        let block = overlay_block(" Unsaved changes ");
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let lines = vec![
            Line::from("This form has changes that were not sent."),
            Line::from(""),
            Line::from(button_spans(&form.buttons(), Some(*focus), "")),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
    }
    inner
}

fn draw_list_popup(
    frame: &mut TermFrame<'_>,
    area: Rect,
    title: &str,
    rows: Vec<Line<'static>>,
    highlight: usize,
) {
    let height = (rows.len() as u16 + 2)
        .min(area.height.saturating_sub(4))
        .max(3);
    let width = rows
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or(10)
        .max(width(title)) as u16
        + 4;
    let rect = centered(area, width, height);
    frame.render_widget(Clear, rect);
    let block = overlay_block(title);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let visible = inner.height as usize;
    let start = highlight.saturating_sub(visible.saturating_sub(1));
    frame.render_widget(
        Paragraph::new(
            rows.into_iter()
                .skip(start)
                .take(visible)
                .collect::<Vec<_>>(),
        ),
        inner,
    );
}

fn draw_quit(frame: &mut TermFrame<'_>, area: Rect, app: &App, focus: usize) -> Rect {
    let running = app.running_writes();
    let rect = centered(area, 72, running.len().min(6) as u16 + 7);
    frame.render_widget(Clear, rect);
    let block = overlay_block(" Operations are still running ");
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let mut lines = vec![Line::from("Quitting now leaves these unverified:")];
    for entry in running.iter().take(6) {
        lines.push(Line::styled(
            fit(
                &format!("  RUNNING  {} · {}", entry.action, entry.target),
                inner.width as usize,
            ),
            Style::new().fg(YELLOW),
        ));
    }
    lines.push(Line::styled(
        "Local processes (pull, clone) stop; remote writes may still finish.",
        theme::muted(),
    ));
    lines.push(Line::from(""));
    let buttons = vec!["Keep open".to_owned(), "Cancel and quit".to_owned()];
    lines.push(Line::from(button_spans(
        &buttons,
        Some(focus),
        "Cancel and quit",
    )));
    frame.render_widget(Paragraph::new(lines), inner);
    inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_marks_and_cursor_are_distinct_at_supported_sizes() {
        use ratatui::{Terminal, backend::TestBackend};
        for (width, height) in [(40, 10), (80, 24), (120, 32)] {
            let mut list = ListState::with_rows(vec![
                Row::new(
                    "1",
                    "issue #1",
                    vec![
                        Cell::fixed("#1", 7, Tone::Accent),
                        Cell::flex("Opraviť platbu 界"),
                    ],
                ),
                Row::new("2", "issue #2", vec![Cell::flex("Other issue")]),
            ]);
            list.markable = true;
            list.toggle_mark();
            list.cursor = 1;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    draw_list(frame, frame.area(), &mut list, vec![], None, true, "Empty");
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let first: String = (0..6).map(|x| buffer[(x, 0)].symbol()).collect();
            let second: String = (0..6).map(|x| buffer[(x, 1)].symbol()).collect();
            assert_eq!(first, "  [x] ");
            assert_eq!(second, "> [ ] ");
        }
    }

    #[test]
    fn layouts_follow_size_rules() {
        assert_eq!(Layout::for_size(120, 32), Layout::Wide);
        assert_eq!(Layout::for_size(109, 32), Layout::Medium);
        assert_eq!(Layout::for_size(80, 24), Layout::Medium);
        assert_eq!(Layout::for_size(79, 24), Layout::Small);
        assert_eq!(Layout::for_size(40, 10), Layout::Small);
        assert_eq!(Layout::for_size(39, 9), Layout::TooSmall);
        assert_eq!(Layout::for_size(120, 9), Layout::TooSmall);
    }

    #[test]
    fn narrow_rows_drop_optional_cells_first() {
        let cells = vec![
            Cell::fixed("#42", 7, Tone::Accent),
            Cell::flex("Retry failed payments"),
            Cell::fixed("REVIEW", 9, Tone::Warn),
            Cell::fixed("PASS", 8, Tone::Good).optional(3),
            Cell::fixed("alex", 12, Tone::Muted).optional(2),
            Cell::fixed("12m", 5, Tone::Muted).optional(1),
        ];
        let wide: Vec<usize> = plan_cells(&cells, 100).iter().map(|(i, _)| *i).collect();
        assert_eq!(wide, vec![0, 1, 2, 3, 4, 5]);
        let narrow: Vec<usize> = plan_cells(&cells, 36).iter().map(|(i, _)| *i).collect();
        assert_eq!(narrow, vec![0, 1, 2, 3]);
        let total: usize = plan_cells(&cells, 36).iter().map(|(_, w)| w).sum::<usize>() + 3;
        assert_eq!(total, 36);
    }

    #[test]
    fn wraps_keep_tones() {
        let line = TextLine::tone("Retry ", Tone::Good).push("transient failures", Tone::Normal);
        let wrapped = wrap_line(&line, 12);
        let texts: Vec<String> = wrapped.iter().map(TextLine::text).collect();
        assert_eq!(texts, vec!["Retry ", "transient ", "failures"]);
        assert_eq!(wrapped[0].spans[0].1, Tone::Good);
        assert_eq!(wrapped[1].spans[0].1, Tone::Normal);
    }

    #[test]
    fn highlight_is_smartcase() {
        let spans = highlight("Retry retry", "retry", Style::new());
        assert_eq!(spans.len(), 3);
        let spans = highlight("Retry retry", "Retry", Style::new());
        assert_eq!(spans.len(), 2);
    }
}
