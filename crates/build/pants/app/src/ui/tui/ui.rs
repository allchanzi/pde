use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};
use tuikit::{Role, Status, Theme};

use crate::ui::tui::{
    app::{App, OutputView},
    entities::Panel,
    features::target::ui as target_ui,
    shared::ui::{cursor, fit_left, spinner, status_span},
};

fn style(role: Role) -> Style {
    Theme::get().style(role)
}

fn heading() -> Style {
    style(Role::Text).add_modifier(Modifier::BOLD)
}

struct UiLayout {
    version_area: Rect,
    active_area: Rect,
    file_tree_area: Rect,
    runners_area: Rect,
    mode_area: Rect,
}

/// Two columns when wide, one stacked column (focused panel enlarged) when narrow.
fn main_layout(area: Rect, active: Panel) -> UiLayout {
    let focus = match active {
        Panel::Version => 0,
        Panel::Mode => 1,
        Panel::FileExplorer => 2,
        Panel::Main => 3,
        Panel::Runs => 4,
    };
    let rects = panels::Flow::new([vec![22, 18, 60], vec![60, 40]])
        .wide_from(100)
        // Narrow terminals give the focused panel most of the rows.
        .focus_boost(4)
        .layout(area, Some(focus));
    UiLayout {
        version_area: rects[0],
        mode_area: rects[1],
        file_tree_area: rects[2],
        active_area: rects[3],
        runners_area: rects[4],
    }
}

pub fn render(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ui_layout = main_layout(area, app.state.active_panel);
    let focused = match app.state.active_panel {
        Panel::Version => ui_layout.version_area,
        Panel::Mode => ui_layout.mode_area,
        Panel::FileExplorer => ui_layout.file_tree_area,
        Panel::Main => ui_layout.active_area,
        Panel::Runs => ui_layout.runners_area,
    };
    app.text_area.set(Block::bordered().inner(focused));

    let version = app.state.version_panel.clone();
    let (version_max, version_rows) = version.scroll_range(ui_layout.version_area);
    app.version_max.set(version_max);
    if app.state.active_panel == Panel::Version {
        app.panel_rows.set(version_rows);
    }
    frame.render_widget(version, ui_layout.version_area);
    if app.state.active_panel == Panel::FileExplorer {
        app.panel_rows
            .set(ui_layout.file_tree_area.height.saturating_sub(2) as usize);
    }
    render_placeholder_panel(frame, ui_layout.mode_area, Panel::Mode, app);
    target_ui::render(
        frame,
        ui_layout.file_tree_area,
        &app.state.target_panel,
        app.state.active_panel == Panel::FileExplorer,
        app.loading().then(|| app.tick()),
    );
    render_target_detail(frame, ui_layout.active_area, app);
    render_placeholder_panel(frame, ui_layout.runners_area, Panel::Runs, app);
}

fn render_target_detail(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let focused = app.state.active_panel == Panel::Main;
    if focused {
        app.panel_rows.set(area.height.saturating_sub(2) as usize);
    }
    let title = format!("[{}] {}", Panel::Main.shortcut(), Panel::Main.title());
    let block = panels::frame(&title, focused, area.width, Theme::get());
    // Specs are cut on the left so the file name stays; "T " takes two cells.
    let room = usize::from(area.width.saturating_sub(4));
    let content = app
        .state
        .target_panel
        .current_row()
        .map(|row| {
            let targets = app.state.target_panel.scoped_targets();
            let tests = app.state.target_panel.scoped_tests();
            let mut lines = vec![
                Line::from(Span::styled(
                    if row.spec.is_some() {
                        "File / target"
                    } else {
                        "Directory"
                    },
                    heading(),
                )),
                Line::from(row.path.clone()),
                Line::from(""),
            ];
            if let Some(spec) = &row.spec
                && let Some(target) = app
                    .state
                    .target_panel
                    .items
                    .iter()
                    .find(|target| target.spec == *spec)
            {
                lines.extend([
                    Line::from(vec![
                        Span::styled("Status: ", heading()),
                        cache_span(target.cache_state),
                    ]),
                    Line::from(vec![
                        Span::styled("Run: ", heading()),
                        run_state_span(target.run_state),
                    ]),
                    Line::from(""),
                ]);
            }
            lines.push(Line::from(Span::styled(
                format!("Tests under selection ({})", tests.len()),
                heading(),
            )));
            if tests.is_empty() {
                lines.push(Line::from(Span::styled("none", style(Role::Muted))));
            } else {
                lines.extend(tests.into_iter().map(|test| {
                    Line::from(vec![
                        Span::styled("T ", style(Role::Primary)),
                        Span::raw(fit_left(&test.spec, room)),
                    ])
                }));
            }
            lines.extend([
                Line::from(""),
                Line::from(Span::styled(
                    if app.affected_loading {
                        String::from("Affected tests (loading…)")
                    } else {
                        format!("Affected tests ({})", app.affected_tests.len())
                    },
                    heading(),
                )),
            ]);
            if let Some(scope) = &app.affected_scope {
                lines.push(Line::from(Span::styled(
                    format!("scope: {scope}"),
                    style(Role::Muted),
                )));
            }
            if !app.affected_loading {
                if app.affected_tests.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "press [a] to find them",
                        style(Role::Muted),
                    )));
                } else {
                    lines.extend(app.affected_tests.iter().map(|test| {
                        Line::from(vec![
                            Span::styled("A ", style(Role::Warning)),
                            Span::raw(fit_left(&test.spec, room)),
                        ])
                    }));
                }
            }
            lines.extend([
                Line::from(""),
                Line::from(Span::styled(
                    format!("Targets for selection ({})", targets.len()),
                    heading(),
                )),
            ]);
            if targets.is_empty() {
                lines.push(Line::from(Span::styled("none", style(Role::Muted))));
            } else {
                lines.extend(targets.into_iter().map(|target| {
                    Line::from(vec![
                        Span::styled(
                            if target.is_test { "T " } else { "• " },
                            style(Role::Primary),
                        ),
                        Span::raw(fit_left(&target.spec, room)),
                    ])
                }));
            }
            lines.extend([
                Line::from(""),
                Line::from(Span::styled("Actions", heading())),
                Line::from("[r]un tests • find [a]ffected • [T] run affected"),
            ]);
            lines
        })
        .unwrap_or_else(|| {
            if app.loading() {
                vec![Line::from(Span::styled(
                    format!("{} Loading targets…", spinner(app.tick())),
                    style(Role::Accent),
                ))]
            } else {
                vec![
                    Line::from(Span::styled("No target selected", style(Role::Warning))),
                    Line::from(""),
                    Line::from("Load Pants targets to inspect details here."),
                ]
            }
        });

    let paragraph = Paragraph::new(content).wrap(Wrap { trim: false });
    let max = paragraph
        .line_count(area.width.saturating_sub(2))
        .saturating_sub(area.height.saturating_sub(2) as usize);
    app.detail_max.set(max);
    let scroll = usize::from(app.detail_scroll).min(max) as u16;
    frame.render_widget(paragraph.block(block).scroll((scroll, 0)), area);
}

fn render_placeholder_panel(frame: &mut Frame<'_>, area: Rect, panel: Panel, app: &App) {
    let focused = app.state.active_panel == panel;
    if focused {
        app.panel_rows.set(area.height.saturating_sub(2) as usize);
    }
    let title = format!("[{}] {}", panel.shortcut(), panel.title());
    let block = panels::frame(&title, focused, area.width, Theme::get());
    let rows = area.height.saturating_sub(2) as usize;
    // trim: false keeps the gutter of rows that are not the cursor.
    let widget = if panel == Panel::Runs {
        Paragraph::new(runs_panel_lines(app, rows, focused))
            .block(block)
            .wrap(Wrap { trim: false })
    } else if panel == Panel::Mode {
        Paragraph::new(goal_panel_lines(app, rows, focused))
            .block(block)
            .wrap(Wrap { trim: false })
    } else {
        Paragraph::new("").block(block)
    };
    frame.render_widget(widget, area);
}

fn goal_panel_lines(app: &App, height: usize, focused: bool) -> Vec<Line<'static>> {
    use crate::ui::tui::features::goal::model::GoalKind;

    if app.loading() {
        return vec![Line::from(Span::styled(
            format!("{} Loading goals…", spinner(app.tick())),
            style(Role::Accent),
        ))];
    }
    if app.goals().is_empty() {
        return vec![Line::from(Span::styled(
            "No Pants goals discovered",
            style(Role::Warning),
        ))];
    }

    let visible_goals = height.saturating_sub(2).max(1);
    let start = app.goal_selected.saturating_sub(visible_goals / 2);
    let mut lines = app
        .goals()
        .iter()
        .enumerate()
        .skip(start)
        .take(visible_goals)
        .map(|(index, goal)| {
            let kind = GoalKind::for_name(&goal.name);
            let line = Line::from(vec![
                Span::styled(goal.name.clone(), heading()),
                Span::styled(format!(" [{}]", kind.label()), style(Role::Muted)),
            ]);
            with_cursor(line, index == app.goal_selected, focused)
        })
        .collect::<Vec<_>>();
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "[j/k] select • [Enter] run",
        style(Role::Muted),
    )));
    lines
}

const RUN_PREVIEW_LINES: usize = 8;

/// The kit cursor: gutter marker plus row style, which differ when the pane is idle.
fn with_cursor(line: Line<'static>, selected: bool, focused: bool) -> Line<'static> {
    if !selected {
        let mut spans = vec![Span::raw("  ")];
        spans.extend(line.spans);
        return Line::from(spans);
    }
    let (row, marker) = cursor(focused);
    let mut spans = vec![Span::raw(marker)];
    spans.extend(line.spans);
    Line::from(spans).patch_style(row)
}

fn runs_panel_lines(app: &App, height: usize, focused: bool) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        format!(
            "Run history ({}) • [j/k] select • [Enter/o] output",
            app.run_history.len()
        ),
        style(Role::Accent),
    ))];
    let Some(selected) = app.selected_run_index() else {
        lines.push(Line::from(Span::styled("No runs yet", style(Role::Muted))));
        return lines;
    };

    // Newest first; keep the selection high enough for its preview to fit.
    let position = app.run_history.len() - 1 - selected;
    let rows = height.saturating_sub(1);
    let start = position.saturating_sub(rows.saturating_sub(RUN_PREVIEW_LINES + 1));
    for (index, run) in app.run_history.iter().enumerate().rev().skip(start) {
        let is_selected = index == selected;
        let line = Line::from(vec![
            run_badge(run.status),
            Span::raw(" "),
            Span::raw(run.spec.clone()),
        ]);
        lines.push(with_cursor(line, is_selected, focused));
        if is_selected {
            // The end of the output is where a failure is reported.
            let output = run.output.lines().collect::<Vec<_>>();
            let tail = output.len().saturating_sub(RUN_PREVIEW_LINES);
            lines.extend(
                output[tail..].iter().map(|line| {
                    Line::from(Span::styled(format!("    {line}"), style(Role::Muted)))
                }),
            );
        }
    }
    lines
}

/// `◐ running`, `✓ passed`, `✗ failed`: glyph and word, failure in the danger role.
fn run_badge(status: crate::ui::tui::features::run::model::RunStatus) -> Span<'static> {
    use crate::ui::tui::features::run::model::RunStatus;

    match status {
        RunStatus::Running => status_span(Status::Loading, "running"),
        RunStatus::Passed => status_span(Status::Done, "passed"),
        RunStatus::Failed => status_span(Status::Error, "failed"),
    }
}

fn cache_span(state: crate::ui::tui::features::target::model::TargetCacheState) -> Span<'static> {
    use crate::ui::tui::features::target::model::TargetCacheState;

    match state {
        TargetCacheState::Unknown => Span::styled("unknown", style(Role::Muted)),
        TargetCacheState::CachedSuccess => status_span(Status::Done, "passed (cached)"),
        TargetCacheState::CachedFailure => status_span(Status::Error, "failed (cached)"),
        TargetCacheState::NeedsRun => status_span(Status::Idle, "not run"),
    }
}

fn run_state_span(state: crate::ui::tui::features::target::model::TargetRunState) -> Span<'static> {
    use crate::ui::tui::features::target::model::TargetRunState;

    match state {
        TargetRunState::Idle => Span::styled("idle", style(Role::Muted)),
        TargetRunState::Running => status_span(Status::Loading, "running"),
    }
}

fn wrap_output(output: &str, width: usize) -> Vec<String> {
    let mut wrapped = Vec::new();
    for line in output.lines() {
        let characters = line.chars().collect::<Vec<_>>();
        if characters.is_empty() {
            wrapped.push(String::new());
        }
        wrapped.extend(
            characters
                .chunks(width.max(1))
                .map(|chunk| chunk.iter().collect::<String>()),
        );
    }
    wrapped
}

pub fn render_output(frame: &mut Frame<'_>, area: Rect, app: &App, view: &OutputView) {
    use crate::ui::tui::features::run::model::RunStatus;

    let Some(run) = app.run_history.get(view.run) else {
        return;
    };
    let badge = run_badge(run.status).content;
    let block = panels::frame(
        &format!("{badge} · {}", run.spec),
        true,
        area.width,
        Theme::get(),
    );
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let [body, hint] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
    app.text_area.set(body);

    let lines = wrap_output(&run.output, body.width as usize);
    let height = body.height as usize;
    let max_scroll = lines.len().saturating_sub(height);
    view.max_scroll.set(max_scroll);
    view.page.set(height.max(1));
    let scroll = view.scroll.min(max_scroll);
    let content = if lines.is_empty() {
        vec![Line::from(Span::styled(
            if run.status == RunStatus::Running {
                "Still running, no output yet."
            } else {
                "No output was captured."
            },
            style(Role::Muted),
        ))]
    } else {
        lines
            .iter()
            .skip(scroll)
            .take(height)
            .map(|line| Line::from(line.clone()))
            .collect()
    };
    frame.render_widget(Paragraph::new(content), body);
    frame.render_widget(
        Paragraph::new(format!(
            "[j/k] scroll • [gg/G] ends • [Esc] close • {}/{}",
            (scroll + height).min(lines.len()),
            lines.len()
        ))
        .style(style(Role::Muted)),
        hint,
    );
}

pub fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let [_, vertical, _] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .areas(area);

    let [_, horizontal, _] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .areas(vertical);

    horizontal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_output_lines_wrap_and_blank_lines_survive() {
        assert_eq!(wrap_output("abcde\n\nf", 2), ["ab", "cd", "e", "", "f"]);
        assert_eq!(wrap_output("ab", 0), ["a", "b"]);
    }
}
