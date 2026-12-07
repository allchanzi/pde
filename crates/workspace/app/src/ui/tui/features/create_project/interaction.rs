impl CreateProjectState {
    pub fn new() -> Self {
        let capabilities_enabled = default_capabilities_enabled();
        let mut state = Self {
            edit_slug: None,
            extra_capabilities: vec![],
            field: Field::Name,
            name: String::new(),
            path: default_path("project"),
            base_branch: "main".into(),
            multiplexers: available_multiplexers(),
            selected_multiplexer: 0,
            available_rtui: command_available("rtui"),
            available_pantsui: command_available("pantsui"),
            available_full_development: full_development_available(),
            enable_rtui: capabilities_enabled && command_available("rtui"),
            enable_pantsui: capabilities_enabled && command_available("pantsui"),
            selected_capability: CapabilityChoice::Rtui,
            layout: vec![LayoutTab {
                name: "terminal".into(),
                rows: vec![LayoutRow {
                    ratio: 1,
                    panes: vec![LayoutPane {
                        ratio: 1,
                        command: String::new(),
                    }],
                }],
                preset: None,
            }],
            selected_tab: 0,
            selected_row: 0,
            selected_pane: 0,
            pending_n: false,
            pending_delete: false,
            new_pane_picker: None,
            finder: None,
            layout_unknown: false,
            suggestion: None,
            branches: BranchCache::default(),
            layout_mode: LayoutEditMode::Navigate,
            confirm: ConfirmState::Editing,
            baseline: FormDraft::default(),
        };
        state.baseline = state.draft();
        state
    }

    fn draft(&self) -> FormDraft {
        FormDraft {
            name: self.name.clone(),
            path: self.path.clone(),
            base_branch: self.base_branch.clone(),
            selected_multiplexer: self.selected_multiplexer,
            enable_rtui: self.enable_rtui,
            enable_pantsui: self.enable_pantsui,
            layout: self.layout.clone(),
        }
    }

    fn in_text_field(&self) -> bool {
        matches!(self.field, Field::Name | Field::Path | Field::BaseBranch)
    }

    pub fn status_label(&self) -> &'static str {
        if self.confirm != ConfirmState::Editing {
            "CONFIRM"
        } else if self.new_pane_picker.as_ref()
            .map(|picker| &picker.search)
            .is_some_and(|search| search.input().is_some())
            || self.finder.as_ref().is_some_and(|finder| finder.searching())
        {
            "SEARCH"
        } else if self.finder.is_some() {
            "NORMAL"
        } else if self.in_text_field()
            || (self.field == Field::Layout && self.layout_mode == LayoutEditMode::EditCommand)
        {
            "INSERT"
        } else {
            "NORMAL"
        }
    }

    pub fn edit_slug(&self) -> Option<&str> {
        self.edit_slug.as_deref()
    }

    /// Esc: close at once; a changed form is kept for the next open instead of asking.
    fn close_keeping_changes(&mut self) -> Effect {
        if self.draft() == self.baseline {
            Effect::CloseCreateProject
        } else {
            Effect::ParkCreateProject
        }
    }

    fn request_close(&mut self) -> Effect {
        if self.draft() == self.baseline {
            return Effect::CloseCreateProject;
        }
        self.confirm = ConfirmState::ConfirmDiscard;
        Effect::None
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Result<Effect> {
        let effect = self.handle_form_key(key);
        self.refresh_suggestion();
        effect
    }

    fn handle_form_key(&mut self, key: KeyEvent) -> Result<Effect> {
        // Ctrl+F is the only control key the app forwards here; it must never act as a plain 'f'.
        if key.modifiers.contains(crossterm::event::KeyModifiers::CONTROL) {
            let ready = matches!(self.field, Field::Path | Field::BaseBranch)
                && self.confirm == ConfirmState::Editing
                && self.new_pane_picker.is_none()
                && self.finder.is_none();
            return Ok(if ready { self.open_finder() } else { Effect::None });
        }
        if self.confirm == ConfirmState::ConfirmCreate {
            return Ok(self.handle_confirm_key(key.code));
        }
        if self.confirm == ConfirmState::ConfirmDiscard {
            return Ok(match key.code {
                KeyCode::Char('y' | 'Y') => Effect::CloseCreateProject,
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                    self.confirm = ConfirmState::Editing;
                    Effect::None
                }
                _ => Effect::None,
            });
        }
        if self.new_pane_picker.is_some() {
            return Ok(self.handle_new_pane_picker_key(key.code));
        }
        if self.finder.is_some() {
            return Ok(self.handle_finder_key(key.code));
        }
        if self.field == Field::Layout && self.layout_mode == LayoutEditMode::EditCommand {
            return Ok(self.handle_layout_edit_key(key.code));
        }
        if self.pending_n {
            self.pending_n = false;
            return Ok(self.handle_pending_n(key.code));
        }
        if self.pending_delete {
            self.pending_delete = false;
            return Ok(self.handle_pending_delete(key.code));
        }

        Ok(match key.code {
            KeyCode::Right if self.suggestion.is_some() => {
                *self.finder_value_mut() = self.suggestion.take().unwrap_or_default();
                Effect::None
            }
            KeyCode::Left | KeyCode::Char('h') if self.field == Field::Multiplexer => {
                self.selected_multiplexer = self.selected_multiplexer.saturating_sub(1);
                Effect::None
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') if self.field == Field::Multiplexer => {
                if !self.multiplexers.is_empty() {
                    self.selected_multiplexer = (self.selected_multiplexer + 1) % self.multiplexers.len();
                }
                Effect::None
            }
            KeyCode::Char('?') if !self.in_text_field() => Effect::ToggleHelp,
            KeyCode::Esc => self.close_keeping_changes(),
            KeyCode::Char('q') if !self.in_text_field() => self.request_close(),
            KeyCode::Enter if self.field == Field::Layout => self.request_confirmation(),
            KeyCode::Enter | KeyCode::Tab => self.next_field(),
            KeyCode::BackTab => {
                self.previous_field();
                Effect::None
            }
            KeyCode::Backspace => {
                self.backspace();
                Effect::None
            }
            KeyCode::Char('h') | KeyCode::Left if self.field == Field::Capabilities => {
                self.selected_capability = CapabilityChoice::Rtui;
                Effect::None
            }
            KeyCode::Char('l') | KeyCode::Right if self.field == Field::Capabilities => {
                self.selected_capability = CapabilityChoice::Pantsui;
                Effect::None
            }
            KeyCode::Char('r') if self.field == Field::Capabilities => {
                self.toggle_capability(CapabilityChoice::Rtui);
                Effect::None
            }
            KeyCode::Char('p') if self.field == Field::Capabilities => {
                self.toggle_capability(CapabilityChoice::Pantsui);
                Effect::None
            }
            KeyCode::Char(' ') if self.field == Field::Capabilities => {
                self.toggle_selected_capability();
                Effect::None
            }
            KeyCode::Char('h') | KeyCode::Left if self.field == Field::Layout => {
                self.move_pane_left();
                Effect::None
            }
            KeyCode::Char('l') | KeyCode::Right if self.field == Field::Layout => {
                self.move_pane_right();
                Effect::None
            }
            KeyCode::Char('j') | KeyCode::Down if self.field == Field::Layout => {
                self.move_row_down();
                Effect::None
            }
            KeyCode::Char('k') | KeyCode::Up if self.field == Field::Layout => {
                self.move_row_up();
                Effect::None
            }
            KeyCode::Char('[') if self.field == Field::Layout => {
                self.previous_tab();
                Effect::None
            }
            KeyCode::Char(']') if self.field == Field::Layout => {
                self.next_tab();
                Effect::None
            }
            KeyCode::Char('+') if self.field == Field::Layout => {
                self.adjust_pane_ratio(1);
                Effect::None
            }
            KeyCode::Char('-') if self.field == Field::Layout => {
                self.adjust_pane_ratio(-1);
                Effect::None
            }
            KeyCode::Char('}') if self.field == Field::Layout => {
                self.adjust_row_ratio(1);
                Effect::None
            }
            KeyCode::Char('{') if self.field == Field::Layout => {
                self.adjust_row_ratio(-1);
                Effect::None
            }
            KeyCode::Char('i') if self.field == Field::Layout => {
                self.layout_mode = LayoutEditMode::EditCommand;
                Effect::Message(
                    "Edit pane command • type command • [Esc] finish".into(),
                )
            }
            KeyCode::Char('o') if self.field == Field::Layout => self.open_new_pane_picker(),
            KeyCode::Char('n') if self.field == Field::Layout => {
                self.pending_n = true;
                Effect::Message("Add: [p]ane beside selected pane / [r]ow below selected row • [Esc] cancel".into())
            }
            KeyCode::Char('d') if self.field == Field::Layout => {
                self.pending_delete = true;
                Effect::Message("Delete: [p]ane / [r]ow / [w] whole tab • [Esc] cancel".into())
            }
            KeyCode::Char(character) if self.field != Field::Layout => {
                self.push_char(character);
                Effect::None
            }
            _ => Effect::None,
        })
    }

}

impl CreateProjectState {
    pub fn title(&self) -> &'static str {
        if self.edit_slug.is_some() { "Edit project" } else { "Create project" }
    }

    pub fn edit(root: &Path, slug: &str) -> Result<Self> {
        let project = load_project(root, slug)?;
        let mut state = Self::new();
        state.edit_slug = Some(slug.into());
        state.name = project.name;
        state.path = project.path;
        state.base_branch = project.base_branch;
        if let Some(mux) = project.multiplexer.as_deref() {
            if !state.multiplexers.iter().any(|item| item == mux) { state.multiplexers.push(mux.into()); }
            state.selected_multiplexer = state.multiplexers.iter().position(|item| item == mux).unwrap_or(0);
        }
        let capabilities = project.capabilities;
        state.enable_rtui = capabilities.iter().any(|item| item == "rtui");
        state.enable_pantsui = capabilities.iter().any(|item| item == "pantsui");
        match load_layout(slug) {
            Some(layout) => state.layout = layout,
            None => state.layout_unknown = true,
        }
        state.extra_capabilities = capabilities.into_iter().filter(|item| !matches!(item.as_str(), "rtui" | "pantsui")).collect();
        state.baseline = state.draft();
        Ok(state)
    }
}

impl CreateProjectState {
    /// The Path or Base branch value the finder and suggestions edit.
    fn finder_value_mut(&mut self) -> &mut String {
        if self.field == Field::Path { &mut self.path } else { &mut self.base_branch }
    }

    fn open_finder(&mut self) -> Effect {
        let finder = if self.field == Field::Path {
            Finder::folders(&self.path)
        } else {
            Finder::branches(self.branches.get(&self.path), &self.base_branch)
        };
        self.finder = Some(Box::new(finder));
        Effect::None
    }

    fn handle_finder_key(&mut self, key: KeyCode) -> Effect {
        let Some(finder) = &mut self.finder else {
            return Effect::None;
        };
        match finder.handle_key(key) {
            FinderStep::Stay => {}
            FinderStep::Help => return Effect::ToggleHelp,
            FinderStep::Close => self.finder = None,
            FinderStep::Pick(value) => {
                *self.finder_value_mut() = value;
                self.finder = None;
            }
        }
        Effect::None
    }

    fn refresh_suggestion(&mut self) {
        self.suggestion = match self.field {
            Field::Path => complete_folder(&self.path),
            Field::BaseBranch => complete(self.branches.get(&self.path), &self.base_branch),
            _ => None,
        };
    }
}
