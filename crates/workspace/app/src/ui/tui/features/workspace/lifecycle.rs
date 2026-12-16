impl WorkspaceState {
    pub fn load(root: PathBuf) -> Result<Self> {
        let projects = load_projects()?;
        let loader = BackgroundLoader::start(root.clone())?;
        let mut state = Self {
            root,
            projects,
            detail: None,
            global_sessions: vec![],
            project_sessions: vec![],
            focus: FocusPane::Projects,
            project_list: ListState::default(),
            workspace_list: ListState::default(),
            global_session_list: ListState::default(),
            project_session_list: ListState::default(),
            nav: NavKeys::default(),
            search_input: None,
            search_query: String::new(),
            page_rows: 1,
            loader,
            detail_cache: HashMap::new(),
            generation: 0,
            detail_loading: false,
            detail_error: None,
        };
        selection::select_first_when_present(&mut state.project_list, state.projects.len());
        selection::select_first_when_present(
            &mut state.global_session_list,
            state.global_sessions.len(),
        );
        state.refresh_detail(true);
        Ok(state)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn active_help_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let heading = |text: String| Line::from(Span::styled(text, theme.help_title()));
        let mut lines = vec![heading(format!("{} keys", self.focus_title()))];
        lines.extend(help_lines(self.pane_keys(), theme));
        lines.push(Line::default());
        lines.push(heading("Everywhere".into()));
        lines.extend(help_lines(GLOBAL_KEYS, theme));
        lines
    }
}
