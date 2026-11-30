use super::{input::Inspector, ui::Mode};
#[derive(Clone, Copy)]
enum View {
    Overview,
    Workspace,
    Inspect,
}
pub(crate) struct Navigation {
    view: View,
    terminal_mode: crate::features::terminal_workspace::InputMode,
    pub editor: super::vim::Workspace,
    pub help: bool,
    pub literal: bool,
    pub copy_mode: bool,
    pub(super) pending_g: bool,
    pub inspector: Inspector,
    pub ux: super::ux::Controls,
    pub vim: bool,
    pub has_session: bool,
    pub process_active: bool,
    pub project_path: String,
    pub can_resume: bool,
    pub provider: crate::clients::Provider,
    pub menu_key: char,
    pub help_key: char,
    /// The design workflow keeps its whole view state while hidden.
    pub workflow: Option<crate::features::design_workflow::DesignWorkflow>,
    pub workflow_visible: bool,
    workflow_return: Option<Mode>,
}
impl Default for Navigation {
    fn default() -> Self {
        Self {
            view: View::Overview,
            terminal_mode: Default::default(),
            editor: super::vim::Workspace::default(),
            help: false,
            literal: false,
            copy_mode: false,
            pending_g: false,
            inspector: Inspector::default(),
            ux: super::ux::Controls::default(),
            vim: false,
            has_session: false,
            process_active: false,
            project_path: String::new(),
            can_resume: false,
            provider: Default::default(),
            menu_key: 'e',
            help_key: 'i',
            workflow: None,
            workflow_visible: false,
            workflow_return: None,
        }
    }
}
impl Navigation {
    /// Show the workflow view over the current view, remembering where to return.
    pub fn show_workflow(&mut self) {
        if !self.workflow_visible {
            self.workflow_return = Some(self.mode());
        }
        self.editor.cancel_prefix();
        self.editor.map.active = false;
        self.literal = false;
        self.workflow_visible = true;
    }
    /// Close only the view; jobs keep running. Focus never returns to live
    /// assistant input implicitly: Insert becomes the read-only terminal view.
    pub fn close_workflow(&mut self) {
        self.workflow_visible = false;
        let mode = match self.workflow_return.take() {
            Some(Mode::Insert) | Some(Mode::Scrollback) => Mode::Normal,
            Some(mode) => mode,
            None if self.has_session => Mode::Normal,
            None => Mode::Overview,
        };
        self.set_mode(mode);
    }
    /// Route a key to the visible workflow. Menu, help and the Vim leader stay available.
    pub(super) fn workflow_key(&mut self, key: crossterm::event::KeyEvent) -> super::input::Action {
        use crossterm::event::{KeyCode, KeyModifiers};
        let entry = self.workflow.as_ref().is_some_and(|w| w.text_entry());
        if super::shortcuts::matches(key, self.help_key) {
            self.open_help();
            return super::input::Action::None;
        }
        if super::shortcuts::matches(key, self.menu_key)
            || (self.vim
                && !entry
                && key.modifiers == KeyModifiers::NONE
                && key.code
                    == KeyCode::Char(if self.editor.leader == '\0' {
                        ' '
                    } else {
                        self.editor.leader
                    }))
        {
            self.open_menu();
            return super::input::Action::None;
        }
        let outcome = match self.workflow.as_mut() {
            Some(workflow) => {
                workflow.vim = self.vim;
                workflow.key(key)
            }
            None => crate::features::design_workflow::Outcome::Close,
        };
        match outcome {
            crate::features::design_workflow::Outcome::Close => self.close_workflow(),
            crate::features::design_workflow::Outcome::Help => self.open_help(),
            crate::features::design_workflow::Outcome::None => {}
        }
        super::input::Action::None
    }
    pub fn mode(&self) -> Mode {
        use crate::features::terminal_workspace::InputMode;
        match self.view {
            View::Overview => Mode::Overview,
            View::Inspect => Mode::Inspect,
            View::Workspace => match self.terminal_mode {
                InputMode::Insert => Mode::Insert,
                InputMode::Normal => Mode::Normal,
                InputMode::Scrollback => Mode::Scrollback,
            },
        }
    }
    pub fn set_mode(&mut self, mode: Mode) {
        use crate::features::terminal_workspace::InputMode;
        match mode {
            Mode::Overview => self.view = View::Overview,
            Mode::Inspect => self.view = View::Inspect,
            Mode::Insert | Mode::Normal | Mode::Scrollback => {
                self.view = View::Workspace;
                self.terminal_mode = match mode {
                    Mode::Insert => InputMode::Insert,
                    Mode::Scrollback => InputMode::Scrollback,
                    _ => InputMode::Normal,
                };
            }
        }
    }
    /// `[i]` on the map. `None` is the main agent: its chat is the live
    /// terminal. Other agents open their recorded conversation full-height,
    /// and Esc there returns to the map.
    pub fn open_chat(&mut self, agent: Option<String>) -> super::input::Action {
        use super::input::Action;
        self.editor.map.active = false;
        self.literal = false;
        let Some(agent) = agent else {
            self.inspector.main_agent = None;
            self.inspector.main_raw = false;
            self.inspector.open = false;
            self.inspector.from_map = false;
            if self.vim {
                super::vim::focus_terminal(self);
            }
            return if self.has_session && self.process_active {
                self.set_mode(Mode::Insert);
                Action::Live
            } else {
                self.set_mode(Mode::Normal);
                Action::Notice("The main session has ended; its chat is shown read-only.".into())
            };
        };
        self.inspector.open = true;
        self.inspector.reset_tab(2);
        self.inspector.path.push((agent.clone(), 0, 0));
        self.inspector.expanded = true;
        self.inspector.main_agent = Some(agent);
        self.inspector.main_raw = false;
        self.inspector.main_scroll = 0;
        self.inspector.from_map = true;
        if self.vim {
            super::vim::focus_chat(self);
        }
        self.set_mode(Mode::Normal);
        Action::None
    }
    /// Leave a recorded chat opened from the map; true when the map is back.
    pub fn leave_chat(&mut self) -> bool {
        if !std::mem::take(&mut self.inspector.from_map) {
            return false;
        }
        self.inspector.main_agent = None;
        self.inspector.main_raw = false;
        self.inspector.open = false;
        self.editor.map.active = true;
        if self.vim {
            super::vim::focus_terminal(self);
        }
        self.set_mode(Mode::Normal);
        true
    }
}
