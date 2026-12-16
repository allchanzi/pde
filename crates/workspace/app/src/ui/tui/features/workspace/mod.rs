use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{List, ListItem, ListState, Paragraph, Wrap},
};
use tuikit::{
    Binding, Nav, NavKeys, NavStep, PINNED, Status, Theme, fit, help_lines, next_match,
    smart_contains,
};

use workspace_core::workspace::{
    Project, ProjectInspect, SessionBackend, SessionRow, WorkspaceRow, active_project_sessions,
    attach_session_command, delete_project_command, delete_worktree_command, inspect_project,
    inspect_sessions, kill_session_command, load_global_sessions, load_projects,
    open_project_command, update_command,
};

use crate::ui::tui::{
    app::Effect,
    shared::{
        selection,
        ui::theme::{Styles, home_path},
    },
};

// `d` ranks second: it means something different in every pane.
const PROJECT_KEYS: &[Binding] = &[
    Binding::new("Enter", "open").priority(9),
    Binding::new("a", "add project").priority(7),
    Binding::new("e", "edit").priority(6),
    Binding::new("b", "branch").priority(5),
    Binding::new("d", "unregister").priority(8),
];

const WORKSPACE_KEYS: &[Binding] = &[
    Binding::new("Enter", "open").priority(9),
    Binding::new("a", "add worktree").priority(7),
    Binding::new("e", "edit project").priority(6),
    Binding::new("b", "branch").priority(5),
    Binding::new("d", "delete worktree").priority(8),
];

const SESSION_KEYS: &[Binding] = &[
    Binding::new("Enter", "attach").priority(9),
    Binding::new("d", "kill session").priority(8),
];

/// Shown after the pane keys in the footer.
const FOOTER_KEYS: &[Binding] = &[
    Binding::new("/", "search").priority(3),
    Binding::new("v", "details").priority(2),
    Binding::new("Space", "menu").priority(PINNED),
    Binding::new("?", "help").priority(PINNED),
];

/// Every key outside the pane keys, for the help overlay.
const GLOBAL_KEYS: &[Binding] = &[
    Binding::new("o", "same as Enter"),
    Binding::new("j/k ↓/↑", "select next/previous item"),
    Binding::new("h/l", "focus left/right"),
    Binding::new("1-4", "jump to a pane"),
    Binding::new("Tab/Shift+Tab", "next/previous pane"),
    Binding::new("Ctrl+h/j/k/l", "focus in that direction"),
    Binding::new("gg/G Home/End", "first/last item"),
    Binding::new("Ctrl+d/u", "half page"),
    Binding::new("Ctrl+f/b", "full page"),
    Binding::new("/", "search, smartcase"),
    Binding::new("n/N", "next/previous match"),
    Binding::new("v", "details of the selected project"),
    Binding::new("r", "refresh"),
    Binding::new("u", "update PDE, rtui and pantsui (asks first)"),
    Binding::new("Space", "menu (which-key)"),
    Binding::new("mouse drag", "select text; y or Ctrl+c copies"),
    Binding::new("Esc", "dismiss the message"),
    Binding::new("Ctrl+c", "cancel what is open or pending"),
    Binding::new("?", "toggle help"),
    Binding::new("q", "quit"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Projects,
    GlobalSessions,
    Workspaces,
    ProjectSessions,
}

impl FocusPane {
    fn next(self) -> Self {
        match self {
            Self::Projects => Self::GlobalSessions,
            Self::GlobalSessions => Self::Workspaces,
            Self::Workspaces => Self::ProjectSessions,
            Self::ProjectSessions => Self::Projects,
        }
    }
}

#[derive(Debug)]
pub struct WorkspaceState {
    root: PathBuf,
    projects: Vec<Project>,
    detail: Option<ProjectInspect>,
    global_sessions: Vec<SessionRow>,
    project_sessions: Vec<SessionRow>,
    focus: FocusPane,
    project_list: ListState,
    workspace_list: ListState,
    global_session_list: ListState,
    project_session_list: ListState,
    nav: NavKeys,
    search_input: Option<String>,
    search_query: String,
    page_rows: usize,
    loader: BackgroundLoader,
    detail_cache: HashMap<String, CachedDetail>,
    generation: u64,
    detail_loading: bool,
    detail_error: Option<String>,
}

include!("lifecycle.rs");
include!("input.rs");
include!("selection.rs");
include!("actions.rs");
include!("accessors.rs");
include!("ui.rs");
include!("background.rs");

#[cfg(test)]
#[path = "background_tests.rs"]
mod background_tests;

#[cfg(test)]
impl WorkspaceState {
    pub(crate) fn fixture() -> Self {
        Self {
            root: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(3)
                .unwrap()
                .into(),
            projects: vec![],
            detail: None,
            global_sessions: (0..60)
                .map(|i| SessionRow {
                    backend: SessionBackend::Tmux,
                    label: format!("session {i}"),
                    session: format!("session-{i}"),
                })
                .collect(),
            project_sessions: vec![],
            focus: FocusPane::GlobalSessions,
            project_list: ListState::default(),
            workspace_list: ListState::default(),
            global_session_list: ListState::default().with_selected(Some(0)),
            project_session_list: ListState::default(),
            nav: NavKeys::default(),
            search_input: None,
            search_query: String::new(),
            page_rows: 10,
            loader: BackgroundLoader::disconnected(),
            detail_cache: HashMap::new(),
            generation: 0,
            detail_loading: false,
            detail_error: None,
        }
    }
}

#[cfg(test)]
impl WorkspaceState {
    pub(crate) fn fixture_projects(&mut self, projects: Vec<Project>) {
        self.projects = projects;
        selection::select_first_when_present(&mut self.project_list, self.projects.len());
    }

    pub(crate) fn fixture_sessions(&mut self, sessions: Vec<SessionRow>) {
        self.global_sessions = sessions;
        selection::clamp_selection(&mut self.global_session_list, self.global_sessions.len());
    }
}

#[cfg(test)]
mod vim_tests {
    use super::*;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn navigation_uses_focused_viewport_and_clamps() {
        let mut state = WorkspaceState::fixture();
        for (code, expected) in [('d', 5), ('f', 15), ('u', 10), ('b', 0)] {
            state
                .handle_key(KeyEvent::new(KeyCode::Char(code), KeyModifiers::CONTROL))
                .unwrap();
            assert_eq!(state.global_session_list.selected(), Some(expected));
        }
        state.handle_key(key(KeyCode::Char('G'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(59));
        state.handle_key(key(KeyCode::Char('g'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(59));
        assert!(state.nav_pending());
        state.handle_key(key(KeyCode::Char('g'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(0));
        state.handle_key(key(KeyCode::Char('j'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(1));
        state.handle_key(key(KeyCode::Char('k'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(0));
        state.page_rows = 1;
        state
            .handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(state.global_session_list.selected(), Some(1));
    }

    #[test]
    fn alt_is_left_to_the_multiplexer_and_ctrl_moves_focus() {
        let mut state = WorkspaceState::fixture();
        state.focus = FocusPane::Projects;
        state
            .handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::ALT))
            .unwrap();
        assert_eq!(state.focus, FocusPane::Projects);
        state
            .handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(state.focus, FocusPane::Workspaces);
        state
            .handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(state.focus, FocusPane::ProjectSessions);
    }

    #[test]
    fn brackets_no_longer_page() {
        let mut state = WorkspaceState::fixture();
        state.handle_key(key(KeyCode::Char(']'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(0));
    }

    #[test]
    fn search_jumps_with_smartcase_and_repeats() {
        let mut state = WorkspaceState::fixture();
        let type_query = |state: &mut WorkspaceState, text: &str| {
            state.handle_key(key(KeyCode::Char('/'))).unwrap();
            for character in text.chars() {
                state.handle_key(key(KeyCode::Char(character))).unwrap();
            }
            state.handle_key(key(KeyCode::Enter)).unwrap()
        };
        assert_eq!(type_query(&mut state, "session 42"), Effect::None);
        assert_eq!(state.global_session_list.selected(), Some(42));
        assert_eq!(
            type_query(&mut state, "SESSION"),
            Effect::Message("No match for \"SESSION\"".into())
        );
        type_query(&mut state, "session 5");
        assert_eq!(state.global_session_list.selected(), Some(50));
        state.handle_key(key(KeyCode::Char('n'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(51));
        state.handle_key(key(KeyCode::Char('N'))).unwrap();
        assert_eq!(state.global_session_list.selected(), Some(50));
    }

    #[test]
    fn typing_a_search_never_triggers_shortcuts() {
        let mut state = WorkspaceState::fixture();
        state.handle_key(key(KeyCode::Char('/'))).unwrap();
        for character in "dq?".chars() {
            assert_eq!(
                state.handle_key(key(KeyCode::Char(character))).unwrap(),
                Effect::None
            );
        }
        assert_eq!(state.search_input(), Some("dq?"));
        state.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(state.search_input(), None);
        assert_eq!(state.global_session_list.selected(), Some(0));
    }

    #[test]
    fn focus_cycles_both_ways_and_moves_to_neighbor() {
        let mut state = WorkspaceState::fixture();
        for expected in [
            FocusPane::Workspaces,
            FocusPane::ProjectSessions,
            FocusPane::Projects,
            FocusPane::GlobalSessions,
        ] {
            state.handle_key(key(KeyCode::Tab)).unwrap();
            assert_eq!(state.focus, expected);
        }
        state.handle_key(key(KeyCode::BackTab)).unwrap();
        assert_eq!(state.focus, FocusPane::Projects);
        state.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(state.focus, FocusPane::Workspaces);
        state.handle_key(key(KeyCode::Char('h'))).unwrap();
        assert_eq!(state.focus, FocusPane::Projects);
    }
}
