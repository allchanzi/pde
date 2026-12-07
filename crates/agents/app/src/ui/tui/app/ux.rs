//! Factory controls stay separate from input forwarded to the provider.
use super::{
    input::{Action, Navigation},
    ui::Mode,
};
use crate::clients::Provider;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(crate) use super::actions::MENU;

#[derive(Clone, Copy)]
enum FormOrigin {
    Startup(usize),
    Menu,
    Workspace(Mode),
}

/// Home focus id of the first "Recent sessions" row; row `i` is `SESSION_FOCUS + i`.
pub(crate) const SESSION_FOCUS: usize = 10;
/// Home focus id of the client's first launch setting; setting `i` is `LAUNCH_FOCUS + i`.
pub(crate) const LAUNCH_FOCUS: usize = 5;
/// shortcut: Home has rows for two launch settings per client (ids 5 and 6);
/// a client with more needs a taller "Current project" panel and new ids.
pub(crate) const HOME_SETTINGS: usize = 2;
/// Home focus ids: 0 Start, 1 Assistant, 2 Change project, 3 Settings, 4 Check CLI,
/// 5/6 the client's launch settings, 7 Design workflow, then one id per recent session.
pub(crate) fn startup_order(provider: Provider, sessions: usize) -> Vec<usize> {
    let settings = provider.client().settings().len().min(HOME_SETTINGS);
    std::iter::once(1)
        .chain((0..settings).map(|i| LAUNCH_FOCUS + i))
        .chain([0, 2, 3, 4, 7])
        .chain((0..sessions).map(|i| SESSION_FOCUS + i))
        .collect()
}
/// Index among all client settings (see `cycle_setting`) of a Home settings row.
fn launch_field(focus: usize, provider: Provider) -> Option<usize> {
    let setting = provider
        .client()
        .settings()
        .get(focus.checked_sub(LAUNCH_FOCUS)?)
        .filter(|_| focus < LAUNCH_FOCUS + HOME_SETTINGS)?;
    crate::clients::setting_index(setting.key)
}
/// The client beside `provider` in Home order, staying at the ends.
pub(crate) fn neighbour(provider: Provider, forward: bool) -> Provider {
    let index = provider.index();
    let last = Provider::ALL.len() - 1;
    Provider::ALL[if forward {
        (index + 1).min(last)
    } else {
        index.saturating_sub(1)
    }]
}
#[derive(Default)]
pub(crate) struct Controls {
    pub setup: crate::features::session_setup::Forms,
    pub menu: Option<usize>,
    pub menu_scroll: usize,
    pub menu_query: String,
    pub menu_search: bool,
    pub detail_available: bool,
    pub help_scroll: usize,
    pub help_state: super::guidance::Help,
    form_origin: Option<FormOrigin>,
    pub return_mode: Option<Mode>,
    pub stop_only: bool,
    pub confirm_end: bool,
    pub startup_focus: usize,
    /// Sessions listed on Home, newest first.
    pub recent: Vec<crate::features::agent_session::Recent>,
    /// Active design-workflow jobs, shown in the exit confirmation.
    pub workflow_jobs: usize,
}
impl Navigation {
    fn form_origin(&self) -> FormOrigin {
        if self.ux.menu.is_some() {
            FormOrigin::Menu
        } else if !self.has_session && !self.inspector.open && !self.editor.map.active {
            FormOrigin::Startup(self.ux.startup_focus)
        } else {
            FormOrigin::Workspace(self.mode())
        }
    }
    pub fn open_project_form(&mut self) {
        self.ux.form_origin = Some(self.form_origin());
        self.ux.setup.form = Some(self.project_path.clone());
        self.ux.setup.form_cursor = self.project_path.len();
        self.ux.setup.form_error = None;
        self.ux.setup.insert = false;
    }
    pub fn open_settings(&mut self) {
        self.ux.form_origin = Some(self.form_origin());
        self.ux.setup.settings = Some(0);
        self.ux.setup.settings_draft = None;
    }
    pub fn close_form(&mut self) {
        self.ux.setup.form = None;
        self.ux.setup.form_error = None;
        self.ux.setup.settings = None;
        self.ux.setup.settings_draft = None;
        self.ux.setup.insert = false;
        match self.ux.form_origin.take() {
            Some(FormOrigin::Startup(focus)) => {
                self.ux.startup_focus = focus;
                self.set_mode(Mode::Overview);
            }
            Some(FormOrigin::Workspace(mode)) => self.set_mode(mode),
            Some(FormOrigin::Menu) | None => {}
        }
    }
    fn move_startup(&mut self, forward: bool, wrap: bool) {
        let order = startup_order(self.provider, self.ux.recent.len());
        let last = order.len() - 1;
        let index = order
            .iter()
            .position(|i| *i == self.ux.startup_focus)
            .unwrap_or(0);
        let next = if forward {
            if wrap {
                (index + 1) % order.len()
            } else {
                (index + 1).min(last)
            }
        } else if wrap {
            (index + last) % order.len()
        } else {
            index.saturating_sub(1)
        };
        self.ux.startup_focus = order[next];
    }
    pub fn open_help(&mut self) {
        self.editor.cancel_prefix();
        self.ux.help_state = super::guidance::Help::open(self);
        self.ux.help_scroll = 0;
        self.literal = false;
        self.help = true;
    }
    pub fn open_menu(&mut self) {
        self.ux.detail_available = matches!(
            super::guidance::context(self),
            super::guidance::Context::Detail
                | super::guidance::Context::MapOverview
                | super::guidance::Context::MapMessages
                | super::guidance::Context::MapContent
        );
        self.editor.cancel_prefix();
        if self.ux.menu.is_none() {
            self.ux.return_mode = Some(self.mode());
        }
        self.ux.menu = Some(0);
        self.ux.menu_scroll = 0;
        self.ux.menu_query.clear();
        self.ux.menu_search = false;
        self.literal = false;
    }
    pub fn close_menu(&mut self) {
        self.ux.menu = None;
        let mode = self.ux.return_mode.take().unwrap_or(if self.has_session {
            Mode::Insert
        } else {
            Mode::Overview
        });
        self.set_mode(mode);
    }
}
pub(crate) fn handle(nav: &mut Navigation, key: KeyEvent, _rows: u16) -> Option<Action> {
    // Literal-next is the explicit escape hatch for reserved Alt shortcuts.
    if nav.literal {
        return None;
    }
    let help_key = super::shortcuts::matches(key, nav.help_key);
    let menu_key = super::shortcuts::matches(key, nav.menu_key);
    if nav.help {
        if menu_key
            && !matches!(
                nav.ux.help_state.context,
                super::guidance::Context::Form | super::guidance::Context::Settings
            )
        {
            nav.help = false;
            if nav.ux.menu.is_none() {
                nav.open_menu();
            }
        } else if nav
            .ux
            .help_state
            .key(key, &mut nav.ux.help_scroll, nav.help_key)
        {
            nav.help = false;
        }
        return Some(Action::None);
    }
    if help_key {
        nav.open_help();
        return Some(Action::None);
    }
    if nav.ux.setup.form.is_some() {
        if nav.vim {
            let ctrl_c =
                key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
            // One Esc closes the form, also from INSERT; Ctrl+c only leaves INSERT.
            if key.code == KeyCode::Esc || ctrl_c {
                if nav.ux.setup.insert && ctrl_c {
                    nav.ux.setup.insert = false;
                } else {
                    nav.close_form();
                }
                return Some(Action::None);
            }
            if !nav.ux.setup.insert {
                match key.code {
                    KeyCode::Char('i' | 'a') => nav.ux.setup.insert = true,
                    KeyCode::Enter => {
                        return Some(Action::ChangeProject(
                            nav.ux.setup.form.as_ref().unwrap().clone(),
                        ));
                    }
                    _ => {}
                }
                return Some(Action::None);
            }
            if key.code == KeyCode::Enter {
                nav.ux.setup.insert = false;
                return Some(Action::None);
            }
        }
        match key.code {
            KeyCode::Esc => nav.close_form(),
            KeyCode::Enter => {
                return Some(Action::ChangeProject(
                    nav.ux.setup.form.as_ref().unwrap().clone(),
                ));
            }
            _ => nav.ux.setup.edit_path(key),
        }
        return Some(Action::None);
    }
    if let Some(field) = nav.ux.setup.settings {
        // Every client's settings, then Controls, then Apply.
        let controls = crate::clients::setting_count();
        let fields = controls + 2;
        let plain = key.modifiers.is_empty();
        // j/k move between settings, h/l choose between a setting's options.
        let code = match key.code {
            KeyCode::Char('j') if plain => KeyCode::Down,
            KeyCode::Char('k') if plain => KeyCode::Up,
            KeyCode::Char('h') if plain => KeyCode::Left,
            KeyCode::Char('l') if plain => KeyCode::Right,
            other => other,
        };
        match code {
            KeyCode::Esc => {
                nav.close_form();
            }
            KeyCode::Tab | KeyCode::Down => nav.ux.setup.settings = Some((field + 1) % fields),
            KeyCode::BackTab | KeyCode::Up => {
                nav.ux.setup.settings = Some((field + fields - 1) % fields)
            }
            KeyCode::Enter if field > controls => return Some(Action::ApplySettings),
            KeyCode::Left if field <= controls => return Some(Action::CycleSettingBack(field)),
            KeyCode::Enter | KeyCode::Right if field <= controls => {
                return Some(Action::CycleSetting(field));
            }
            _ => {}
        }
        return Some(Action::None);
    }
    if let Some(selected) = nav.ux.menu {
        if menu_key {
            nav.close_menu();
            return Some(Action::None);
        }
        let matches = menu_matches(&nav.ux.menu_query);
        let index = matches.iter().position(|i| *i == selected).unwrap_or(0);
        match key.code {
            KeyCode::Esc => nav.close_menu(),
            _ if menu_key => nav.close_menu(),
            // h goes back (closes), l opens the selected action, like in the settings.
            KeyCode::Left | KeyCode::Char('h') => nav.close_menu(),
            KeyCode::Right | KeyCode::Char('l') if matches.contains(&selected) => {
                return Some(activate(nav, selected));
            }
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                nav.ux.menu = matches
                    .get((index + 1) % matches.len().max(1))
                    .copied()
                    .or(Some(selected))
            }
            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                nav.ux.menu = matches
                    .get((index + matches.len().saturating_sub(1)) % matches.len().max(1))
                    .copied()
                    .or(Some(selected))
            }
            KeyCode::Home => nav.ux.menu = matches.first().copied().or(Some(selected)),
            KeyCode::End => nav.ux.menu = matches.last().copied().or(Some(selected)),
            KeyCode::Enter if matches.contains(&selected) => return Some(activate(nav, selected)),
            _ => {}
        }
        return Some(Action::None);
    }
    if menu_key {
        nav.open_menu();
        return Some(Action::None);
    }
    if nav.mode() == Mode::Overview && !nav.has_session && nav.editor.startup_navigation() {
        let plain = key.modifiers.is_empty();
        match key.code {
            KeyCode::Char('1') if plain => {
                nav.ux.startup_focus = 1;
                return Some(Action::None);
            }
            KeyCode::Char('2') if plain => {
                let focus = nav.ux.startup_focus;
                if focus == 1
                    || (LAUNCH_FOCUS..LAUNCH_FOCUS + HOME_SETTINGS).contains(&focus)
                    || focus >= SESSION_FOCUS
                {
                    nav.ux.startup_focus = 0;
                }
                return Some(Action::None);
            }
            KeyCode::Char('3') if plain => {
                if !nav.ux.recent.is_empty() && nav.ux.startup_focus < SESSION_FOCUS {
                    nav.ux.startup_focus = SESSION_FOCUS;
                }
                return Some(Action::None);
            }
            _ => {}
        }
        let code = match key.code {
            KeyCode::Char('j') if plain => KeyCode::Down,
            KeyCode::Char('k') if plain => KeyCode::Up,
            KeyCode::Char('h') if plain => KeyCode::Left,
            KeyCode::Char('l') if plain => KeyCode::Right,
            other => other,
        };
        match code {
            KeyCode::Tab | KeyCode::Down => {
                nav.move_startup(true, code == KeyCode::Tab);
                return Some(Action::None);
            }
            KeyCode::BackTab | KeyCode::Up => {
                nav.move_startup(false, code == KeyCode::BackTab);
                return Some(Action::None);
            }
            KeyCode::Left | KeyCode::Right => {
                let focus = nav.ux.startup_focus;
                return Some(match launch_field(focus, nav.provider) {
                    _ if focus == 1 => {
                        Action::Select(neighbour(nav.provider, code == KeyCode::Right))
                    }
                    Some(field) => Action::CycleLaunch(field, code == KeyCode::Right),
                    None => Action::None,
                });
            }
            KeyCode::Enter => {
                let focus = nav.ux.startup_focus;
                if let Some(field) = launch_field(focus, nav.provider) {
                    return Some(Action::CycleLaunch(field, true));
                }
                return Some(match focus {
                    1 => Action::Select(nav.provider.step(true)),
                    2 => {
                        nav.open_project_form();
                        Action::None
                    }
                    3 => {
                        nav.open_settings();
                        Action::None
                    }
                    4 => Action::RefreshProviders,
                    7 => Action::OpenWorkflow,
                    focus if focus >= SESSION_FOCUS => Action::ResumeRecent(focus - SESSION_FOCUS),
                    _ => Action::Open,
                });
            }
            _ => {}
        }
    }
    if nav.vim {
        return None;
    }
    if (nav.mode() == Mode::Inspect && !nav.inspector.expanded && key.code == KeyCode::Esc)
        || (nav.mode() == Mode::Scrollback && key.code == KeyCode::Esc)
    {
        return Some(nav.return_to_assistant());
    }
    if nav.mode() == Mode::Inspect && matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
        return Some(nav.return_to_assistant());
    }
    if nav.mode() == Mode::Insert {
        if super::shortcuts::matches(key, 'y') {
            return None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('v' | 'q' | 'V' | 'Q'))
        {
            return None;
        }
        return Some(Action::Forward(key));
    }
    if nav.mode() == Mode::Normal && nav.inspector.main_agent.is_none() {
        if key.code == KeyCode::Enter {
            nav.set_mode(Mode::Insert);
            return Some(Action::Live);
        }
        if key.code == KeyCode::Esc {
            nav.set_mode(Mode::Insert);
            return Some(Action::Live);
        }
    }
    None
}
pub(crate) fn menu_footer(
    controls: &Controls,
    config: &super::config::Config,
    width: u16,
    runnable: bool,
) -> String {
    let _ = controls;
    let mut parts: Vec<String> = vec!["[j/k] Select".into()];
    if runnable {
        parts.push("[Enter/l] Run".into());
    }
    parts.push(format!(
        "[{}] Explain",
        super::shortcuts::label(config.ui.help_key)
    ));
    parts.push("[Esc/h] Close".into());
    super::guidance::fit(parts, width)
}
pub(crate) fn menu_matches(query: &str) -> Vec<usize> {
    super::actions::matches(query)
}
pub(crate) fn activate(nav: &mut Navigation, item: usize) -> Action {
    if let Some(reason) = super::actions::reason(
        item,
        nav.has_session,
        nav.process_active,
        nav.can_resume,
        nav.ux.detail_available,
    ) {
        return Action::Notice(reason.into());
    }
    // Views that replace the screen hide the workflow; its state is kept.
    if matches!(item, 0..=3 | 8 | 9 | 13..=15) {
        nav.workflow_visible = false;
    }
    match item {
        17 => {
            nav.close_menu();
            return Action::OpenWorkflow;
        }
        0 => {
            nav.close_menu();
            if nav.has_session {
                nav.editor.map.active = false;
                nav.editor.focus = super::vim::Focus::Terminal;
                nav.inspector.main_agent = None;
                nav.inspector.open = false;
                nav.set_mode(if nav.vim { Mode::Normal } else { Mode::Insert });
                return Action::Live;
            }
        }
        1..=3 => {
            if nav.vim {
                nav.ux.menu = None;
                return super::vim::command(
                    nav,
                    match item {
                        1 => "activity",
                        2 => "agents",
                        _ => "tools",
                    },
                );
            }
            nav.editor.map.active = false;
            nav.ux.menu = None;
            nav.inspector.main_agent = None;
            nav.inspector.main_raw = false;
            nav.inspector.open = true;
            nav.inspector.reset_tab(match item {
                1 => 4,
                2 => 2,
                _ => 0,
            });
            nav.set_mode(Mode::Inspect);
        }
        4 => {
            nav.close_menu();
            nav.copy_mode = true;
            return Action::ToggleCopy;
        }
        5 => nav.open_settings(),
        6 => {
            nav.open_project_form();
        }
        7 => return Action::RefreshProviders,
        8 => {
            nav.close_menu();
            return Action::New;
        }
        9 => {
            nav.close_menu();
            return Action::ResumeSession;
        }
        10 => {
            nav.close_menu();
            return Action::Interrupt;
        }
        11 => {
            nav.close_menu();
            return Action::Stop;
        }
        13 => {
            nav.close_menu();
            nav.editor.map.command("");
            nav.set_mode(Mode::Normal);
        }
        14 | 15 => {
            if nav.vim {
                nav.ux.menu = None;
                return super::vim::command(nav, if item == 14 { "skills" } else { "knowledge" });
            }
            nav.ux.menu = None;
            nav.editor.map.active = false;
            nav.inspector.main_agent = None;
            nav.inspector.open = true;
            nav.inspector.reset_tab(if item == 14 { 1 } else { 3 });
            nav.editor.focus = super::vim::Focus::List;
            nav.set_mode(if nav.vim { Mode::Normal } else { Mode::Inspect });
        }
        16 => {
            nav.close_menu();
            if nav.editor.map.active {
                nav.editor
                    .map
                    .key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE), 24);
            } else if nav.inspector.main_agent.is_some() {
                nav.inspector.main_raw = !nav.inspector.main_raw;
            } else {
                nav.inspector.raw = !nav.inspector.raw;
            }
        }
        12 => {
            nav.close_menu();
            return Action::Quit;
        }
        _ => {}
    }
    Action::None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_client_fits_the_home_settings_rows() {
        for provider in Provider::ALL {
            assert!(
                provider.client().settings().len() <= HOME_SETTINGS,
                "{} needs a taller Home project panel",
                provider.name()
            );
        }
    }
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    #[test]
    fn direct_input_preserves_tab_escape_and_interrupt_and_menu_restores_focus() {
        let mut nav = Navigation::default();
        nav.set_mode(Mode::Insert);
        nav.has_session = true;
        for event in [
            key(KeyCode::Tab),
            key(KeyCode::Esc),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            assert_eq!(nav.key(event, 24), Action::Forward(event));
        }
        nav.key(super::super::shortcuts::event('e'), 24);
        assert_eq!(nav.ux.menu, Some(0));
        assert_eq!(nav.key(key(KeyCode::Char('x')), 24), Action::None);
        assert_eq!(nav.ux.menu, Some(0));
        nav.key(super::super::shortcuts::event('e'), 24);
        assert!(nav.ux.menu.is_none());
        assert_eq!(nav.mode(), Mode::Insert);
        nav.key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL), 24);
        assert_eq!(
            nav.key(super::super::shortcuts::event('e'), 24),
            Action::Forward(super::super::shortcuts::event('e'))
        );
        assert!(nav.ux.menu.is_none());
    }
    #[test]
    fn alternative_reserved_keys_and_form_input_do_not_reach_provider() {
        let mut nav = Navigation::default();
        nav.set_mode(Mode::Insert);
        nav.menu_key = 'j';
        nav.help_key = 'k';
        assert_eq!(
            nav.key(super::super::shortcuts::event('e'), 24),
            Action::Forward(super::super::shortcuts::event('e'))
        );
        nav.key(super::super::shortcuts::event('j'), 24);
        assert!(nav.ux.menu.is_some());
        nav.ux.setup.form = Some(String::new());
        nav.key(key(KeyCode::Char('/')), 24);
        nav.key(key(KeyCode::Char('x')), 24);
        assert_eq!(
            nav.key(key(KeyCode::Enter), 24),
            Action::ChangeProject("/x".into())
        );
        nav.close_form(); // The host closes the form after a successful project change.
        nav.key(super::super::shortcuts::event('j'), 24);
        assert!(nav.ux.menu.is_none());
        nav.key(super::super::shortcuts::event('k'), 24);
        assert!(nav.help);
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    #[test]
    fn inspecting_before_start_returns_to_startup_and_enter_starts() {
        for exit in [KeyCode::Esc, KeyCode::Tab, KeyCode::BackTab] {
            let mut nav = Navigation::default();
            nav.key(super::super::shortcuts::event('e'), 24);
            nav.key(key(KeyCode::Down), 24);
            nav.key(key(KeyCode::Enter), 24);
            assert_eq!(nav.mode(), Mode::Inspect);
            nav.key(key(exit), 24);
            assert_eq!(nav.mode(), Mode::Overview, "exit={exit:?}");
            assert!(!nav.inspector.open);
            assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::Open);
        }
    }
}

#[cfg(test)]
mod form_regressions {
    use super::*;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    #[test]
    fn startup_arrows_follow_focus_in_both_profiles_and_do_not_change_other_rows() {
        for vim in [false, true] {
            let mut nav = Navigation::default();
            nav.vim = vim;
            use super::super::provider::Provider;
            assert_eq!(nav.ux.startup_focus, 0);
            assert_eq!(nav.key(key(KeyCode::Right), 24), Action::None);
            // Codex: Approval (6) and Files (5) sit between Assistant and Start.
            nav.key(key(KeyCode::Up), 24);
            assert_eq!(nav.ux.startup_focus, 6);
            assert_eq!(
                nav.key(key(KeyCode::Right), 24),
                Action::CycleLaunch(1, true)
            );
            assert_eq!(
                nav.key(key(KeyCode::Left), 24),
                Action::CycleLaunch(1, false)
            );
            nav.key(key(KeyCode::Up), 24);
            assert_eq!(nav.ux.startup_focus, 5);
            assert_eq!(
                nav.key(key(KeyCode::Char('l')), 24),
                Action::CycleLaunch(0, true)
            );
            assert_eq!(
                nav.key(key(KeyCode::Enter), 24),
                Action::CycleLaunch(0, true)
            );
            nav.key(key(KeyCode::Up), 24);
            assert_eq!(nav.ux.startup_focus, 1);
            assert_eq!(
                nav.key(key(KeyCode::Right), 24),
                Action::Select(Provider::Claude)
            );
            nav.key(key(KeyCode::Char('2')), 24);
            assert_eq!(nav.ux.startup_focus, 0);
            assert_eq!(nav.key(key(KeyCode::Left), 24), Action::None);
            nav.key(key(KeyCode::Char('1')), 24);
            assert_eq!(nav.ux.startup_focus, 1);
            nav.key(key(KeyCode::Char('k')), 24);
            assert_eq!(nav.ux.startup_focus, 1);
            nav.key(key(KeyCode::Char('j')), 24);
            nav.key(key(KeyCode::Char('2')), 24);
            assert_eq!(nav.ux.startup_focus, 0);
            for expected in [2, 3, 4, 7, 1, 5, 6, 0] {
                nav.key(key(KeyCode::Tab), 24);
                assert_eq!(nav.ux.startup_focus, expected);
            }
            // Claude has a single permission row.
            nav.provider = Provider::Claude;
            nav.ux.startup_focus = 1;
            nav.key(key(KeyCode::Down), 24);
            assert_eq!(nav.ux.startup_focus, 5);
            assert_eq!(
                nav.key(key(KeyCode::Right), 24),
                Action::CycleLaunch(2, true)
            );
            nav.key(key(KeyCode::Down), 24);
            assert_eq!(nav.ux.startup_focus, 0);
            nav.key(key(KeyCode::BackTab), 24);
            assert_eq!(nav.ux.startup_focus, 5);
        }
    }
    #[test]
    fn recent_sessions_follow_actions_and_enter_resumes_the_focused_row() {
        use crate::features::agent_session::Recent;
        for vim in [false, true] {
            let mut nav = Navigation::default();
            nav.vim = vim;
            // Without sessions, 3 does nothing.
            nav.key(key(KeyCode::Char('3')), 24);
            assert_eq!(nav.ux.startup_focus, 0);
            nav.ux.recent = vec![
                Recent::sample("a", "/work/a", true, false),
                Recent::sample("b", "/work/b", false, false),
            ];
            nav.key(key(KeyCode::Char('3')), 24);
            assert_eq!(nav.ux.startup_focus, SESSION_FOCUS);
            assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::ResumeRecent(0));
            nav.key(key(KeyCode::Char('j')), 24);
            assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::ResumeRecent(1));
            // The last row stops Down; Tab wraps back to Assistant.
            nav.key(key(KeyCode::Down), 24);
            assert_eq!(nav.ux.startup_focus, SESSION_FOCUS + 1);
            nav.key(key(KeyCode::Tab), 24);
            assert_eq!(nav.ux.startup_focus, 1);
            nav.ux.startup_focus = SESSION_FOCUS;
            nav.key(key(KeyCode::Char('k')), 24);
            assert_eq!(nav.ux.startup_focus, 7);
            assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::OpenWorkflow);
            nav.ux.startup_focus = SESSION_FOCUS + 1;
            nav.key(key(KeyCode::Char('2')), 24);
            assert_eq!(nav.ux.startup_focus, 0);
        }
    }
    #[test]
    fn settings_only_apply_on_enter_and_escape_discards_without_switching_profile() {
        for vim in [false, true] {
            let mut nav = Navigation::default();
            nav.vim = vim;
            nav.ux.startup_focus = 3;
            nav.open_settings();
            for _ in 0..3 {
                nav.key(key(KeyCode::Tab), 24);
            }
            assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::CycleSetting(3));
            assert_eq!(nav.vim, vim);
            assert_eq!(
                nav.key(key(KeyCode::Char('h')), 24),
                Action::CycleSettingBack(3)
            );
            assert_eq!(
                nav.key(key(KeyCode::Char('l')), 24),
                Action::CycleSetting(3)
            );
            nav.key(key(KeyCode::Char('k')), 24);
            assert_eq!(nav.ux.setup.settings, Some(2));
            nav.key(key(KeyCode::Char('j')), 24);
            assert_eq!(nav.ux.setup.settings, Some(3));
            nav.key(key(KeyCode::Tab), 24);
            assert_eq!(nav.key(key(KeyCode::Right), 24), Action::None);
            assert_eq!(nav.key(key(KeyCode::Left), 24), Action::None);
            assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::ApplySettings);
            nav.key(key(KeyCode::Esc), 24);
            assert!(nav.ux.setup.settings.is_none());
            assert_eq!(nav.vim, vim);
            assert_eq!(nav.ux.startup_focus, 3);
            assert!(nav.ux.menu.is_none());
        }
    }
    #[test]
    fn unicode_path_editing_and_paste_preserve_character_boundaries() {
        let mut nav = Navigation::default();
        nav.project_path = "/tmp/界ab".into();
        nav.ux.startup_focus = 2;
        nav.open_project_form();
        assert_eq!(nav.ux.setup.form_cursor, nav.project_path.len());
        nav.key(key(KeyCode::Left), 24);
        nav.key(key(KeyCode::Left), 24);
        nav.ux.setup.insert_path("ž");
        assert_eq!(nav.ux.setup.form.as_deref(), Some("/tmp/界žab"));
        nav.key(key(KeyCode::Backspace), 24);
        nav.key(key(KeyCode::Delete), 24);
        assert_eq!(nav.ux.setup.form.as_deref(), Some("/tmp/界b"));
        nav.key(key(KeyCode::Home), 24);
        nav.key(key(KeyCode::Delete), 24);
        nav.ux.setup.insert_path("/");
        nav.key(key(KeyCode::End), 24);
        assert_eq!(
            nav.key(key(KeyCode::Enter), 24),
            Action::ChangeProject("/tmp/界b".into())
        );
        let cursor = nav.ux.setup.form_cursor;
        nav.ux.setup.form_error = Some("Invalid directory".into());
        nav.open_help();
        nav.key(key(KeyCode::Esc), 24);
        assert_eq!(nav.ux.setup.form_cursor, cursor);
        assert_eq!(
            nav.ux.setup.form_error.as_deref(),
            Some("Invalid directory")
        );
        nav.key(key(KeyCode::Esc), 24);
        assert!(nav.ux.setup.form.is_none());
        assert!(nav.ux.menu.is_none());
        assert_eq!(nav.ux.startup_focus, 2);
    }
}
