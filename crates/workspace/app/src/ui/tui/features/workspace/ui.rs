pub fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut WorkspaceState,
    theme: &Theme,
) -> Rect {
    // Two columns when wide; one stacked column (focused card enlarged) when narrow.
    let focus_index = match state.focus {
        FocusPane::Projects => 0,
        FocusPane::GlobalSessions => 1,
        FocusPane::Workspaces => 2,
        FocusPane::ProjectSessions => 3,
    };
    let [projects, global_sessions, workspaces, project_sessions] =
        panels::Flow::new([vec![70, 30], vec![70, 30]])
            .wide_from(100)
            .layout(area, Some(focus_index))[..]
    else {
        return Rect::default();
    };

    let focused = match state.focus {
        FocusPane::Projects => projects,
        FocusPane::GlobalSessions => global_sessions,
        FocusPane::Workspaces => workspaces,
        FocusPane::ProjectSessions => project_sessions,
    };
    let item_height = if matches!(state.focus, FocusPane::Projects | FocusPane::Workspaces) { 2 } else { 1 };
    state.page_rows = (focused.height.saturating_sub(2) as usize / item_height).max(1);

    render_projects(frame, projects, state, theme);
    render_global_sessions(frame, global_sessions, state, theme);
    render_workspaces(frame, workspaces, state, theme);
    render_project_sessions(frame, project_sessions, state, theme);
    ratatui::widgets::Block::bordered().inner(focused)
}

/// Cells left for row text inside a frame, after the borders and the cursor marker.
fn row_width(area: Rect) -> usize {
    usize::from(area.width).saturating_sub(4)
}

/// A list in a pane frame; the cursor row looks different when the pane is not focused.
fn pane_list(
    items: Vec<ListItem<'static>>,
    title: &str,
    focused: bool,
    width: u16,
    theme: &Theme,
) -> List<'static> {
    List::new(items)
        .block(panels::frame(title, focused, width, theme))
        .highlight_style(theme.cursor(focused))
        .highlight_symbol(theme.marker(focused))
}

fn render_projects(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut WorkspaceState,
    theme: &Theme,
) {
    let width = row_width(area);
    let items = state
        .projects
        .iter()
        .map(|project| project_item(project, width, theme))
        .collect::<Vec<_>>();
    let focused = state.focus == FocusPane::Projects;
    let list = pane_list(items, "[1] Global / Projects", focused, area.width, theme);
    frame.render_stateful_widget(list, area, &mut state.project_list);
}

fn render_workspaces(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut WorkspaceState,
    theme: &Theme,
) {
    // The title names the pane; branch, layout and path live in the rows and in Details.
    let title = match &state.detail {
        Some(detail) => format!("[3] Selected / Workspaces · {}", detail.project.name),
        None => "[3] Selected / Workspaces".into(),
    };
    let focused = state.focus == FocusPane::Workspaces;
    if state.workspace_rows().is_empty()
        && let Some(status) = state.detail_status(theme)
    {
        frame.render_widget(
            Paragraph::new(status)
                .block(panels::frame(&title, focused, area.width, theme))
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let width = row_width(area);
    let rows = state
        .workspace_rows()
        .iter()
        .map(|row| workspace_item(row, width, theme))
        .collect::<Vec<_>>();
    let list = pane_list(rows, &title, focused, area.width, theme);
    frame.render_stateful_widget(list, area, &mut state.workspace_list);
}

fn render_global_sessions(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut WorkspaceState,
    theme: &Theme,
) {
    render_session_panel(
        frame,
        area,
        "[2] Global / Sessions",
        state.focus == FocusPane::GlobalSessions,
        &state.global_sessions,
        &mut state.global_session_list,
        Line::from("No active global tmux/zellij sessions."),
        theme,
    );
}

fn render_project_sessions(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut WorkspaceState,
    theme: &Theme,
) {
    let title = state
        .selected_project()
        .map(|project| format!("[4] Selected / Sessions for {}", project.slug))
        .unwrap_or_else(|| "[4] Selected / Sessions".into());
    let empty = state
        .detail_status(theme)
        .unwrap_or_else(|| Line::from("No active tmux/zellij sessions for selected project."));
    render_session_panel(
        frame,
        area,
        &title,
        state.focus == FocusPane::ProjectSessions,
        &state.project_sessions,
        &mut state.project_session_list,
        empty,
        theme,
    );
}

// Keeping the rendering inputs explicit makes the two call sites easier to compare.
#[allow(clippy::too_many_arguments)]
fn render_session_panel(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    title: &str,
    focused: bool,
    sessions: &[SessionRow],
    list_state: &mut ListState,
    empty: Line<'static>,
    theme: &Theme,
) {
    if sessions.is_empty() {
        let empty = Paragraph::new(empty)
            .block(panels::frame(title, focused, area.width, theme))
            .wrap(Wrap { trim: true });
        frame.render_widget(empty, area);
        return;
    }

    let width = row_width(area);
    let rows = sessions
        .iter()
        .map(|session| session_item(session, width, theme))
        .collect::<Vec<_>>();
    let list = pane_list(rows, title, focused, area.width, theme);
    frame.render_stateful_widget(list, area, list_state);
}

fn project_item(project: &Project, width: usize, theme: &Theme) -> ListItem<'static> {
    let branch = project.base_branch.as_deref().unwrap_or("-");
    let layout = project.layout_variant.as_deref().unwrap_or("-");
    ListItem::new(vec![
        Line::from(vec![
            Span::styled(project.name.clone(), theme.title()),
            Span::raw(format!(" ({})", project.slug)),
        ]),
        Line::from(fit(
            &format!(
                "    branch: {branch}  layout: {layout}  path: {}",
                home_path(&project.path)
            ),
            width,
        )),
    ])
}

fn workspace_item(row: &WorkspaceRow, width: usize, theme: &Theme) -> ListItem<'static> {
    let marker = if row.kind == "main" {
        "main"
    } else {
        "worktree"
    };
    let sessions = [
        row.tmux_active.then_some("tmux"),
        row.zellij_active.then_some("zellij"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(",");
    let sessions = if sessions.is_empty() {
        "-".into()
    } else {
        sessions
    };

    ListItem::new(vec![
        Line::from(vec![
            Span::styled(row.label.clone(), theme.title()),
            Span::styled(format!("  [{marker}]"), theme.kind()),
            Span::raw(format!("  sessions: {sessions}")),
        ]),
        Line::from(fit(&format!("    {}", home_path(&row.path)), width)),
    ])
}

fn backend_name(backend: SessionBackend) -> &'static str {
    match backend {
        SessionBackend::Tmux => "tmux",
        SessionBackend::Zellij => "zellij",
    }
}

/// `tmux  label`, plus the session name only when the label does not already say it.
fn session_item(row: &SessionRow, width: usize, theme: &Theme) -> ListItem<'static> {
    let backend = backend_name(row.backend);
    let mut spans = vec![
        Span::styled(backend, theme.runner_backend()),
        Span::raw(format!("  {}", row.label)),
    ];
    if row.label != row.session {
        spans.push(Span::styled(format!("  {}", row.session), theme.muted()));
    }
    let mut line = Line::from(spans);
    if line.width() > width {
        line = Line::from(fit(&line.to_string(), width));
    }
    ListItem::new(line)
}
