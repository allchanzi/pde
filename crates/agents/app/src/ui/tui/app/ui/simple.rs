use super::*;
use crate::app::{
    provider::Provider,
    ux::{Controls, FOLDERS_FOCUS, MENU, MODE_FOCUS, SESSION_FOCUS},
};
use crate::features::agent_session::Recent;
use crate::presentation::texts;

pub(crate) fn state_label(state: State) -> &'static str {
    match state {
        State::Idle => texts::STATE_IDLE,
        State::Starting => texts::STATE_STARTING,
        State::Running => texts::STATE_RUNNING,
        State::Stopping => texts::STATE_STOPPING,
        State::Exited => texts::STATE_EXITED,
        State::Failed => texts::STATE_FAILED,
        State::Cancelled => texts::STATE_CANCELLED,
        State::Interrupted => texts::STATE_INTERRUPTED,
    }
}
pub(crate) fn panels(area: Rect, inspect: bool, active: bool) -> [Rect; 5] {
    if !active {
        return super::panels(area, inspect);
    }
    let [main, status, hints] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let [terminal, inspector] = super::super::windows::work(main, inspect, !inspect, false, 30);
    [Rect::default(), terminal, status, hints, inspector]
}
pub(crate) fn startup_too_small(size: ratatui::layout::Size) -> bool {
    size.width < 40 || size.height < 8
}
pub(crate) fn draw_startup_size_notice(frame: &mut Frame<'_>) {
    let area = frame.area();
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(texts::TOO_SMALL).wrap(Wrap { trim: false }),
        area,
    );
}
fn short_path(path: &str, width: u16) -> String {
    if Span::raw(path).width() <= width as usize {
        return path.into();
    }
    if width == 0 {
        return String::new();
    }
    let mut tail = Vec::new();
    let mut used = 1;
    for ch in path.chars().rev() {
        let cells = Span::raw(ch.to_string()).width();
        if used + cells > width as usize {
            break;
        }
        tail.push(ch);
        used += cells;
    }
    format!("…{}", tail.into_iter().rev().collect::<String>())
}
/// `text` within `width` cells, ending in "…" when cut.
fn cut_end(text: &str, width: usize) -> String {
    if Span::raw(text).width() <= width {
        return text.into();
    }
    let mut out = String::new();
    let mut used = 1;
    for ch in text.chars() {
        let cells = Span::raw(ch.to_string()).width();
        if used + cells > width {
            break;
        }
        out.push(ch);
        used += cells;
    }
    if width > 0 {
        out.push('…');
    }
    out
}
/// Width from which "Current project" and "Actions" sit side by side.
const WIDE_HOME_WIDTH: u16 = 96;
const HOME_HEADER: u16 = 2;
const HOME_PANEL: u16 = 8;
fn home_panels() -> panels::Panels {
    panels::Panels::new([HOME_PANEL, HOME_PANEL])
        .header(HOME_HEADER)
        .wide_from(WIDE_HOME_WIDTH)
}
/// Home layout: "Current project" and "Actions", then a full-width
/// "Recent sessions" panel with one row per session (at least one row).
fn home_layout(width: u16, sessions: usize) -> panels::Arrangement {
    let mut layout = home_panels().layout(width);
    let height = sessions.max(1) as u16 + 2;
    layout
        .rects
        .push(Rect::new(0, layout.height, width, height));
    layout.height += height;
    layout
}
/// Selectable row of each focus id (Start, Assistant, Project, Settings, Check CLI,
/// Design workflow, launch settings, recent sessions) in virtual (unscrolled) coordinates.
fn startup_targets(width: u16, sessions: usize) -> Vec<(usize, Rect)> {
    let layout = home_layout(width, sessions);
    let (p, a, r) = (layout.rects[0], layout.rects[1], layout.rects[2]);
    let row = |panel: Rect, line: u16| {
        Rect::new(
            panel.x + 1,
            panel.y + 1 + line,
            panel.width.saturating_sub(2),
            1,
        )
    };
    let mut targets = vec![
        (0, row(a, 0)),
        (1, row(p, 2)),
        (2, row(a, 1)),
        (3, row(a, 2)),
        (4, row(a, 3)),
        (7, row(a, 4)),
    ];
    targets.extend([(FOLDERS_FOCUS, row(p, 3)), (MODE_FOCUS, row(p, 4))]);
    targets.extend((0..sessions).map(|i| (SESSION_FOCUS + i, row(r, i as u16))));
    targets
}
fn startup_offset(size: ratatui::layout::Size, focus: usize, sessions: usize) -> usize {
    let work = size.height.saturating_sub(2).max(1);
    let targets = startup_targets(size.width, sessions);
    let row = targets
        .iter()
        .find(|(id, _)| *id == focus)
        .unwrap_or(&targets[0])
        .1
        .y;
    // Keep the panel's bottom border in view under its last row.
    let row = if focus >= SESSION_FOCUS && focus + 1 == SESSION_FOCUS + sessions {
        row + 1
    } else {
        row
    };
    home_layout(size.width, sessions).scroll_offset(row, work) as usize
}
fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => texts::JUST_NOW.into(),
        60..3600 => texts::fill(texts::MINUTES_AGO, &[("n", &(seconds / 60).to_string())]),
        3600..86400 => texts::fill(texts::HOURS_AGO, &[("n", &(seconds / 3600).to_string())]),
        _ => texts::fill(texts::DAYS_AGO, &[("n", &(seconds / 86400).to_string())]),
    }
}
fn recent_state(recent: &Recent, theme: &Theme) -> (&'static str, ratatui::style::Color) {
    if recent.running {
        return (texts::RECENT_RUNNING, theme.green);
    }
    if recent.external {
        // Started outside Factory; only the provider's transcript is known.
        return (texts::RECENT_SAVED, theme.subtle);
    }
    match recent.state {
        State::Exited => (texts::RECENT_EXITED, theme.blue),
        State::Cancelled => (texts::RECENT_ENDED, theme.pink),
        State::Failed => (texts::RECENT_FAILED, theme.red),
        State::Interrupted => (texts::RECENT_INTERRUPTED, theme.yellow),
        _ => (texts::RECENT_STOPPED, theme.subtle),
    }
}
fn home_buffer(
    width: u16,
    config: &Config,
    provider: Provider,
    cli: &Result<String, String>,
    focus: usize,
    recent: &[Recent],
    theme: &Theme,
) -> ratatui::buffer::Buffer {
    use ratatui::widgets::Widget;
    let layout = home_layout(width, recent.len());
    let area = layout.canvas();
    let mut buf = layout.buffer();
    buf.set_style(area, Style::new().fg(theme.text));
    let dim = Style::new().fg(theme.subtle);
    let strong = Style::new().fg(theme.text).add_modifier(Modifier::BOLD);
    Paragraph::new(vec![
        Line::from(vec![
            Span::styled(" ◆ ", Style::new().fg(theme.blue)),
            Span::styled(texts::HOME_BRAND, strong),
            Span::styled(format!("  v{}", env!("CARGO_PKG_VERSION")), dim),
        ]),
        Line::styled(texts::HOME_SUBTITLE, dim),
    ])
    .render(Rect::new(0, 0, width, HOME_HEADER), &mut buf);
    let project_focused = matches!(focus, 1 | 5 | 6);
    let palette = panels::Palette {
        focused: theme.blue,
        idle: theme.subtle,
    };
    let sessions_focused = focus >= SESSION_FOCUS;
    let project_block = panels::block(0, texts::HOME_PROJECT, project_focused, palette);
    let actions_block = panels::block(
        1,
        texts::HOME_ACTIONS,
        !project_focused && !sessions_focused,
        palette,
    );
    let sessions_block = panels::block(2, texts::HOME_SESSIONS, sessions_focused, palette);
    let (project_inner, actions_inner, sessions_inner) = (
        project_block.inner(layout.rects[0]),
        actions_block.inner(layout.rects[1]),
        sessions_block.inner(layout.rects[2]),
    );
    project_block.render(layout.rects[0], &mut buf);
    actions_block.render(layout.rects[1], &mut buf);
    sessions_block.render(layout.rects[2], &mut buf);

    let name = config
        .launch
        .cwd
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| config.launch.cwd.display().to_string());
    let path = short_path(
        &config.launch.cwd.to_string_lossy(),
        project_inner.width.saturating_sub(4),
    );
    let assistant = provider.name();
    let (status, status_color) = match cli {
        Ok(_) => (texts::CLI_AVAILABLE, theme.green),
        Err(_) => (texts::CLI_UNAVAILABLE, theme.red),
    };
    // A focused row gets a marker and the lazygit-style full-width highlight.
    let item = |id: usize, spans: Vec<Span<'static>>| {
        let selected = focus == id;
        let mut line = vec![
            Span::styled(
                if selected { "❯" } else { " " },
                Style::new().fg(theme.blue),
            ),
            Span::raw(" "),
        ];
        line.extend(spans);
        let line = Line::from(line);
        if selected {
            line.style(
                Style::new()
                    .fg(theme.blue)
                    .bg(theme.surface)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            line
        }
    };
    let action = |id: usize, icon: &'static str, label: &'static str, hint: &'static str| {
        let used = 2 + icon.chars().count() + 1 + label.chars().count() + hint.chars().count();
        let gap = (actions_inner.width as usize)
            .saturating_sub(used + 1)
            .max(1);
        let mut spans = vec![Span::raw(format!("{icon} {label}"))];
        if !hint.is_empty() {
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(
                hint,
                if focus == id {
                    Style::new().fg(theme.blue)
                } else {
                    dim
                },
            ));
        }
        item(id, spans)
    };
    let folders = std::iter::once(&config.launch.cwd)
        .chain(&config.launch.folders)
        .map(|f| f.file_name().unwrap_or(f.as_os_str()).to_string_lossy())
        .collect::<Vec<_>>()
        .join(", ");
    let folders = cut_end(&folders, (project_inner.width as usize).saturating_sub(16));
    let mode = config.launch.setting("mode");
    let mut project_lines = vec![
        Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("▣ {name}"), strong),
        ]),
        Line::from(vec![Span::raw("    "), Span::styled(path, dim)]),
        item(
            1,
            vec![
                Span::styled(format!("{:<13}", texts::HOME_PROVIDER), dim),
                Span::raw(format!("‹ {assistant} ›")),
            ],
        ),
        item(
            FOLDERS_FOCUS,
            vec![
                Span::styled(format!("{:<13}", texts::HOME_FOLDERS), dim),
                Span::raw(folders),
            ],
        ),
        // The mode is editable right here (h/l); custom policies live in Settings.
        item(
            MODE_FOCUS,
            vec![
                Span::styled(format!("{:<13}", texts::HOME_MODE), dim),
                Span::raw(format!("‹ {mode} ›")),
                Span::styled(
                    if mode == "custom" {
                        texts::HOME_MODE_CUSTOM
                    } else {
                        ""
                    },
                    dim,
                ),
            ],
        ),
    ];
    project_lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled(format!("{:<13}", texts::HOME_CLI_STATUS), dim),
        Span::styled("● ", Style::new().fg(status_color)),
        Span::raw(status),
    ]));
    Paragraph::new(project_lines).render(project_inner, &mut buf);
    Paragraph::new(vec![
        action(0, "▶", texts::HOME_START, "Enter"),
        action(2, "▣", texts::HOME_CHANGE_PROJECT, ""),
        action(3, "⚙", texts::HOME_SETTINGS_ACTION, ""),
        action(4, "↻", texts::HOME_CHECK_CLI, ""),
        action(7, "◆", texts::HOME_WORKFLOW, ""),
    ])
    .render(actions_inner, &mut buf);
    let now = crate::contracts::now();
    let session_lines: Vec<Line> = if recent.is_empty() {
        vec![Line::styled(texts::HOME_NO_SESSIONS, dim)]
    } else {
        recent
            .iter()
            .enumerate()
            .map(|(i, recent)| {
                let launch = &recent.config;
                // Names share one column so the projects line up.
                let provider = format!(
                    "{:<width$}",
                    launch.provider.unwrap_or_default().short_name(),
                    width = Provider::ALL
                        .iter()
                        .map(|p| p.short_name().len())
                        .max()
                        .unwrap_or(0)
                );
                let project = launch
                    .cwd
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| launch.cwd.display().to_string());

                let (state, color) = recent_state(recent, theme);
                let when = ago(now.saturating_sub(recent.updated));
                let right = format!("{when:>8}  ");
                // States share one column so the dots line up.
                let state = format!("{state:<11}");
                let right_width = right.chars().count() + 2 + state.chars().count();
                let room = (sessions_inner.width as usize)
                    .saturating_sub(2 + provider.len() + 2 + right_width + 1);
                // The project keeps its tail visible; a title is cut at its end.
                let project = match &recent.title {
                    Some(title) => {
                        let project = short_path(&project, (room as u16).min(24));
                        let label = format!("{project} · {title}");
                        cut_end(&label, room)
                    }
                    None => short_path(&project, room as u16),
                };
                let gap = room.saturating_sub(Span::raw(project.as_str()).width()) + 1;
                item(
                    SESSION_FOCUS + i,
                    vec![
                        Span::styled(provider, dim),
                        Span::raw("  "),
                        Span::raw(project),
                        Span::raw(" ".repeat(gap)),
                        Span::styled(right, dim),
                        Span::styled("● ", Style::new().fg(color)),
                        Span::styled(state, Style::new().fg(color)),
                    ],
                )
            })
            .collect()
    };
    Paragraph::new(session_lines).render(sessions_inner, &mut buf);
    buf
}
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    view: View<'_>,
    controls: &Controls,
    versions: &crate::clients::Versions,
) {
    let View {
        config,
        session,
        mode,
        message,
        quit,
        literal,
        copy_mode,
        theme,
        inspector,
        observation,
        ..
    } = view;
    let area = frame.area();
    let show_history = inspector.show_history();
    let [_, terminal, status, hints, inspector_area] =
        panels(area, show_history, session.is_some());
    frame.render_widget(Block::default().style(Style::new().fg(theme.text)), area);
    let provider = config.launch.provider.unwrap_or_default();
    let header = format!(
        " Factory · {} · {}",
        provider.name(),
        config
            .launch
            .cwd
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| config.launch.cwd.display().to_string())
    );
    if let Some(session) = session {
        let block = theme.block(header, mode != Mode::Inspect);
        let inner = block.inner(terminal);
        if terminal.height > 0 {
            frame.render_widget(block, terminal);
            session.terminal.draw(
                frame,
                inner,
                mode == Mode::Insert
                    && session.state().active()
                    && session.terminal.screen().scrollback() == 0,
            );
            if !session.state().active() {
                let text = format!(
                    "{}\n{}\n{} {}",
                    state_label(session.state()),
                    session.diagnostic,
                    super::super::shortcuts::label(config.ui.menu_key),
                    texts::ENDED_NEXT
                );
                let note = Rect::new(
                    inner.x,
                    inner.bottom().saturating_sub(inner.height.min(4)),
                    inner.width,
                    inner.height.min(4),
                );
                frame.render_widget(Clear, note);
                frame.render_widget(
                    Paragraph::new(text)
                        .style(Style::new().fg(state_color(session.state(), theme)))
                        .wrap(Wrap { trim: false }),
                    note,
                );
            }
            if inspector.main_agent.is_some()
                && let Some(observation) = observation
            {
                render_agent_progress(frame, terminal, inspector, observation, theme);
            }
        }
    } else {
        let work = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2));
        let provider_index = provider.index();
        let home = home_buffer(
            work.width,
            config,
            provider,
            &versions[provider_index],
            controls.startup_focus,
            &controls.recent,
            theme,
        );
        let offset = startup_offset(
            area.as_size(),
            controls.startup_focus,
            controls.recent.len(),
        ) as u16;
        home_layout(work.width, controls.recent.len()).blit(
            &home,
            frame.buffer_mut(),
            work,
            offset,
        );
    }
    if show_history {
        render_inspector(
            frame,
            inspector_area,
            inspector,
            observation,
            theme,
            mode == Mode::Inspect,
        );
    }
    // Visible mouse target is stable even when the detail takes the whole screen.
    if area.width >= 13 && area.height > 0 {
        frame.render_widget(
            Paragraph::new(format!(
                "[{} {}]",
                super::super::shortcuts::label(config.ui.menu_key),
                texts::MENU_BUTTON
            ))
            .style(Style::new().fg(theme.blue).add_modifier(Modifier::BOLD)),
            Rect::new(area.right() - 13, area.y, 13, 1),
        );
    }
    let focus = if copy_mode {
        texts::FOCUS_SELECTION
    } else if inspector.main_agent.is_some() {
        texts::FOCUS_RECORDED
    } else if mode == Mode::Insert {
        texts::FOCUS_TYPING
    } else if mode == Mode::Scrollback {
        texts::FOCUS_HISTORY
    } else {
        texts::FOCUS_CONTROLS
    };
    let (label, accent) = footer::mode(mode, copy_mode, inspector.main_agent.is_some(), theme);
    footer::draw(
        frame,
        status,
        footer::Footer {
            config,
            label,
            accent,
            state: session.map(Session::state),
            attention: session.map(|s| s.observation.snapshot().attention.rollup()),
            context: focus,
            message: if !message.is_empty() {
                message
            } else if copy_mode || inspector.main_agent.is_some() || mode == Mode::Scrollback {
                focus
            } else {
                ""
            },
        },
        theme,
    );
    let actions = if copy_mode {
        texts::COPY_HINT.to_owned()
    } else if literal {
        texts::LITERAL_HINT.into()
    } else {
        texts::fill(
            texts::WORKSPACE_HINTS,
            &[
                ("help", &super::super::shortcuts::label(config.ui.help_key)),
                ("menu", &super::super::shortcuts::label(config.ui.menu_key)),
            ],
        )
    };
    frame.render_widget(
        Paragraph::new(actions).style(Style::new().fg(theme.blue)),
        hints,
    );
    if quit {
        let rect = modal(area, 70, if controls.stop_only { 10 } else { 11 });
        frame.render_widget(Clear, rect);
        let title = if controls.stop_only {
            texts::CONFIRM_END
        } else if controls.workflow_jobs > 0 {
            texts::CONFIRM_EXIT_JOBS
        } else {
            texts::CONFIRM_EXIT
        };
        let jobs = if controls.workflow_jobs > 0 && !controls.stop_only {
            texts::fill(
                texts::CONFIRM_JOBS,
                &[("n", &controls.workflow_jobs.to_string())],
            )
        } else {
            String::new()
        };
        let on = Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD);
        let off = Style::new().fg(theme.blue);
        let (keep, end) = if controls.confirm_end {
            (off, on)
        } else {
            (on, off)
        };
        let text = ratatui::text::Text::from(vec![
            Line::from(title),
            Line::raw(""),
            Line::from(texts::CONFIRM_STOP_NOTE),
            Line::from(jobs),
            Line::from(vec![
                Span::styled(
                    format!(
                        " {} {} ",
                        if controls.confirm_end { " " } else { "❯" },
                        texts::CONFIRM_CONTINUE
                    ),
                    keep,
                ),
                Span::raw("    "),
                Span::styled(
                    format!(
                        " {} {} ",
                        if controls.confirm_end { "❯" } else { " " },
                        texts::CONFIRM_END_SESSION
                    ),
                    end,
                ),
            ]),
            Line::raw(""),
            Line::from(texts::CONFIRM_KEYS),
            Line::from(if controls.stop_only {
                ""
            } else {
                texts::CONFIRM_DETACH_KEY
            }),
        ]);
        frame.render_widget(
            Paragraph::new(text)
                .block(theme.block(texts::CONFIRM_TITLE, true))
                .wrap(Wrap { trim: false }),
            rect,
        );
    }
}
fn modal(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}
pub(crate) fn startup_item_at(
    size: ratatui::layout::Size,
    column: u16,
    row: u16,
    focus: usize,
    sessions: usize,
) -> Option<usize> {
    if startup_too_small(size) || column >= size.width || row >= size.height.saturating_sub(2) {
        return None;
    }
    let vy = row + startup_offset(size, focus, sessions) as u16;
    startup_targets(size.width, sessions)
        .into_iter()
        .find(|(_, r)| column >= r.x && column < r.right() && vy == r.y)
        .map(|(id, _)| id)
}
pub(crate) fn menu_item_at(
    size: ratatui::layout::Size,
    column: u16,
    row: u16,
    offset: usize,
    query: &str,
) -> Option<usize> {
    let rect = modal(Rect::new(0, 0, size.width, size.height), 76, 17);
    let index = row.checked_sub(rect.y + 1)? as usize + offset;
    if column > rect.x
        && column < rect.right().saturating_sub(1)
        && row < rect.bottom().saturating_sub(4)
    {
        super::super::ux::menu_matches(query).get(index).copied()
    } else {
        None
    }
}
pub(crate) fn controls(
    frame: &mut Frame<'_>,
    controls: &mut Controls,
    config: &Config,
    session: Option<&Session>,
    theme: &Theme,
    help: bool,
    form_insert: bool,
) -> Option<Rect> {
    let area = frame.area();
    let mut text_area = None;
    if let Some(selected) = controls.menu {
        let rect = modal(area, 76, 17);
        frame.render_widget(Clear, rect);
        let matches = super::super::ux::menu_matches(&controls.menu_query);
        let block = theme.block(" Factory menu ", true);
        let inner = block.inner(rect);
        text_area = Some(inner);
        frame.render_widget(block, rect);
        let list_area = Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(3),
        );
        let items = matches
            .iter()
            .map(|&index| {
                let entry = MENU[index];
                let shortcut = super::super::guidance::shortcut(index, config);
                let marker = if index == selected { "❯" } else { " " };
                let gap = (list_area.width as usize)
                    .saturating_sub(3 + entry.title.chars().count() + shortcut.chars().count())
                    .max(1);
                ListItem::new(format!(
                    "{marker} {}{}{}",
                    entry.title,
                    " ".repeat(gap),
                    shortcut
                ))
                .style(if index == selected {
                    Style::new()
                        .fg(theme.blue)
                        .bg(theme.surface)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(theme.text)
                })
            })
            .collect::<Vec<_>>();
        let mut state = ratatui::widgets::ListState::default()
            .with_selected(matches.iter().position(|i| *i == selected));
        *state.offset_mut() = controls.menu_scroll;
        frame.render_stateful_widget(List::new(items), list_area, &mut state);
        if inner.height >= 3 {
            frame.render_widget(
                Paragraph::new("─".repeat(inner.width as usize))
                    .style(Style::new().fg(theme.subtle)),
                Rect::new(inner.x, inner.bottom() - 3, inner.width, 1),
            );
            let reason = super::super::actions::reason(
                selected,
                session.is_some(),
                session.is_some_and(|s| s.state().active()),
                session.is_some_and(|s| s.resumable_id().is_some()),
                controls.detail_available,
            );
            let description = if matches.is_empty() {
                texts::MENU_NO_MATCH
            } else {
                reason.unwrap_or(MENU[selected].description)
            };
            frame.render_widget(
                Paragraph::new(description).style(Style::new().fg(if reason.is_some() {
                    theme.yellow
                } else {
                    theme.subtle
                })),
                Rect::new(inner.x, inner.bottom() - 2, inner.width, 1),
            );
            let footer = super::super::ux::menu_footer(
                controls,
                config,
                inner.width,
                !matches.is_empty() && reason.is_none(),
            );
            frame.render_widget(
                Paragraph::new(footer).style(Style::new().fg(theme.blue)),
                Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
            );
        }
        controls.menu_scroll = state.offset();
    }
    let form_area = crate::features::session_setup::render_forms(
        frame,
        config,
        &controls.setup,
        session.is_some(),
        theme,
        help,
        form_insert,
    );
    text_area = form_area.or(text_area);
    if help {
        text_area = Some(super::super::guidance::draw_help(
            frame,
            &mut controls.help_state,
            &mut controls.help_scroll,
            config,
            theme,
        ));
    }
    text_area
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_agent_uses_main_area_while_history_is_preserved_for_return() {
        let area = Rect::new(0, 0, 80, 24);
        let mut inspector = Inspector {
            open: true,
            main_agent: Some("agent:child".into()),
            ..Inspector::default()
        };
        let layout = panels(area, inspector.show_history(), true);
        assert_eq!(layout[1], Rect::new(0, 0, 80, 22));
        assert_eq!(layout[4], Rect::default());
        assert!(inspector.open);
        inspector.main_agent = None;
        assert_eq!(
            panels(area, inspector.show_history(), true)[4],
            Rect::new(0, 0, 80, 22)
        );
    }
    #[test]
    fn narrow_detail_is_full_screen_without_destroying_hidden_pty_geometry() {
        let area = Rect::new(0, 0, 80, 24);
        let layout = panels(area, true, true);
        assert_eq!(layout[0], Rect::default());
        assert_eq!(layout[1].width, 0);
        assert_eq!(layout[4].width, 80);
        assert_eq!(layout[4].height, 22);
        assert_eq!(super::super::dimensions_for(area, true, true), (20, 78));
        let wide = panels(Rect::new(0, 0, 120, 40), true, true);
        assert_eq!(wide[1].width, 120);
        assert!(wide[4].height >= 14);
        assert!(wide[1].height >= 8);
    }
}

#[cfg(test)]
mod form_ui_regressions {
    use super::*;
    fn text(terminal: &ratatui::Terminal<ratatui::backend::TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    }
    #[test]
    fn startup_hit_targets_follow_the_visible_focus_at_full_and_compact_sizes() {
        let config = Config::parse(Vec::<std::ffi::OsString>::new()).unwrap();
        let theme = Theme::load();
        for (width, height) in [(100, 24), (60, 12), (40, 8)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            let recent = vec![
                Recent::sample("a", "/work/fleetui", true, false),
                Recent::sample(
                    "b",
                    "/work/a-very-long-project-name-that-must-be-shortened",
                    false,
                    true,
                ),
                Recent::sample("c", "/work/pde", false, false),
                {
                    let mut saved = Recent::sample("d", "/work/keys", false, false);
                    saved.title = Some("Generate an SSH key for Git".into());
                    saved.external = true;
                    saved
                },
            ];
            for focus in super::super::super::ux::startup_order(recent.len()) {
                let mut state = Controls::default();
                state.startup_focus = focus;
                state.recent = recent.clone();
                let mut inspector = Inspector::default();
                terminal
                    .draw(|f| {
                        draw(
                            f,
                            View {
                                config: &config,
                                session: None,
                                mode: Mode::Overview,
                                message: "",
                                compatibility: "",
                                quit: false,
                                help: false,
                                literal: false,
                                copy_mode: false,
                                theme: &theme,
                                inspector: &mut inspector,
                                observation: None,
                            },
                            &state,
                            &[Ok("available".into()), Ok("available".into())],
                        )
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let (column, row) = (0..height)
                    .flat_map(|row| (0..width).map(move |column| (column, row)))
                    .find(|&pos| buffer.cell(pos).is_some_and(|c| c.symbol() == "❯"))
                    .expect("focused row must be visible");
                assert_eq!(
                    startup_item_at(
                        ratatui::layout::Size::new(width, height),
                        column + 1,
                        row,
                        focus,
                        recent.len()
                    ),
                    Some(focus)
                );
                let output = text(&terminal);
                assert!(!output.contains("authentication not verified"));
                assert!(!output.contains("Account required"));
                assert!(!output.contains("Project files:"));
                assert!(!output.contains("Model:"));
                if height >= 24 {
                    assert!(output.contains("Check CLI availability"));
                    assert!(output.contains("Change folders"));
                    assert!(output.contains("Provider"));
                    assert!(output.contains("Mode"));
                    assert!(output.contains("Start assistant"));
                    assert!(output.contains("Session settings"));
                    assert!(output.contains("Recent sessions"));
                    assert!(output.contains("Interrupted"));
                    assert!(output.contains("keys · Generate an SSH key"), "{output}");
                    assert!(output.contains("Saved"));
                    assert!(output.contains("2h ago"));
                }
            }
        }
    }
}
