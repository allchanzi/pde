use super::{
    provider::Provider,
    terminal::{encode_key, escape_input},
    ui::Mode,
};
pub(super) use crate::features::agent_details::Inspector;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    Forward(KeyEvent),
    Open,
    Select(Provider),
    New,
    Stop,
    Interrupt,
    Quit,
    ReloadTheme,
    ToggleCopy,
    RefreshProviders,
    ChangeProject(String),
    CycleSetting(usize),
    CycleSettingBack(usize),
    /// Home: change a launch setting directly (field, forward).
    CycleLaunch(usize, bool),
    ApplySettings,
    Recorded(String),
    /// Leave the map for the live assistant terminal, ready for input.
    MainChat,
    ResumeSession,
    /// The assistant ended: start it again, continuing its conversation when known.
    Restart,
    /// Home: resume the n-th "Recent sessions" row.
    ResumeRecent(usize),
    Scroll(isize),
    Live,
    Bytes(Vec<u8>),
    Keys(Vec<KeyEvent>),
    Paste(String),
    Clipboard(String),
    Notice(String),
    /// Actions → Design workflow: open (or reopen) the project's workflow view.
    OpenWorkflow,
}
impl From<crate::contracts::MapAction> for Action {
    fn from(action: crate::contracts::MapAction) -> Self {
        match action {
            crate::contracts::MapAction::None => Self::None,
            crate::contracts::MapAction::Recorded(id) => Self::Recorded(id),
            crate::contracts::MapAction::MainChat => Self::MainChat,
        }
    }
}
pub(super) use super::navigation::Navigation;
impl Navigation {
    pub fn return_to_assistant(&mut self) -> Action {
        self.inspector.main_agent = None;
        self.inspector.main_raw = false;
        self.inspector.open = false;
        self.literal = false;
        self.editor.map.active = false;
        self.editor.focus = super::vim::Focus::Terminal;
        self.set_mode(if self.has_session {
            if self.vim { Mode::Normal } else { Mode::Insert }
        } else {
            Mode::Overview
        });
        if self.has_session {
            Action::Live
        } else {
            Action::None
        }
    }
    pub fn key(&mut self, key: KeyEvent, rows: u16) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        if self.help {
            return super::ux::handle(self, key, rows).unwrap_or(Action::None);
        }
        if self.copy_mode {
            if super::shortcuts::matches(key, 'y') || key.code == KeyCode::Esc {
                self.copy_mode = false;
                return Action::ToggleCopy;
            }
            return Action::None;
        }
        if super::shortcuts::matches(key, 'y') && !self.literal {
            self.editor.cancel_prefix();
            self.copy_mode = true;
            return Action::ToggleCopy;
        }
        if self.workflow_visible
            && self.ux.menu.is_none()
            && self.ux.setup.form.is_none()
            && self.ux.setup.settings.is_none()
        {
            if super::shortcuts::matches(key, 'm')
                && !self.workflow.as_ref().is_some_and(|w| w.text_entry())
            {
                self.close_workflow();
            } else {
                return self.workflow_key(key);
            }
        }
        if super::shortcuts::matches(key, 'm')
            && !self.literal
            && self.ux.menu.is_none()
            && self.ux.setup.form.is_none()
            && self.ux.setup.settings.is_none()
            && !self.help
        {
            self.editor.map.toggle();
            self.literal = false;
            self.editor.focus = if self.editor.map.active {
                super::vim::Focus::List
            } else {
                super::vim::Focus::Terminal
            };
            self.set_mode(if !self.has_session && !self.editor.map.active {
                Mode::Overview
            } else if self.editor.map.active || self.vim {
                Mode::Normal
            } else if self.has_session {
                Mode::Insert
            } else {
                Mode::Overview
            });
            return Action::None;
        }
        if self.editor.map.active
            && !self.vim
            && self.ux.menu.is_none()
            && !self.help
            && !super::shortcuts::matches(key, self.menu_key)
            && !super::shortcuts::matches(key, self.help_key)
        {
            return self.editor.map.key(key, rows).into();
        }
        if let Some(action) = super::ux::handle(self, key, rows) {
            if self.vim && self.mode() == Mode::Inspect {
                self.editor.focus = super::vim::Focus::List;
                self.set_mode(Mode::Normal);
            }
            return action;
        }
        if self.help {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'q')) {
                self.help = false;
            }
            return Action::None;
        }
        if self.vim {
            return super::vim::handle(self, key, rows);
        }
        if self.inspector.main_agent.is_some()
            && matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
        {
            self.inspector.main_agent = None;
            self.inspector.main_raw = false;
            self.set_mode(Mode::Inspect);
            return Action::None;
        }
        if self.inspector.main_agent.is_some()
            && matches!(self.mode(), Mode::Normal | Mode::Scrollback)
            && !matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
        {
            if self.inspector.from_map && key.code == KeyCode::Esc && !self.inspector.main_raw {
                self.leave_chat();
            } else if matches!(
                self.inspector.recorded_key(key),
                crate::features::agent_details::DetailAction::Leave
            ) {
                self.set_mode(Mode::Inspect);
            }
            return Action::None;
        }
        // Literal-next takes precedence so Ctrl+v, Tab still reaches agent completion.
        if self.mode() == Mode::Insert && self.literal {
            if encode_key(key, false).is_none()
                || (key.kind == KeyEventKind::Repeat && literal_prefix(key))
            {
                return Action::None;
            }
            self.literal = false;
            return Action::Forward(key);
        }
        if matches!(self.mode(), Mode::Normal | Mode::Scrollback | Mode::Insert)
            && literal_prefix(key)
        {
            let entering = self.mode() != Mode::Insert;
            self.set_mode(Mode::Insert);
            self.literal = true;
            self.pending_g = false;
            return if entering { Action::Live } else { Action::None };
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.set_mode(
                match (
                    self.mode(),
                    key.code == KeyCode::BackTab,
                    self.inspector.open,
                ) {
                    (Mode::Overview, false, _)
                    | (Mode::Overview, true, false)
                    | (Mode::Inspect, true, _) => Mode::Normal,
                    (Mode::Overview, true, true)
                    | (Mode::Normal | Mode::Insert | Mode::Scrollback, false, true) => {
                        Mode::Inspect
                    }
                    _ => Mode::Overview,
                },
            );
            self.pending_g = false;
            return Action::None;
        }
        if self.mode() == Mode::Insert {
            if key.code == KeyCode::Esc || escape_input(key) {
                self.set_mode(Mode::Normal);
                return Action::None;
            }
            return Action::Forward(key);
        }
        if key.code == KeyCode::Char('v') && key.modifiers.is_empty() {
            self.inspector.open = !self.inspector.open;
            self.set_mode(if self.inspector.open {
                Mode::Inspect
            } else {
                Mode::Normal
            });
            self.pending_g = false;
            return Action::None;
        }
        if self.mode() == Mode::Inspect {
            use crate::features::agent_details::DetailAction;
            return match self.inspector.key(key, rows) {
                DetailAction::Stay => Action::None,
                DetailAction::Leave => {
                    self.set_mode(Mode::Normal);
                    Action::None
                }
                DetailAction::Help => {
                    self.open_help();
                    Action::None
                }
                DetailAction::Quit => Action::Quit,
                DetailAction::Stop => Action::Stop,
            };
        }
        let pending_g = std::mem::take(&mut self.pending_g);
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            // Ctrl+c cancels; only `q` and the menu leave Fleetui.
            if key.code == KeyCode::Char('c') {
                return Action::None;
            }
            if self.mode() != Mode::Overview {
                let rows = isize::try_from(rows.max(1)).unwrap_or(isize::MAX);
                let delta = match key.code {
                    KeyCode::Char('u') => (rows / 2).max(1),
                    KeyCode::Char('d') => -(rows / 2).max(1),
                    KeyCode::Char('b') => rows,
                    KeyCode::Char('f') => -rows,
                    _ => return Action::None,
                };
                self.set_mode(Mode::Scrollback);
                return Action::Scroll(delta);
            }
            return Action::None;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return Action::None;
        }
        match key.code {
            KeyCode::Char('?') => {
                self.open_help();
                return Action::None;
            }
            KeyCode::Char('s') => return Action::Stop,
            KeyCode::Char('r') => return Action::ReloadTheme,
            _ => {}
        }
        if self.mode() == Mode::Overview {
            return match key.code {
                KeyCode::Char('q') | KeyCode::Esc => Action::Quit,
                KeyCode::Enter | KeyCode::Char('o') => Action::Open,
                KeyCode::Char('l') | KeyCode::Right => {
                    self.set_mode(Mode::Normal);
                    Action::None
                }
                KeyCode::Char(digit @ '1'..='9') => Provider::ALL
                    .get(usize::from(digit as u8 - b'1'))
                    .map_or(Action::None, |p| Action::Select(*p)),
                KeyCode::Char('k' | 'h') | KeyCode::Up | KeyCode::Left => {
                    Action::Select(super::ux::neighbour(self.provider, false))
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    Action::Select(super::ux::neighbour(self.provider, true))
                }
                KeyCode::Char('n') => Action::New,
                _ => Action::None,
            };
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => {
                self.set_mode(Mode::Overview);
                Action::None
            }
            KeyCode::Char('q') => Action::Quit,
            KeyCode::Char('i' | 'a') | KeyCode::Enter => {
                self.set_mode(Mode::Insert);
                Action::Live
            }
            KeyCode::Char('g') if pending_g => {
                self.set_mode(Mode::Scrollback);
                Action::Scroll(isize::MAX)
            }
            KeyCode::Char('g') => {
                self.pending_g = true;
                Action::None
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.set_mode(Mode::Normal);
                Action::Live
            }
            KeyCode::Home => {
                self.set_mode(Mode::Scrollback);
                Action::Scroll(isize::MAX)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.set_mode(Mode::Scrollback);
                Action::Scroll(1)
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.set_mode(Mode::Scrollback);
                Action::Scroll(-1)
            }
            KeyCode::Char('p') | KeyCode::PageUp => {
                self.set_mode(Mode::Scrollback);
                Action::Scroll(isize::try_from(rows.max(1)).unwrap_or(isize::MAX))
            }
            KeyCode::PageDown => {
                self.set_mode(Mode::Scrollback);
                Action::Scroll(-isize::try_from(rows.max(1)).unwrap_or(isize::MAX))
            }
            _ => Action::None,
        }
    }
}
fn literal_prefix(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && !key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        && matches!(key.code, KeyCode::Char('v' | 'V' | 'q' | 'Q'))
}
#[cfg(test)]
mod wheel_tests {
    use super::Inspector;

    #[test]
    fn wheel_reverses_immediately_after_repeated_scrolls_at_both_edges() {
        let mut inspector = Inspector {
            max_scroll: 20,
            ..Inspector::default()
        };
        for _ in 0..100 {
            inspector.wheel(true);
        }
        assert_eq!(inspector.scroll, 20);
        inspector.wheel(false);
        assert_eq!(inspector.scroll, 17);
        for _ in 0..100 {
            inspector.wheel(false);
        }
        assert_eq!(inspector.scroll, 0);
        inspector.wheel(true);
        assert_eq!(inspector.scroll, 3);
        // Activity wheel scrolls the viewport immediately, even while the
        // selected event would still be visible without moving the viewport.
        inspector.tab = 4;
        inspector.event_count = 30;
        inspector.scroll = 0;
        inspector.selected = 0;
        inspector.wheel(true);
        assert_eq!(inspector.scroll, 3);
        assert_eq!(inspector.selected, 3);
        for _ in 0..100 {
            inspector.wheel(true);
        }
        assert_eq!(inspector.scroll, 20);
        inspector.wheel(false);
        assert_eq!(inspector.scroll, 17);
        inspector.max_scroll = 1;
        inspector.wheel(false);
        assert_eq!(inspector.scroll, 0);
    }
}
