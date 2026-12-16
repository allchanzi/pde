impl WorkspaceState {
    pub fn refresh_from_external(&mut self) -> Result<()> {
        self.replace_projects(load_projects()?);
        Ok(())
    }

    fn replace_projects(&mut self, projects: Vec<Project>) {
        self.projects = projects;
        self.generation = self.generation.wrapping_add(1);
        self.detail_cache.clear();
        selection::clamp_selection(&mut self.project_list, self.projects.len());
        selection::clamp_selection(&mut self.global_session_list, self.global_sessions.len());
        self.refresh_detail(true);
    }

    fn refresh_all(&mut self) -> Result<Effect> {
        self.refresh_from_external()?;
        Ok(Effect::Message(
            "Reload requested for projects, workspaces and sessions".into(),
        ))
    }

    fn update_action(&self) -> Effect {
        Effect::ConfirmCommand {
            title: "Update PDE?".into(),
            target: "PDE, rtui and pantsui".into(),
            scope: "Leaves the TUI and reinstalls the binaries; it comes back when done".into(),
            command: update_command(),
        }
    }

    fn apply_detail(&mut self, detail: Option<ProjectInspect>) {
        self.detail = detail;
        let workspace_len = self.workspace_rows().len();
        selection::clamp_selection(&mut self.workspace_list, workspace_len);
        self.project_sessions = self
            .detail
            .as_ref()
            .map(active_project_sessions)
            .unwrap_or_default();
        selection::clamp_selection(&mut self.project_session_list, self.project_sessions.len());
    }

    fn add_action(&self) -> Effect {
        match self.focus {
            FocusPane::Projects => Effect::OpenCreateProject,
            FocusPane::Workspaces => self
                .selected_project()
                .map(|project| Effect::OpenWorktree { slug: project.slug.clone(), path: project.path.clone(), base: project.base_branch.clone(), new: true })
                .unwrap_or(Effect::None),
            FocusPane::GlobalSessions | FocusPane::ProjectSessions => {
                Effect::Message("Sessions: [Enter] attach • [d] kill session".into())
            }
        }
    }

    fn branches_action(&self) -> Effect {
        match self.focus {
            FocusPane::Projects | FocusPane::Workspaces => self
                .selected_project()
                .map(|project| Effect::OpenWorktree { slug: project.slug.clone(), path: project.path.clone(), base: project.base_branch.clone(), new: false })
                .unwrap_or(Effect::None),
            FocusPane::GlobalSessions | FocusPane::ProjectSessions => Effect::Message(
                "Branches: switch focus to Projects or Workspaces first".into(),
            ),
        }
    }

    fn delete_action(&self) -> Effect {
        match self.focus {
            FocusPane::Projects => self
                .selected_project()
                .map(|project| Effect::ConfirmCommand {
                    title: "Unregister project?".into(),
                    target: format!("{} ({})", project.slug, home_path(&project.path)),
                    scope: "Removes it from the PDE registry; files stay on disk".into(),
                    command: delete_project_command(&project.slug),
                })
                .unwrap_or(Effect::None),
            FocusPane::Workspaces => self
                .selected_workspace()
                .and_then(|row| row.branch.as_ref().map(|branch| (row, branch)))
                .map(|(row, branch)| Effect::ConfirmCommand {
                    title: "Delete worktree?".into(),
                    target: format!("{branch} ({})", home_path(&row.path)),
                    scope: "Removes the worktree folder; uncommitted changes are lost".into(),
                    command: delete_worktree_command(
                        self.selected_project()
                            .map(|project| project.slug.as_str())
                            .unwrap_or_default(),
                        branch,
                    ),
                })
                .unwrap_or_else(|| Effect::Message("Main workspace cannot be deleted".into())),
            FocusPane::GlobalSessions => self.kill_session_action(SessionPane::Global),
            FocusPane::ProjectSessions => self.kill_session_action(SessionPane::Project),
        }
    }

    fn open_action(&self) -> Effect {
        match self.focus {
            FocusPane::Projects => self
                .selected_project()
                .map(|project| open_project_command(&project.slug, None))
                .map(Effect::Suspend)
                .unwrap_or(Effect::None),
            FocusPane::Workspaces => self.open_workspace_action(),
            FocusPane::GlobalSessions => self.attach_session_action(SessionPane::Global),
            FocusPane::ProjectSessions => self.attach_session_action(SessionPane::Project),
        }
    }

    fn open_workspace_action(&self) -> Effect {
        self.selected_workspace()
            .and_then(|row| {
                self.selected_project()
                    .map(|project| open_project_command(&project.slug, row.branch.as_deref()))
            })
            .map(Effect::Suspend)
            .unwrap_or(Effect::None)
    }

    fn attach_session_action(&self, pane: SessionPane) -> Effect {
        self.selected_session(pane)
            .map(attach_session_command)
            .map(Effect::Suspend)
            .unwrap_or_else(|| Effect::Message("No active session selected".into()))
    }

    fn kill_session_action(&self, pane: SessionPane) -> Effect {
        self.selected_session(pane)
            .map(|session| Effect::ConfirmCommand {
                title: "Kill session?".into(),
                target: format!("{} {}", backend_name(session.backend), session.session),
                scope: "Stops every program running in it; unsaved work there is lost".into(),
                command: kill_session_command(session),
            })
            .unwrap_or_else(|| Effect::Message("No active session selected".into()))
    }

}
