//! Vim keymap v2: mode, focus and read-only content are independent.
use super::{
    input::{Action, Inspector, Navigation},
    ui::{self, Mode},
    vim_text::Text,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    widgets::{Clear, Paragraph},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Focus {
    #[default]
    Terminal,
    List,
    Detail,
}
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Prefix {
    #[default]
    None,
    Window,
    Escape,
    Leader,
    G,
    Yank,
    Register,
    RegisterPlus,
    BracketNext,
    BracketPrevious,
}
#[derive(Clone)]
struct Location {
    inspector: Inspector,
    focus: Focus,
    detail: Text,
    detail_key: String,
}
#[derive(Default)]
pub(crate) struct Workspace {
    pub focus: Focus,
    pub map: super::map::Map,
    previous: Focus,
    prefix: Prefix,
    count: usize,
    window_count: usize,
    pub terminal: Text,
    detail: Text,
    pub command: Option<String>,
    search_input: Option<String>,
    query: String,
    pub notice: String,
    register: String,
    system_register: bool,
    history: Vec<String>,
    history_index: usize,
    back: Vec<Location>,
    forward: Vec<Location>,
    regions: [Rect; 3],
    maximized: Option<Focus>,
    max_width: bool,
    height: u16,
    width: u16,
    detail_key: String,
    paste_preview: bool,
    pub window_prefix: char,
    pub escape_prefix: char,
    pub leader: char,
    /// Keys pressed inside the leader tree so far (empty at the top level).
    which_path: Vec<char>,
    which_since: Option<std::time::Instant>,
    /// Hides the agent list beside the assistant terminal (`:agentbar`).
    pub hide_agents: bool,
}
const COMMANDS: &[&str] = &[
    "map",
    "connections",
    "activity",
    "agents",
    "tools",
    "skills",
    "knowledge",
    "terminal",
    "menu",
    "new",
    "settings",
    "help",
    "raw",
    "theme reload",
    "close",
    "q",
    "qa",
    "q!",
    "stop",
    "paste",
    "agentbar",
];
impl Workspace {
    pub fn configured(window: char, escape: char, leader: char) -> Self {
        Self {
            window_prefix: window,
            escape_prefix: escape,
            leader,
            ..Self::default()
        }
    }
    pub fn guidance_reserved(&self) -> bool {
        self.command.is_some()
            || self.search_input.is_some()
            || self.prefix != Prefix::None
            || self.paste_preview
    }
    pub fn startup_navigation(&self) -> bool {
        self.command.is_none()
            && self.search_input.is_none()
            && self.prefix == Prefix::None
            && self.count == 0
    }
    pub fn cancel_prefix(&mut self) {
        self.prefix = Prefix::None;
        self.count = 0;
        self.which_path.clear();
        self.which_since = None;
    }
    pub fn edit_paste(&mut self, text: &str) -> bool {
        if let Some(input) = self.command.as_mut().or(self.search_input.as_mut()) {
            input.extend(
                text.chars()
                    .filter(|c| !c.is_control())
                    .take(4096usize.saturating_sub(input.len())),
            );
            true
        } else {
            false
        }
    }
    pub fn needs_terminal_snapshot(&self, nav: &Navigation) -> bool {
        nav.vim
            && nav.mode() != Mode::Insert
            && self.terminal.lines.iter().all(|s| s.trim().is_empty())
    }
    pub fn pty_size(&self, area: Rect, inspect: bool) -> (u16, u16) {
        let main = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2));
        let [terminal, _] = super::windows::work(
            main,
            inspect,
            self.maximized.unwrap_or(self.focus) == Focus::Terminal,
            self.maximized.is_some() && !self.max_width,
            if self.height == 0 { 30 } else { self.height },
        );
        let rect = if terminal.width == 0 { main } else { terminal };
        let bar = crate::features::agent_details::agent_bar::columns(rect.width, !self.hide_agents);
        (
            rect.height.saturating_sub(2).max(1),
            rect.width.saturating_sub(2 + bar).max(1),
        )
    }
    pub fn in_terminal_region(&self, position: ratatui::layout::Position) -> bool {
        self.regions[Focus::Terminal as usize].contains(position)
    }
    /// The 0-based cell inside the assistant view under a mouse position.
    pub fn terminal_cell(&self, position: ratatui::layout::Position) -> (u16, u16) {
        let inner =
            ratatui::widgets::Block::bordered().inner(self.regions[Focus::Terminal as usize]);
        (
            position
                .x
                .saturating_sub(inner.x)
                .min(inner.width.saturating_sub(1)),
            position
                .y
                .saturating_sub(inner.y)
                .min(inner.height.saturating_sub(1)),
        )
    }
    pub fn text_area(&self) -> Rect {
        let mut inner =
            ratatui::widgets::Block::bordered().inner(self.regions[self.focus as usize]);
        if self.focus == Focus::Terminal {
            let bar = crate::features::agent_details::agent_bar::columns(
                self.regions[0].width,
                !self.hide_agents,
            );
            inner.width = inner.width.saturating_sub(bar);
        }
        inner
    }
    pub fn active_rows(&self) -> u16 {
        if self.map.active {
            return self.map.active_rows();
        }
        self.regions[self.focus as usize]
            .height
            .saturating_sub(2)
            .max(1)
    }
    fn text(&mut self) -> &mut Text {
        if self.focus == Focus::Terminal {
            &mut self.terminal
        } else {
            &mut self.detail
        }
    }
    fn save(&mut self, inspector: &Inspector) {
        if self.back.len() >= 128 {
            self.back.remove(0);
        }
        self.back.push(Location {
            inspector: inspector.clone(),
            focus: self.focus,
            detail: self.detail.clone(),
            detail_key: self.detail_key.clone(),
        });
        self.forward.clear();
    }
    fn travel(&mut self, inspector: &mut Inspector, forward: bool) {
        let stack = if forward {
            &mut self.forward
        } else {
            &mut self.back
        };
        if let Some(location) = stack.pop() {
            let old = Location {
                inspector: inspector.clone(),
                focus: self.focus,
                detail: self.detail.clone(),
                detail_key: self.detail_key.clone(),
            };
            *inspector = location.inspector;
            self.focus = location.focus;
            self.detail = location.detail;
            if forward {
                self.back.push(old);
            } else {
                self.forward.push(old);
            }
            self.detail_key = location.detail_key;
        }
    }
    fn focus(&mut self, focus: Focus) {
        if focus != self.focus {
            self.previous = self.focus;
            self.focus = focus;
        }
    }
    fn status(&self, nav_mode: Mode, form: bool, form_insert: bool) -> String {
        let mode = if self.command.is_some() {
            "COMMAND"
        } else if self.search_input.is_some() {
            "SEARCH"
        } else if form {
            if form_insert { "INSERT" } else { "NORMAL" }
        } else if let Some((_, _, line)) = self.terminal.anchor.or(self.detail.anchor) {
            if line { "V-LINE" } else { "VISUAL" }
        } else if nav_mode == Mode::Insert {
            "TERMINAL"
        } else {
            "NORMAL"
        };
        let prefix = match self.prefix {
            Prefix::Window => "Ctrl+w …",
            Prefix::Escape => "Ctrl+\\ …",
            Prefix::Leader => "",
            Prefix::G => "g …",
            Prefix::Yank => "y …",
            Prefix::Register => "\" …",
            Prefix::RegisterPlus => "\"+ …",
            Prefix::BracketNext => "] …",
            Prefix::BracketPrevious => "[ …",
            Prefix::None => "",
        };
        let prefix = match self.prefix {
            Prefix::Window => format!(
                "Ctrl+{} …",
                if self.window_prefix == '\0' {
                    'w'
                } else {
                    self.window_prefix.to_ascii_lowercase()
                }
            ),
            Prefix::Escape => format!(
                "Ctrl+{} …",
                if self.escape_prefix == '\0' {
                    '\\'
                } else {
                    self.escape_prefix
                }
            ),
            Prefix::Leader => {
                let mut path = vec![super::guidance::leader(self.leader)];
                path.extend(self.which_path.iter().map(char::to_string));
                format!(
                    "{} … {}",
                    path.join(" "),
                    super::keymap::leader(self.leader).summary(&self.which_path)
                )
            }
            _ => prefix.into(),
        };
        format!(
            "{mode} · Vim v2 · {prefix} {} {}",
            if self.count > 0 {
                self.count.to_string()
            } else {
                String::new()
            },
            self.notice
        )
    }
}
fn ctrl(key: KeyEvent, ch: char) -> bool {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return false;
    }
    match key.code {
        KeyCode::Char(actual) => {
            actual.to_ascii_lowercase() == ch
                || matches!(
                    (ch, actual),
                    ('\\', '4') | (']', '5') | ('^', '6') | ('_', '7')
                )
        }
        _ => false,
    }
}
/// The workspace part of `Navigation::open_chat` for the live terminal.
pub(crate) fn focus_terminal(nav: &mut Navigation) {
    nav.editor.maximized = None;
    nav.editor.focus(Focus::Terminal);
    nav.editor.terminal = Text::default();
}
/// A recorded chat takes the whole workspace so it can be read and scrolled.
pub(crate) fn focus_chat(nav: &mut Navigation) {
    nav.editor.focus(Focus::Detail);
    nav.editor.maximized = Some(Focus::Detail);
    nav.editor.max_width = false;
    nav.editor.detail = Text::default();
    nav.editor.detail_key.clear();
}
fn normal(nav: &mut Navigation) {
    nav.set_mode(if !nav.has_session && nav.editor.focus == Focus::Terminal {
        Mode::Overview
    } else {
        Mode::Normal
    });
}
fn close(nav: &mut Navigation) -> Action {
    if nav.editor.map.active {
        nav.editor.map.window('c');
        return Action::None;
    }
    if nav.editor.focus != Focus::Terminal || nav.inspector.open {
        nav.editor.save(&nav.inspector);
        if nav.editor.focus == Focus::Detail {
            nav.inspector.main_agent = None;
            nav.inspector.raw = false;
            nav.editor.focus(Focus::List);
        } else {
            nav.inspector.open = false;
            nav.editor.focus(Focus::Terminal);
        }
        nav.editor.maximized = None;
        normal(nav);
        Action::None
    } else {
        Action::Notice("The last workspace window stays open".into())
    }
}
pub(crate) fn command(nav: &mut Navigation, input: &str) -> Action {
    let input = input.trim();
    nav.editor.notice.clear();
    if input == "map" || input.starts_with("map ") || input == "connections" {
        nav.editor.map.command(if input == "connections" {
            "connections"
        } else {
            input.strip_prefix("map").unwrap().trim()
        });
        nav.editor.focus = Focus::List;
        normal(nav);
        return Action::None;
    }
    match input {
        "activity" | "agents" | "tools" | "skills" | "knowledge" => {
            nav.editor.map.active = false;
            nav.editor.save(&nav.inspector);
            nav.inspector.main_agent = None;
            nav.inspector.open = true;
            nav.inspector.reset_tab(match input {
                "activity" => 4,
                "agents" => 2,
                "skills" => 1,
                "knowledge" => 3,
                _ => 0,
            });
            nav.editor.focus(Focus::List);
            nav.editor.maximized = None;
            normal(nav);
            Action::None
        }
        "agentbar" => {
            nav.editor.hide_agents = !nav.editor.hide_agents;
            nav.editor.notice = if nav.editor.hide_agents {
                "Agent list hidden. :agentbar shows it."
            } else {
                "Agent list shown beside the terminal (needs a wide window)."
            }
            .into();
            Action::None
        }
        "terminal" => {
            nav.editor.map.active = false;
            if !nav.has_session {
                nav.inspector.open = false;
            }
            nav.editor.save(&nav.inspector);
            nav.editor.focus(Focus::Terminal);
            nav.editor.maximized = None;
            normal(nav);
            Action::None
        }
        "menu" => {
            nav.open_menu();
            Action::None
        }
        "workflow" => Action::OpenWorkflow,
        "new" => Action::New,
        "settings" => {
            nav.open_settings();
            Action::None
        }
        "help" => {
            nav.open_help();
            Action::None
        }
        "raw" => {
            if nav.editor.focus == Focus::Detail {
                nav.editor.save(&nav.inspector);
                if nav.inspector.main_agent.is_some() {
                    nav.inspector.main_raw = !nav.inspector.main_raw;
                } else {
                    nav.inspector.raw = !nav.inspector.raw;
                }
                nav.editor.detail_key.clear();
                nav.editor.detail = Text::default();
            } else {
                nav.editor.notice = "Raw data is available in the detail view".into();
            }
            Action::None
        }
        "theme reload" => Action::ReloadTheme,
        "close" => close(nav),
        "q" | "q!" if nav.editor.focus != Focus::Terminal || nav.inspector.open => close(nav),
        "q" | "qa" | "q!" => {
            if input == "q!" {
                nav.editor.notice = "q! does not bypass process termination confirmation".into();
            }
            Action::Quit
        }
        "stop" => Action::Stop,
        "paste" if nav.editor.focus == Focus::Terminal && nav.has_session && nav.process_active => {
            if nav.editor.register.lines().count() > 1 || nav.editor.register.ends_with('\n') {
                nav.editor.paste_preview = true;
                Action::None
            } else {
                Action::Paste(nav.editor.register.clone())
            }
        }
        "paste" => Action::Notice("Paste is only available in the live terminal window".into()),
        _ => Action::Notice(format!("Unknown command: {input}")),
    }
}
pub(crate) fn handle(nav: &mut Navigation, key: KeyEvent, rows: u16) -> Action {
    if nav.editor.map.active && nav.editor.map.editing() {
        return nav.editor.map.key(key, rows).into();
    }
    let window = if nav.editor.window_prefix == '\0' {
        'w'
    } else {
        nav.editor.window_prefix
    };
    let escape = if nav.editor.escape_prefix == '\0' {
        '\\'
    } else {
        nav.editor.escape_prefix
    };
    let leader = if nav.editor.leader == '\0' {
        ' '
    } else {
        nav.editor.leader
    };
    if nav.editor.paste_preview {
        nav.editor.paste_preview = false;
        return if key.code == KeyCode::Enter && key.kind == KeyEventKind::Press {
            Action::Paste(nav.editor.register.clone())
        } else {
            Action::None
        };
    }
    if nav.editor.command.is_some() || nav.editor.search_input.is_some() {
        let searching = nav.editor.search_input.is_some();
        if key.code == KeyCode::Esc || ctrl(key, 'c') {
            nav.editor.command = None;
            nav.editor.search_input = None;
            return Action::None;
        }
        if key.code == KeyCode::Enter {
            if searching {
                let query = nav.editor.search_input.take().unwrap();
                if !query.is_empty() {
                    nav.editor.query = query;
                }
                let query = nav.editor.query.clone();
                search(nav, &query, false);
                return Action::None;
            }
            let input = nav.editor.command.take().unwrap();
            if !input.is_empty() {
                if nav.editor.history.len() >= 128 {
                    nav.editor.history.remove(0);
                }
                nav.editor.history.push(input.clone());
                nav.editor.history_index = nav.editor.history.len();
            }
            return command(nav, &input);
        }
        if !searching && matches!(key.code, KeyCode::Up | KeyCode::Down) {
            nav.editor.history_index = if key.code == KeyCode::Up {
                nav.editor.history_index.saturating_sub(1)
            } else {
                (nav.editor.history_index + 1).min(nav.editor.history.len())
            };
            nav.editor.command = Some(
                nav.editor
                    .history
                    .get(nav.editor.history_index)
                    .cloned()
                    .unwrap_or_default(),
            );
            return Action::None;
        }
        let input = if searching {
            nav.editor.search_input.as_mut().unwrap()
        } else {
            nav.editor.command.as_mut().unwrap()
        };
        match key.code {
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Tab if !searching => {
                if let Some(found) = COMMANDS.iter().find(|c| c.starts_with(input.as_str())) {
                    *input = (*found).into();
                }
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && input.len() < 4096 =>
            {
                input.push(ch);
            }
            _ => {}
        }
        return Action::None;
    }
    let terminal = nav.mode() == Mode::Insert;
    let prefix = std::mem::take(&mut nav.editor.prefix);
    if prefix == Prefix::Escape {
        // Ctrl+n alone leaves TERMINAL, so the escape prefix delivers it.
        if ctrl(key, 'n') {
            return Action::Forward(key);
        }
        return Action::Keys(vec![
            KeyEvent::new(KeyCode::Char(escape), KeyModifiers::CONTROL),
            key,
        ]);
    }
    if prefix == Prefix::Window {
        if key.code == KeyCode::Esc {
            nav.editor.count = 0;
            return Action::None;
        }
        if terminal && key.code == KeyCode::Char('.') {
            return Action::Bytes(vec![(window as u8) & 31]);
        }
        if terminal && ctrl(key, escape) {
            return Action::Bytes(vec![(escape as u8) & 31]);
        }
        if key.code == KeyCode::Char('N') {
            nav.set_mode(Mode::Normal);
            nav.editor.terminal.lines.clear();
            return Action::None;
        }
        nav.set_mode(Mode::Normal);
        return window_action(nav, key);
    }
    if terminal {
        if ctrl(key, 'n') {
            nav.set_mode(Mode::Normal);
            nav.editor.terminal.lines.clear();
            return Action::None;
        }
        if ctrl(key, window) {
            nav.editor.prefix = Prefix::Window;
            return Action::None;
        }
        // Legacy terminals decode Ctrl+backslash as Ctrl+4.
        if ctrl(key, escape) || (escape == '\\' && ctrl(key, '4')) {
            nav.editor.prefix = Prefix::Escape;
            return Action::None;
        }
        return Action::Forward(key);
    }
    // The recorded chat promises "[Esc] back": to the map when opened from it.
    if key.code == KeyCode::Esc
        && prefix == Prefix::None
        && nav.editor.focus == Focus::Detail
        && nav.inspector.main_agent.is_some()
        && nav.editor.text().anchor.is_none()
    {
        if nav.inspector.main_raw {
            return command(nav, "raw");
        }
        if !nav.leave_chat() {
            return close(nav);
        }
        return Action::None;
    }
    if key.code == KeyCode::Esc || ctrl(key, 'c') {
        nav.editor.cancel_prefix();
        nav.editor.text().anchor = None;
        nav.editor.system_register = false;
        return Action::None;
    }
    if prefix == Prefix::Leader {
        let keymap = super::keymap::leader(leader);
        let mut path = std::mem::take(&mut nav.editor.which_path);
        let outcome = match key.code {
            KeyCode::Backspace => {
                // Up one level; at the top level this simply cancels.
                if path.pop().is_some() {
                    nav.editor.which_path = path;
                    nav.editor.prefix = Prefix::Leader;
                } else {
                    nav.editor.which_since = None;
                }
                return Action::None;
            }
            KeyCode::Char(ch) => match keymap.press(&mut path, ch) {
                whichkey::Step::Action(action) => Some(*action),
                whichkey::Step::Group => {
                    nav.editor.which_path = path;
                    nav.editor.prefix = Prefix::Leader;
                    return Action::None;
                }
                whichkey::Step::Unknown => None,
            },
            _ => None,
        };
        nav.editor.which_since = None;
        return match outcome {
            Some("copy") => Action::ToggleCopy,
            Some(name) => command(nav, name),
            None => Action::Notice(format!(
                "No such key after {}; press it again to see the choices",
                super::guidance::leader(leader)
            )),
        };
    }
    if prefix == Prefix::Register {
        if key.code == KeyCode::Char('+') {
            nav.editor.prefix = Prefix::RegisterPlus;
        }
        return Action::None;
    }
    if prefix == Prefix::RegisterPlus {
        nav.editor.system_register = true;
        return handle(nav, key, rows);
    }
    if ctrl(key, window) {
        nav.editor.prefix = Prefix::Window;
        nav.editor.window_count = nav.editor.count.max(1);
        nav.editor.count = 0;
        return Action::None;
    }
    // The same window keys as the Neovim setup; TERMINAL has already forwarded them.
    if let Some(direction) = ['h', 'j', 'k', 'l'].into_iter().find(|ch| ctrl(key, *ch)) {
        nav.editor.count = 0;
        return window_action(
            nav,
            KeyEvent::new(KeyCode::Char(direction), KeyModifiers::NONE),
        );
    }
    if nav.editor.map.active && key.code != KeyCode::Char(':') {
        return nav.editor.map.key(key, rows).into();
    }
    if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
        let next = if key.code == KeyCode::BackTab {
            'W'
        } else {
            'w'
        };
        nav.editor.count = 0;
        return window_action(nav, KeyEvent::new(KeyCode::Char(next), KeyModifiers::NONE));
    }
    if ctrl(key, 'o') {
        nav.editor.travel(&mut nav.inspector, false);
        normal(nav);
        return Action::None;
    }
    if matches!(prefix, Prefix::BracketNext | Prefix::BracketPrevious) {
        if key.code == KeyCode::Char('h') {
            nav.editor
                .travel(&mut nav.inspector, prefix == Prefix::BracketNext);
            normal(nav);
        }
        return Action::None;
    }
    // Category keys apply in both record panes; terminal digits remain Vim counts.
    if nav.inspector.open
        && nav.editor.focus != Focus::Terminal
        && prefix == Prefix::None
        && nav.editor.count == 0
        && key.modifiers.is_empty()
    {
        if let KeyCode::Char(ch @ '1'..='5') = key.code {
            nav.editor.save(&nav.inspector);
            nav.inspector.main_agent = None;
            nav.inspector.main_raw = false;
            nav.inspector.reset_tab((ch as u8 - b'1') as usize);
            nav.editor.focus(Focus::List);
            return Action::None;
        }
        if matches!(key.code, KeyCode::Char('r' | 'R')) && nav.editor.focus == Focus::Detail {
            return command(nav, "raw");
        }
    }
    if let KeyCode::Char(ch @ '0'..='9') = key.code
        && (ch != '0' || nav.editor.count > 0)
    {
        nav.editor.count =
            (nav.editor.count.saturating_mul(10) + (ch as usize - '0' as usize)).min(100000);
        return Action::None;
    }
    let explicit = nav.editor.count > 0;
    let count = std::mem::take(&mut nav.editor.count).max(1);
    if prefix == Prefix::Yank {
        match key.code {
            KeyCode::Char('y') => {
                let text = nav.editor.text();
                text.anchor = Some((text.row, 0, true));
                text.row = text.row.saturating_add(count - 1);
                text.clamp();
            }
            KeyCode::Char('$') => {
                let text = nav.editor.text();
                text.anchor = Some((text.row, text.col, false));
                text.motion('$', 1, false);
            }
            _ => return Action::None,
        }
        return yank(nav);
    }
    if key.code == KeyCode::Char(leader) {
        nav.editor.prefix = Prefix::Leader;
        nav.editor.which_path.clear();
        nav.editor.which_since = Some(std::time::Instant::now());
        return Action::None;
    }
    match key.code {
        KeyCode::Char(':') => {
            nav.editor.command = Some(String::new());
            return Action::None;
        }
        KeyCode::Char('/') => {
            nav.editor.search_input = Some(String::new());
            return Action::None;
        }
        KeyCode::Char('?') => return command(nav, "help"),
        KeyCode::Char('q') if nav.editor.text().anchor.is_none() => return command(nav, "q"),
        KeyCode::Char(']') => {
            nav.editor.prefix = Prefix::BracketNext;
            return Action::None;
        }
        KeyCode::Char('[') => {
            nav.editor.prefix = Prefix::BracketPrevious;
            return Action::None;
        }
        KeyCode::Char('n' | 'N') => {
            let query = nav.editor.query.clone();
            let backwards = key.code == KeyCode::Char('N');
            for _ in 0..count.min(10000) {
                search(nav, &query, backwards);
            }
            return Action::None;
        }
        KeyCode::Char('i' | 'a') if nav.editor.text().anchor.is_some() => return Action::None,
        KeyCode::Char('i' | 'a') => {
            if nav.editor.focus == Focus::Terminal && nav.has_session && nav.process_active {
                nav.set_mode(Mode::Insert);
                nav.editor.terminal = Text::default();
                return Action::Live;
            }
            return Action::Notice(
                if nav.editor.focus == Focus::Terminal && nav.has_session {
                    "The process has ended; use :new or the menu"
                } else {
                    "This record is read-only"
                }
                .into(),
            );
        }
        KeyCode::Char('"') => {
            nav.editor.prefix = Prefix::Register;
            return Action::None;
        }
        KeyCode::Char('v' | 'V') if nav.editor.focus != Focus::List => {
            let text = nav.editor.text();
            text.anchor = Some((text.row, text.col, key.code == KeyCode::Char('V')));
            return Action::None;
        }
        KeyCode::Char('y') if nav.editor.focus != Focus::List => {
            if nav.editor.text().anchor.is_some() {
                return yank(nav);
            }
            nav.editor.prefix = Prefix::Yank;
            nav.editor.count = if explicit { count } else { 0 };
            return Action::None;
        }
        KeyCode::Enter if nav.editor.focus == Focus::Terminal => {
            return match (nav.has_session, nav.process_active) {
                (false, _) => Action::Open,
                (true, true) => Action::None,
                (true, false) => Action::Restart,
            };
        }
        KeyCode::Enter | KeyCode::Char('l') if nav.editor.focus == Focus::List => {
            nav.editor.save(&nav.inspector);
            nav.inspector.open_selected();
            if nav.inspector.expanded || nav.inspector.main_agent.is_some() {
                nav.editor.focus(Focus::Detail);
            }
            normal(nav);
            return Action::None;
        }
        KeyCode::Char('h') if nav.editor.focus == Focus::List => {
            nav.editor.save(&nav.inspector);
            nav.inspector.back();
            return Action::None;
        }
        KeyCode::Char('g') if prefix != Prefix::G => {
            nav.editor.prefix = Prefix::G;
            nav.editor.count = if explicit { count } else { 0 };
            return Action::None;
        }
        _ => {}
    }
    let motion = match key.code {
        KeyCode::Down => Some('j'),
        KeyCode::Up => Some('k'),
        KeyCode::Left => Some('h'),
        KeyCode::Right => Some('l'),
        KeyCode::Home => Some('g'),
        KeyCode::End => Some('G'),
        KeyCode::Char(ch @ ('h' | 'j' | 'k' | 'l' | '0' | '^' | '$' | 'w' | 'b' | 'e' | 'G')) => {
            Some(ch)
        }
        KeyCode::Char('g') if prefix == Prefix::G => Some('g'),
        _ => None,
    };
    let page = match key.code {
        KeyCode::Char('u' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some((key.code == KeyCode::Char('d'), rows as usize / 2))
        }
        KeyCode::Char('b' | 'f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some((key.code == KeyCode::Char('f'), rows as usize))
        }
        KeyCode::PageUp => Some((false, rows as usize)),
        KeyCode::PageDown => Some((true, rows as usize)),
        _ => None,
    };
    let (motion, count) = if let Some((down, amount)) = page {
        (
            Some(if down { 'j' } else { 'k' }),
            amount.max(1).saturating_mul(count),
        )
    } else {
        (motion, count)
    };
    if let Some(ch) = motion {
        if nav.editor.focus == Focus::List {
            let max = nav.inspector.event_count.saturating_sub(1);
            nav.inspector.selected = match ch {
                'j' => nav.inspector.selected.saturating_add(count).min(max),
                'k' => nav.inspector.selected.saturating_sub(count),
                'g' => {
                    if explicit {
                        count - 1
                    } else {
                        0
                    }
                }
                'G' => {
                    if explicit {
                        (count - 1).min(max)
                    } else {
                        max
                    }
                }
                _ => nav.inspector.selected,
            };
            nav.inspector.selected_event = None;
        } else {
            nav.editor.text().motion(ch, count, explicit);
        }
    }
    Action::None
}
fn yank(nav: &mut Navigation) -> Action {
    nav.editor.register = nav.editor.text().selected();
    nav.editor.text().anchor = None;
    if std::mem::take(&mut nav.editor.system_register) {
        Action::Clipboard(nav.editor.register.clone())
    } else {
        nav.editor.notice = format!("Copied to register · {} bytes", nav.editor.register.len());
        Action::None
    }
}
fn search(nav: &mut Navigation, query: &str, backwards: bool) {
    if nav.editor.focus == Focus::List {
        let count = nav.inspector.choices.len();
        for step in 1..=count {
            let index = if backwards {
                (nav.inspector.selected + count - step) % count
            } else {
                (nav.inspector.selected + step) % count
            };
            if tuikit::smart_contains(&nav.inspector.choices[index], query) {
                nav.inspector.selected = index;
                nav.inspector.selected_event = None;
                return;
            }
        }
        nav.editor.notice = "No match in the available list".into();
    } else if !nav.editor.text().search(query, backwards) {
        nav.editor.notice = "No match in the available snapshot".into();
    }
}
fn window_action(nav: &mut Navigation, key: KeyEvent) -> Action {
    if nav.editor.map.active {
        if let KeyCode::Char(ch) = key.code {
            if !matches!(ch, 'h' | 'j' | 'k' | 'l' | 'w' | 'W' | 'p' | 'c') {
                return Action::Notice("Unknown map window command".into());
            }
            nav.editor.map.window(ch);
        }
        nav.editor.focus = if nav.editor.map.detail {
            Focus::Detail
        } else {
            Focus::List
        };
        normal(nav);
        return Action::None;
    }
    let count = nav.editor.window_count.clamp(1, 100) as u16;
    nav.editor.window_count = 0;
    let current = nav.editor.focus;
    let visible = nav
        .editor
        .regions
        .iter()
        .enumerate()
        .filter(|(_, r)| r.width > 0 && r.height > 0)
        .map(|(i, _)| [Focus::Terminal, Focus::List, Focus::Detail][i])
        .collect::<Vec<_>>();
    match key.code {
        KeyCode::Char('c') => return close(nav),
        KeyCode::Char('_' | '|') => {
            nav.editor.maximized = Some(current);
            nav.editor.max_width = key.code == KeyCode::Char('|');
        }
        KeyCode::Char('=') => {
            nav.editor.maximized = None;
            nav.editor.height = 50;
            nav.editor.width = 50;
        }
        KeyCode::Char('+' | '-') => {
            let grow = (key.code == KeyCode::Char('+')) ^ (current == Focus::Terminal);
            let height = if nav.editor.height == 0 {
                30
            } else {
                nav.editor.height
            };
            nav.editor.height = if grow {
                height.saturating_add(count).min(85)
            } else {
                height.saturating_sub(count).max(15)
            };
        }
        KeyCode::Char('>' | '<') if current != Focus::Terminal => {
            let grow = (key.code == KeyCode::Char('>')) ^ (current == Focus::Detail);
            let width = if nav.editor.width == 0 {
                34
            } else {
                nav.editor.width
            };
            nav.editor.width = if grow {
                width.saturating_add(count).min(85)
            } else {
                width.saturating_sub(count).max(15)
            };
        }
        KeyCode::Char('p') => {
            if visible.contains(&nav.editor.previous) {
                nav.editor.focus(nav.editor.previous);
            }
        }
        KeyCode::Char('w' | 'W') => {
            if let Some(index) = visible.iter().position(|f| *f == current) {
                nav.editor.focus(
                    visible[(index
                        + if key.code == KeyCode::Char('W') {
                            visible.len() - 1
                        } else {
                            1
                        })
                        % visible.len()],
                );
            }
        }
        KeyCode::Char(ch @ ('h' | 'j' | 'k' | 'l')) => {
            let rect = nav.editor.regions[current as usize];
            let center = (
                rect.x as i32 + rect.width as i32 / 2,
                rect.y as i32 + rect.height as i32 / 2,
            );
            let candidate = visible
                .iter()
                .filter(|f| **f != current)
                .filter_map(|f| {
                    let r = nav.editor.regions[*f as usize];
                    let dx = r.x as i32 + r.width as i32 / 2 - center.0;
                    let dy = r.y as i32 + r.height as i32 / 2 - center.1;
                    let matches = match ch {
                        'h' => dx < 0 && dy.abs() < rect.height as i32,
                        'l' => dx > 0 && dy.abs() < rect.height as i32,
                        'j' => dy > 0,
                        'k' => dy < 0,
                        _ => false,
                    };
                    matches.then_some((dx.abs() + dy.abs(), *f))
                })
                .min_by_key(|(distance, _)| *distance);
            if let Some((_, focus)) = candidate {
                nav.editor.focus(focus);
            }
        }
        _ => {
            return Action::Notice(
                "Unknown window command; the key was not sent to the assistant".into(),
            );
        }
    }
    normal(nav);
    Action::None
}

fn footer_accent(label: &str, theme: &super::theme::Theme) -> ratatui::style::Color {
    match label {
        "TERMINAL" | "INSERT" => theme.green,
        "VISUAL" | "V-LINE" => theme.pink,
        "COMMAND" | "SEARCH" => theme.yellow,
        _ => theme.blue,
    }
}

pub(crate) fn draw(
    frame: &mut Frame<'_>,
    view: ui::View<'_>,
    editor: &mut Workspace,
    controls: &super::ux::Controls,
    versions: &crate::clients::Versions,
) {
    let area = frame.area();
    if view.session.is_none() && !view.inspector.open {
        let status = editor.status(
            view.mode,
            controls.setup.form.is_some(),
            controls.setup.insert,
        );
        let blue = view.theme.blue;
        let help_key = super::shortcuts::label(view.config.ui.help_key);
        let view_mode = view.mode;
        let config = view.config;
        let theme = view.theme;
        let message = view.message;
        ui::draw_simple(frame, view, controls, versions);
        let area = frame.area();
        let (label, context) = status.split_once(" · ").unwrap_or((&status, ""));
        ui::footer::draw(
            frame,
            Rect::new(area.x, area.bottom().saturating_sub(2), area.width, 1),
            ui::footer::Footer {
                config,
                label,
                accent: footer_accent(label, theme),
                state: None,
                attention: None,
                context,
                message: if message.is_empty()
                    && (!editor.notice.is_empty() || editor.prefix != Prefix::None)
                {
                    context
                } else {
                    message
                },
            },
            theme,
        );
        let prompt = editor
            .command
            .as_ref()
            .map(|s| format!(":{s}▏"))
            .or_else(|| editor.search_input.as_ref().map(|s| format!("/{s}▏")))
            .unwrap_or_else(|| {
                format!(
                    "Enter starts · {} actions · : command · {} help",
                    super::guidance::leader(editor.leader),
                    help_key
                )
            });
        frame.render_widget(
            Paragraph::new(prompt).style(Style::new().fg(blue)),
            Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        );
        leader_popup(frame, editor, theme, view_mode);
        return;
    }
    let theme = view.theme;
    let main = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2));
    let narrow = area.width < 100 || area.height < 30;
    let detail_open = view.inspector.expanded || view.inspector.main_agent.is_some();
    let show_aux = view.inspector.open;
    if !show_aux && editor.focus != Focus::Terminal {
        editor.focus = Focus::Terminal;
    }
    if !detail_open && editor.focus == Focus::Detail {
        editor.focus = Focus::List;
    }
    let max = editor.maximized;
    let [terminal, auxiliary] = super::windows::work(
        main,
        show_aux,
        max.unwrap_or(editor.focus) == Focus::Terminal,
        max.is_some() && !editor.max_width,
        if editor.height == 0 {
            30
        } else {
            editor.height
        },
    );
    let session = view.session;
    frame.render_widget(Clear, main);
    editor.regions = [terminal, Rect::default(), Rect::default()];
    let highlight = Style::new().fg(theme.surface).bg(theme.blue);
    if terminal.width > 0 && terminal.height > 0 {
        let block = theme.block(
            format!(
                " Assistant terminal · {} · {} ",
                view.config
                    .launch
                    .cwd
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                view.config
                    .launch
                    .provider
                    .map(|p| p.program())
                    .unwrap_or("")
            ),
            editor.focus == Focus::Terminal,
        );
        let mut inner = block.inner(terminal);
        frame.render_widget(block, terminal);
        let bar = crate::features::agent_details::agent_bar::columns(
            terminal.width,
            !editor.hide_agents && session.is_some(),
        );
        if bar > 0 {
            inner.width -= bar;
            crate::features::agent_details::agent_bar::render(
                frame,
                Rect::new(inner.right(), inner.y, bar, inner.height),
                view.observation,
                session.is_some_and(|s| !s.state().active()),
                theme,
            );
        }
        if let Some(session) = session {
            if view.mode == Mode::Insert && editor.focus == Focus::Terminal {
                session.terminal.draw(frame, inner, true);
            } else {
                editor
                    .terminal
                    .paint(frame, inner, highlight, editor.focus == Focus::Terminal);
            }
        }
        if let Some(session) = session
            && !session.state().active()
            && inner.height > 0
        {
            ended_banner(frame, inner, session, theme);
        }
        if terminal.height > 1 {
            frame.render_widget(
                Paragraph::new(if view.mode == Mode::Insert {
                    " TERMINAL · input to assistant "
                } else {
                    if session.is_some_and(|s| s.state().active()) {
                        " NORMAL · View frozen · process continues "
                    } else {
                        " NORMAL · View frozen · process ended "
                    }
                }),
                Rect::new(
                    terminal.x + 1,
                    terminal.bottom() - 1,
                    terminal.width.saturating_sub(2),
                    1,
                ),
            );
        }
    }
    view.inspector.vim_layout = true;
    view.inspector.plain_language = true;
    view.inspector.narrow = narrow || (max.is_some() && editor.max_width);
    view.inspector.data_focused = if editor.max_width && max.is_some() {
        max == Some(Focus::Detail)
    } else {
        editor.focus == Focus::Detail
    };
    view.inspector.list_width = if editor.width == 0 { 34 } else { editor.width };
    if auxiliary.width > 0 && auxiliary.height > 0 {
        // The existing entity/timeline formatter supplies both the list and full data text.
        let saved_agent = view.inspector.main_agent.take();
        ui::render_inspector(
            frame,
            auxiliary,
            view.inspector,
            view.observation,
            theme,
            editor.focus != Focus::Terminal,
        );
        view.inspector.main_agent = saved_agent;
        let data = view.inspector.detail_rect.unwrap_or(auxiliary);
        editor.regions[1] = if view.inspector.narrow {
            if view.inspector.data_focused {
                Rect::default()
            } else {
                auxiliary
            }
        } else if detail_open {
            Rect::new(
                auxiliary.x,
                auxiliary.y,
                data.x.saturating_sub(auxiliary.x),
                auxiliary.height,
            )
        } else {
            auxiliary
        };
        editor.regions[2] =
            if detail_open && (!view.inspector.narrow || view.inspector.data_focused) {
                if view.inspector.narrow {
                    auxiliary
                } else {
                    data
                }
            } else {
                Rect::default()
            };
        if view.inspector.main_agent.is_some()
            && editor.regions[2].width > 0
            && let Some(observation) = view.observation
        {
            let region = editor.regions[2];
            ui::render_agent_progress(frame, region, view.inspector, observation, theme);
        }
        if editor.focus == Focus::Detail && editor.regions[2].width > 0 {
            let key = format!(
                "{}:{:?}:{}:{}:{}",
                view.inspector.tab,
                view.inspector.path,
                view.inspector.selected,
                view.inspector.raw,
                view.inspector.main_raw
            );
            if key != editor.detail_key {
                editor.detail = Text::default();
                editor.detail_key = key;
            }
            // Keep cursor/selection stable; details refresh only when no visual selection exists.
            if editor.detail.anchor.is_none() {
                editor.detail.set(view.inspector.text.clone());
            }
            let rect = editor.regions[2];
            let inner = if view.inspector.tab == 4 {
                Rect::new(
                    rect.x + 1,
                    rect.y + 3,
                    rect.width.saturating_sub(2),
                    rect.height.saturating_sub(4),
                )
            } else {
                ratatui::widgets::Block::bordered().inner(rect)
            };
            frame.render_widget(Clear, inner);
            editor.detail.paint(frame, inner, highlight, true);
        }
        let active = editor.regions[editor.focus as usize];
        if active.height > 0 && editor.focus != Focus::Terminal {
            frame.render_widget(
                Paragraph::new(format!(
                    " NORMAL · {} · active · read-only ",
                    if editor.focus == Focus::List {
                        "list"
                    } else {
                        "detail"
                    }
                )),
                Rect::new(
                    active.x + 1,
                    active.bottom() - 1,
                    active.width.saturating_sub(2),
                    1,
                ),
            );
        }
    }
    if narrow && editor.regions[editor.focus as usize].width == 0 {
        editor.focus = if auxiliary.width > 0 {
            if detail_open {
                Focus::Detail
            } else {
                Focus::List
            }
        } else {
            Focus::Terminal
        };
    }
    let status = Rect::new(area.x, area.bottom().saturating_sub(2), area.width, 1);
    let hints = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
    let mode_status = editor.status(
        view.mode,
        controls.setup.form.is_some(),
        controls.setup.insert,
    );
    let (label, context) = mode_status.split_once(" · ").unwrap_or((&mode_status, ""));
    let context = format!(
        "{context} {}{}",
        if max.is_some() { "MAXIMIZED · " } else { "" },
        theme.name
    );
    let (label, accent) = if view.copy_mode || view.inspector.main_agent.is_some() {
        ui::footer::mode(
            view.mode,
            view.copy_mode,
            view.inspector.main_agent.is_some(),
            theme,
        )
    } else {
        (label, footer_accent(label, theme))
    };
    let message = if !view.message.is_empty() {
        view.message
    } else if !editor.notice.is_empty() || editor.prefix != Prefix::None {
        &context
    } else if view.copy_mode {
        "Input paused; assistant continues"
    } else if view.inspector.main_agent.is_some() || editor.focus != Focus::Terminal {
        "Recorded activity · read-only"
    } else {
        ""
    };
    ui::footer::draw(
        frame,
        status,
        ui::footer::Footer {
            config: view.config,
            label,
            accent,
            state: view.session.map(|s| s.state()),
            attention: view
                .session
                .map(|s| s.observation.snapshot().attention.rollup()),
            context: &context,
            message,
        },
        theme,
    );
    let line = if let Some(input) = &editor.command {
        format!(":{input}▏")
    } else if let Some(input) = &editor.search_input {
        format!("/{input}▏")
    } else {
        format!(
            "{} actions · : command · / search · ? help · {} windows",
            super::guidance::leader(editor.leader),
            super::guidance::control(editor.window_prefix)
        )
    };
    frame.render_widget(Paragraph::new(theme.shortcuts(&line)), hints);
    if editor.paste_preview {
        let rect = Rect::new(
            area.x + area.width / 10,
            area.y + area.height / 4,
            area.width * 8 / 10,
            area.height / 2,
        );
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(format!(
                "Paste into the assistant? Enter confirms · Esc cancels\n{}",
                editor.register
            ))
            .block(theme.block(" Paste preview ", true)),
            rect,
        );
    }
    leader_popup(frame, editor, theme, view.mode);
    // Confirmation uses the same renderer and default-safe selection as the direct profile.
    if view.quit {
        view.inspector.vim_layout = false;
        ui::draw_simple(frame, view, controls, versions);
    }
}

/// The process is gone but its last screen stays readable; say so where the
/// user is looking and offer the way back.
fn ended_banner(
    frame: &mut Frame<'_>,
    area: Rect,
    session: &super::dispatch::Session,
    theme: &super::theme::Theme,
) {
    use crate::contracts::State;
    use ratatui::{
        style::Modifier,
        text::{Line, Span},
    };
    let program = session.provider().program();
    let (what, color) = match session.state() {
        State::Exited => (format!("{program} exited"), theme.yellow),
        State::Failed => (format!("{program} failed"), theme.red),
        State::Cancelled => (format!("{program} was stopped"), theme.yellow),
        _ => (format!("{program} is no longer running"), theme.yellow),
    };
    let next = if session.resumable_id().is_some() {
        "[Enter] Resume conversation"
    } else {
        "[Enter] Start again"
    };
    let line = Line::from(vec![
        Span::styled(
            format!(" ■ {what} · last screen kept "),
            Style::new()
                .fg(theme.base)
                .bg(color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {next} · [Alt+e] New session or Home "),
            Style::new().fg(color).bg(theme.surface),
        ),
    ]);
    let row = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    frame.render_widget(Clear, row);
    frame.render_widget(
        Paragraph::new(line).style(Style::new().bg(theme.surface)),
        row,
    );
}
pub(crate) fn mouse(nav: &mut Navigation, event: crossterm::event::MouseEvent) {
    use crossterm::event::{MouseButton, MouseEventKind};
    let position = ratatui::layout::Position::new(event.column, event.row);
    let Some(index) = nav.editor.regions.iter().position(|r| r.contains(position)) else {
        return;
    };
    let focus = [Focus::Terminal, Focus::List, Focus::Detail][index];
    if matches!(
        event.kind,
        MouseEventKind::Down(MouseButton::Left)
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollUp
    ) {
        nav.editor.focus(focus);
        normal(nav);
    }
    match event.kind {
        MouseEventKind::Down(MouseButton::Left) if focus == Focus::List => {
            if let Some((_, index)) = nav
                .inspector
                .event_rows
                .iter()
                .find(|(row, _)| *row == event.row)
            {
                nav.inspector.selected = *index;
                nav.inspector.selected_event = None;
                nav.editor.save(&nav.inspector);
                nav.inspector.open_selected();
                if nav.inspector.expanded || nav.inspector.main_agent.is_some() {
                    nav.editor.focus(Focus::Detail);
                }
            }
        }
        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
            let ch = if event.kind == MouseEventKind::ScrollDown {
                'j'
            } else {
                'k'
            };
            if focus == Focus::List {
                nav.inspector.wheel(ch == 'j');
            } else {
                let height = nav.editor.active_rows();
                nav.editor.text().wheel(ch == 'j', height);
            }
        }
        _ => {}
    }
}

pub(crate) fn map_overlay(frame: &mut Frame<'_>, editor: &Workspace, theme: &super::theme::Theme) {
    if editor.command.is_none() && editor.prefix == Prefix::None {
        return;
    }
    let area = frame.area();
    frame.render_widget(
        Paragraph::new(editor.status(Mode::Normal, false, false)),
        Rect::new(area.x, area.bottom().saturating_sub(2), area.width, 1),
    );
    if let Some(command) = &editor.command {
        frame.render_widget(
            Paragraph::new(format!(":{command}▏")),
            Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        );
    }
    leader_popup(frame, editor, theme, Mode::Normal);
}

/// How long a pending leader waits before the which-key popup appears, so
/// practiced users who type the whole sequence never see it flash.
const WHICH_KEY_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

fn leader_popup(
    frame: &mut Frame<'_>,
    editor: &Workspace,
    theme: &super::theme::Theme,
    mode: Mode,
) {
    use super::guidance::{control, leader};
    let color = theme.blue;
    if editor.prefix == Prefix::Leader {
        let shown = !editor.which_path.is_empty()
            || editor
                .which_since
                .is_some_and(|since| since.elapsed() >= WHICH_KEY_DELAY);
        if let (true, Some(entries)) = (
            shown,
            super::keymap::leader(editor.leader).entries(&editor.which_path),
        ) {
            let mut title = vec![leader(editor.leader)];
            title.extend(editor.which_path.iter().map(char::to_string));
            whichkey::draw(
                frame,
                frame.area(),
                2,
                &title.join(" › "),
                entries,
                whichkey::Colors {
                    base: theme.base,
                    border: theme.blue,
                    title: theme.pink,
                    key: theme.yellow,
                    group: theme.blue,
                    text: theme.text,
                    subtle: theme.subtle,
                },
            );
        }
        return;
    }
    let window = control(if editor.window_prefix == '\0' {
        'w'
    } else {
        editor.window_prefix
    });
    let escape = control(if editor.escape_prefix == '\0' {
        '\\'
    } else {
        editor.escape_prefix
    });
    let (title, text) = match editor.prefix {
        Prefix::Window if editor.map.active => (
            format!(" {window} · map windows "),
            "h/j/k/l  Focus map / detail\nw/W/p  Switch focus\nc  Close detail\nEsc cancels".into(),
        ),
        Prefix::Window => (
            format!(" {window} · window commands "),
            format!("N  Inspect terminal snapshot\nh/j/k/l  Focus left/down/up/right\nw/W  Next/previous window   p  Previous focus\nc  Close helper window\n_/|  Maximize height/width   =  Equalize\n+/-/>/<  Resize{}\nEsc cancels", if mode == Mode::Insert { "   .  Send prefix to assistant" } else { "" }),
        ),
        Prefix::Escape => (format!(" {escape} · terminal escape "), "Ctrl+n  Send Ctrl+n to the assistant\nAnother key sends the prefix and that key to the assistant.".into()),
        _ if editor.command.is_some() => {
            let input = editor.command.as_deref().unwrap_or_default();
            let rows = COMMANDS.iter().filter(|command| command.starts_with(input)).take(5).map(|command| {
                let description = super::actions::MENU.iter().find(|entry| entry.command == *command).map(|entry| entry.title).unwrap_or(match *command {
                    "close" | "q" => "Close helper window / request exit",
                    "q!" => "Request exit; confirmation still applies",
                    "paste" => "Send the internal register to the main terminal",
                    "connections" => "List connections for the selected map object",
                    "theme reload" => "Reload the current theme",
                    "agentbar" => "Show or hide the agent list beside the terminal",
                    _ => "Factory command",
                });
                format!(":{command}  {description}")
            }).collect::<Vec<_>>();
            (" Commands · Tab completes ".into(), if rows.is_empty() { "No matching command. Esc cancels.".into() } else { format!("{}\nTab completes · Up/Down history · Enter runs", rows.join("\n")) })
        }
        _ => return,
    };
    let area = frame.area();
    let width = 76.min(area.width);
    let height = (text.lines().count() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.bottom().saturating_sub(height + 2),
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(text)
            .style(Style::new().fg(color))
            .block(ratatui::widgets::Block::bordered().title(title))
            .wrap(ratatui::widgets::Wrap { trim: false }),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)
    }
    fn control(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }
    fn nav() -> Navigation {
        let mut nav = Navigation::default();
        nav.vim = true;
        nav.has_session = true;
        nav.process_active = true;
        nav.set_mode(Mode::Insert);
        nav
    }
    #[test]
    fn record_categories_switch_from_list_and_detail_and_restore_history() {
        for focus in [Focus::List, Focus::Detail] {
            let mut nav = nav();
            command(&mut nav, "agents");
            nav.editor.focus = focus;
            nav.inspector.main_agent = Some("main".into());
            for ch in '1'..='5' {
                nav.key(key(ch), 24);
                assert_eq!(nav.inspector.tab, (ch as u8 - b'1') as usize);
                assert_eq!(nav.editor.focus, Focus::List);
                assert!(nav.inspector.main_agent.is_none());
                assert_eq!(nav.editor.count, 0);
            }
            nav.key(control('o'), 24);
            assert_eq!(nav.inspector.tab, 3);
        }
    }
    #[test]
    fn lowercase_raw_toggles_agent_details() {
        let mut nav = nav();
        command(&mut nav, "agents");
        nav.inspector.main_agent = Some("main".into());
        nav.editor.focus = Focus::Detail;
        nav.key(key('r'), 24);
        assert!(nav.inspector.main_raw);
        nav.key(key('r'), 24);
        assert!(!nav.inspector.main_raw);
    }
    #[test]
    fn startup_history_returns_to_overview_and_stopped_process_cannot_take_input() {
        let mut nav = nav();
        nav.set_mode(Mode::Normal);
        nav.has_session = false;
        nav.process_active = false;
        for ch in ":agents".chars() {
            nav.key(key(ch), 12);
        }
        nav.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 12);
        assert_eq!(nav.editor.focus, Focus::List);
        nav.key(control('o'), 12);
        assert_eq!(nav.mode(), Mode::Overview);
        assert_eq!(
            nav.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 12),
            Action::Open
        );
        nav.has_session = true;
        nav.set_mode(Mode::Normal);
        assert!(matches!(nav.key(key('i'), 12), Action::Notice(_)));
        assert_eq!(nav.mode(), Mode::Normal);
    }
    #[test]
    fn terminal_preserves_escape_tab_interrupt_and_prefixes_are_incremental() {
        let mut nav = nav();
        for k in [
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            control('c'),
        ] {
            assert_eq!(nav.key(k, 20), Action::Forward(k));
        }
        assert_eq!(nav.key(control('w'), 20), Action::None);
        assert_eq!(nav.key(key('.'), 20), Action::Bytes(vec![23]));
        nav.key(control('\\'), 20);
        assert_eq!(
            nav.key(key('x'), 20),
            Action::Keys(vec![control('\\'), key('x')])
        );
        nav.key(control('w'), 20);
        nav.key(key('N'), 20);
        assert_eq!(nav.mode(), Mode::Normal);
        nav.key(key('q'), 20);
        nav.key(key('s'), 20);
        assert_eq!(nav.mode(), Mode::Normal);
        assert_eq!(
            nav.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 20),
            Action::None
        );
    }
    #[test]
    fn counts_history_and_read_only_focus_never_forward_input() {
        let mut nav = nav();
        nav.set_mode(Mode::Normal);
        nav.key(key(' '), 10);
        nav.key(key('g'), 10);
        assert_eq!(nav.editor.focus, Focus::List);
        nav.inspector.event_count = 30;
        nav.key(key('6'), 10);
        nav.key(key('j'), 10);
        assert_eq!(nav.inspector.selected, 6);
        nav.key(control('f'), 10);
        assert_eq!(nav.inspector.selected, 16);
        assert!(matches!(nav.key(key('i'), 10), Action::Notice(_)));
        nav.key(control('o'), 10);
        assert_eq!(nav.editor.focus, Focus::Terminal);
        press(&mut nav, "]h");
        assert_eq!(nav.editor.focus, Focus::List);
        assert_eq!(nav.inspector.selected, 16);
        nav.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 10);
        assert!(nav.inspector.open);
    }
    fn press(nav: &mut Navigation, keys: &str) -> Action {
        let mut last = Action::None;
        for ch in keys.chars() {
            last = nav.key(key(ch), 24);
        }
        last
    }

    #[test]
    fn leader_tree_dispatches_copy_help_and_unknown_keys() {
        let normal = || {
            let mut nav = nav();
            nav.set_mode(Mode::Normal);
            nav
        };
        let mut copy = normal();
        assert_eq!(press(&mut copy, " y"), Action::ToggleCopy);
        for keys in [" ?", " h"] {
            let mut help = normal();
            assert_eq!(press(&mut help, keys), Action::None);
            assert!(help.help, "{keys:?} opens help");
        }
        let mut unknown = normal();
        let Action::Notice(text) = press(&mut unknown, " z") else {
            panic!("unknown leader key must explain itself");
        };
        assert!(text.starts_with("No such key after Space"), "{text}");
        for nav in [&copy, &unknown] {
            assert_eq!(nav.editor.prefix, Prefix::None);
            assert!(nav.editor.which_since.is_none() && nav.editor.which_path.is_empty());
        }
    }

    #[test]
    fn leader_waits_for_a_key_and_escape_or_backspace_cancel_it() {
        let mut nav = nav();
        nav.set_mode(Mode::Normal);
        nav.key(key(' '), 24);
        assert_eq!(nav.editor.prefix, Prefix::Leader);
        assert!(nav.editor.which_since.is_some());
        assert!(
            nav.editor
                .status(Mode::Normal, false, false)
                .contains("m Map")
        );
        nav.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE), 24);
        assert_eq!(
            nav.editor.prefix,
            Prefix::None,
            "Backspace at top level cancels"
        );
        nav.key(key(' '), 24);
        nav.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 24);
        assert_eq!(nav.editor.prefix, Prefix::None);
        assert!(nav.editor.which_since.is_none());
    }

    #[test]
    fn which_key_popup_appears_only_after_the_delay() {
        use ratatui::{Terminal, backend::TestBackend};
        let theme = super::super::theme::Theme::default();
        let draw = |since: std::time::Instant| {
            let mut nav = nav();
            nav.set_mode(Mode::Normal);
            nav.key(key(' '), 24);
            nav.editor.which_since = Some(since);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal
                .draw(|f| map_overlay(f, &nav.editor, &theme))
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..24)
                .flat_map(|y| (0..80).map(move |x| (x, y)))
                .map(|(x, y)| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
        };
        let now = std::time::Instant::now();
        assert!(
            !draw(now).contains("Knowledge"),
            "typing fast never flashes the popup"
        );
        let late = draw(now - WHICH_KEY_DELAY * 2);
        for expected in ["Space", "Map", "Knowledge", "Help", "Copy", "Esc cancel"] {
            assert!(late.contains(expected), "{expected}");
        }
    }

    #[test]
    fn question_mark_opens_help_and_slash_still_searches() {
        let mut nav = nav();
        nav.set_mode(Mode::Normal);
        nav.key(key('?'), 24);
        assert!(nav.help);
        let mut nav = self::nav();
        nav.set_mode(Mode::Normal);
        nav.key(key('/'), 24);
        assert!(nav.editor.search_input.is_some());
    }

    #[test]
    fn commands_search_visual_register_and_unknown_commands_are_local() {
        let mut nav = nav();
        nav.set_mode(Mode::Normal);
        nav.editor
            .terminal
            .set(vec!["hello world".into(), "other".into()]);
        nav.key(key('v'), 10);
        nav.key(key('4'), 10);
        nav.key(key('l'), 10);
        nav.key(key('y'), 10);
        assert_eq!(nav.editor.register, "hello");
        for ch in ":paste".chars() {
            nav.key(key(ch), 10);
        }
        assert_eq!(
            nav.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 10),
            Action::Paste("hello".into())
        );
        nav.key(key('/'), 10);
        for ch in "world".chars() {
            nav.key(key(ch), 10);
        }
        nav.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 10);
        assert_eq!(nav.editor.terminal.col, 6);
        for ch in ":!rm".chars() {
            nav.key(key(ch), 10);
        }
        assert!(matches!(
            nav.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 10),
            Action::Notice(_)
        ));
    }
}

#[cfg(test)]
mod ergonomic_key_tests {
    use super::*;

    fn nav() -> Navigation {
        let mut nav = Navigation::default();
        nav.vim = true;
        nav.has_session = true;
        nav.process_active = true;
        nav.set_mode(Mode::Normal);
        nav.editor.regions = [
            Rect::new(0, 0, 80, 12),
            Rect::new(0, 12, 30, 12),
            Rect::new(30, 12, 50, 12),
        ];
        nav.inspector.open = true;
        nav
    }

    fn plain(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn control(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    #[test]
    fn tab_and_shift_tab_cycle_windows() {
        let mut nav = nav();
        nav.key(plain(KeyCode::Tab), 10);
        assert_eq!(nav.editor.focus, Focus::List);
        nav.key(plain(KeyCode::Tab), 10);
        assert_eq!(nav.editor.focus, Focus::Detail);
        nav.key(plain(KeyCode::BackTab), 10);
        assert_eq!(nav.editor.focus, Focus::List);
    }

    #[test]
    fn ctrl_hjkl_focus_windows_in_normal_but_reach_the_assistant_in_terminal() {
        let mut nav = nav();
        nav.key(control('j'), 10);
        assert_eq!(nav.editor.focus, Focus::Detail);
        nav.key(control('h'), 10);
        assert_eq!(nav.editor.focus, Focus::List);
        nav.key(control('k'), 10);
        assert_eq!(nav.editor.focus, Focus::Terminal);
        nav.set_mode(Mode::Insert);
        assert_eq!(nav.key(control('j'), 10), Action::Forward(control('j')));
    }

    #[test]
    fn ctrl_n_alone_leaves_terminal_and_escape_prefix_delivers_it() {
        let mut nav = nav();
        nav.set_mode(Mode::Insert);
        assert_eq!(nav.key(control('\\'), 10), Action::None);
        assert_eq!(nav.key(control('n'), 10), Action::Forward(control('n')));
        assert_eq!(nav.mode(), Mode::Insert);
        assert_eq!(nav.key(control('n'), 10), Action::None);
        assert_eq!(nav.mode(), Mode::Normal);
    }

    #[test]
    fn bracket_h_is_history_forward_and_other_keys_cancel_it() {
        let mut nav = nav();
        nav.key(plain(KeyCode::Char(']')), 10);
        nav.key(plain(KeyCode::Char('x')), 10);
        assert_eq!(nav.editor.prefix, Prefix::None);
    }

    #[test]
    fn q_and_space_q_request_the_same_close_and_ctrl_c_does_not() {
        let mut nav = nav();
        assert_eq!(nav.key(control('c'), 10), Action::None);
        let quit = nav.key(plain(KeyCode::Char('q')), 10);
        let mut other = self::nav();
        other.key(plain(KeyCode::Char(' ')), 10);
        let leader = other.key(plain(KeyCode::Char('q')), 10);
        assert_eq!(quit, leader);
    }

    #[test]
    fn list_search_uses_smartcase() {
        let mut nav = nav();
        nav.editor.focus = Focus::List;
        nav.inspector.choices = vec!["alpha".into(), "Bravo".into()];
        search(&mut nav, "bravo", false);
        assert_eq!(nav.inspector.selected, 1);
        search(&mut nav, "ALPHA", false);
        assert_eq!(nav.inspector.selected, 1);
        assert!(nav.editor.notice.contains("No match"));
    }
}

#[cfg(test)]
mod chat_from_map {
    use super::*;
    use crate::contracts::{AgentRecord, Snapshot, provider::Provider};
    use crate::presentation::theme::Theme;
    use ratatui::{Terminal, backend::TestBackend};
    fn snapshot() -> Snapshot {
        Snapshot {
            entries: Vec::new(),
            activity: Default::default(),
            communications: [crate::contracts::Communication {
                observation_id: "c:1".into(),
                agent: "child".into(),
                tool: "Bash".into(),
                call: "1".into(),
                target: String::new(),
                skill: String::new(),
                input: "{}".into(),
                output: String::new(),
                status: "ongoing",
                started: 1,
                finished: None,
                categories: vec![crate::contracts::Category::Agents],
            }]
            .into(),
            timeline: Default::default(),
            mcp_messages: Default::default(),
            agent_records: vec![AgentRecord {
                id: "child".into(),
                name: "child".into(),
                parent: "main".into(),
                assignment: "do things".into(),
                messages: (0..80)
                    .map(|i| ("assistant".into(), format!("message number {i}")))
                    .collect(),
                last_message_time: String::new(),
            }],
            log_path: None,
            notes: Vec::new(),
            connected: true,
            clipped: 0,
            inventory_pending: false,
            mappings: Vec::new(),
            provider: Provider::Claude,
            version: "x".into(),
            hooks_enabled: false,
            attention: Default::default(),
        }
    }
    fn screen(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let area = buffer.area;
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    #[test]
    fn chat_from_the_map_is_full_height_scrolls_and_esc_returns_to_the_map() {
        let config = crate::app::config::Config::parse(Vec::<std::ffi::OsString>::new()).unwrap();
        let theme = Theme::default();
        let snap = snapshot();
        let mut nav = Navigation::default();
        nav.vim = true;
        nav.has_session = true;
        nav.process_active = true;
        nav.set_mode(Mode::Normal);
        nav.editor.map.active = true;
        assert_eq!(nav.open_chat(Some("agent:child".into())), Action::None);
        assert!(!nav.editor.map.active);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut render = |nav: &mut Navigation| {
            terminal
                .draw(|f| {
                    let view = ui::View {
                        config: &config,
                        session: None,
                        mode: nav.mode(),
                        message: "",
                        compatibility: "",
                        quit: false,
                        help: false,
                        literal: false,
                        copy_mode: false,
                        theme: &theme,
                        inspector: &mut nav.inspector,
                        observation: Some(&snap),
                    };
                    draw(
                        f,
                        view,
                        &mut nav.editor,
                        &nav.ux,
                        &[Ok(String::new()), Ok(String::new())],
                    );
                })
                .unwrap();
            screen(&terminal)
        };
        let first = render(&mut nav);
        // Full height: far more than the old 7-row panel below the terminal.
        let visible = (0..80)
            .filter(|i| first.contains(&format!("message number {i} ")))
            .count();
        assert!(visible >= 20, "only {visible} messages visible:\n{first}");
        assert!(!first.contains("message number 79"));
        nav.key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE), 30);
        let last = render(&mut nav);
        assert!(last.contains("message number 79"), "{last}");
        for _ in 0..5 {
            mouse(
                &mut nav,
                crossterm::event::MouseEvent {
                    kind: crossterm::event::MouseEventKind::ScrollUp,
                    column: 60,
                    row: 20,
                    modifiers: KeyModifiers::NONE,
                },
            );
        }
        let wheeled = render(&mut nav);
        assert!(
            !wheeled.contains("message number 79"),
            "the wheel scrolls the chat"
        );
        nav.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 30);
        assert!(nav.editor.map.active, "Esc returns to the map");
        assert!(nav.inspector.main_agent.is_none());
        assert!(!nav.inspector.open);
    }
    #[test]
    fn chat_for_the_main_agent_is_the_live_terminal() {
        let mut nav = Navigation::default();
        nav.vim = true;
        nav.has_session = true;
        nav.process_active = true;
        nav.editor.map.active = true;
        nav.editor.focus = Focus::List;
        assert_eq!(nav.open_chat(None), Action::Live);
        assert!(!nav.editor.map.active);
        assert_eq!(nav.editor.focus, Focus::Terminal);
        assert_eq!(nav.mode(), Mode::Insert);
        nav.process_active = false;
        nav.editor.map.active = true;
        assert!(matches!(nav.open_chat(None), Action::Notice(_)));
        assert_eq!(nav.mode(), Mode::Normal);
    }
}
