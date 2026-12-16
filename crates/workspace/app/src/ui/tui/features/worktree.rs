use crate::ui::tui::{
    app::Effect,
    shared::{
        finder::{Finder, FinderStep},
        ui::theme::{hints, prose},
    },
};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    text::Line,
    widgets::{Block, Clear, Paragraph, Wrap},
};
use std::path::PathBuf;
use tuikit::{Binding, Confirm, PINNED, Theme};
use workspace_core::worktree::{list_branches, open_command, valid_branch_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Branch,
    Name,
    Confirm,
}

#[derive(Debug)]
pub struct WorktreeState {
    slug: String,
    path: PathBuf,
    branches: Vec<String>,
    finder: Finder,
    new: bool,
    step: Step,
    name: String,
    message: String,
    /// Open while `step` is `Confirm`: names what will be created or opened.
    confirm: Option<Confirm>,
}

impl WorktreeState {
    pub fn load(slug: String, path: String, base: Option<String>, new: bool) -> Result<Self> {
        let branches = list_branches(std::path::Path::new(&path))?;
        Ok(Self::new(
            slug,
            path.into(),
            branches,
            base.as_deref().unwrap_or(""),
            new,
        ))
    }

    fn new(slug: String, path: PathBuf, branches: Vec<String>, base: &str, new: bool) -> Self {
        let title = format!(
            " {slug} / {} ",
            if new {
                "New worktree • select source branch"
            } else {
                "Open branch"
            }
        );
        Self {
            finder: Finder::branches(&branches, base).titled(title),
            slug,
            path,
            branches,
            new,
            step: Step::Branch,
            name: String::new(),
            message: String::new(),
            confirm: None,
        }
    }

    /// Asks before `pde open` creates or opens anything.
    fn review(&mut self) {
        self.step = Step::Confirm;
        let branch = self.branch().to_string();
        self.confirm = Some(if self.new {
            Confirm::new(
                "Create worktree?",
                format!("{} from {branch}", self.name.trim()),
                format!(
                    "Creates the branch and its worktree for {}, then opens a session",
                    self.slug
                ),
            )
        } else {
            Confirm::new(
                "Open branch?",
                branch,
                format!(
                    "Opens it in a worktree of {} (created if missing) and starts a session",
                    self.slug
                ),
            )
        });
    }

    fn branch(&self) -> &str {
        self.finder.highlighted().unwrap_or_default()
    }
    fn open(&self) -> Effect {
        Effect::Suspend(open_command(
            &self.slug,
            self.branch(),
            self.new.then_some(self.name.as_str()),
        ))
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Result<Effect> {
        if key.code == KeyCode::Char('?') && self.step == Step::Confirm {
            return Ok(Effect::ToggleHelp);
        }
        Ok(match self.step {
            Step::Branch => match self.finder.handle_key(key.code) {
                FinderStep::Stay => Effect::None,
                FinderStep::Help => Effect::ToggleHelp,
                FinderStep::Close => Effect::CloseCreateProject,
                FinderStep::Pick(_) if self.new => {
                    self.step = Step::Name;
                    Effect::None
                }
                FinderStep::Pick(_) => {
                    self.review();
                    Effect::None
                }
            },
            Step::Name => match key.code {
                KeyCode::Esc => Effect::CloseCreateProject,
                KeyCode::Backspace => {
                    self.name.pop();
                    Effect::None
                }
                KeyCode::Char(c) => {
                    self.name.push(c);
                    self.message.clear();
                    Effect::None
                }
                KeyCode::Enter => {
                    let name = self.name.trim();
                    let valid = valid_branch_name(&self.path, name)?;
                    if !valid {
                        self.message = "Enter a valid Git branch name.".into();
                    } else if self.branches.iter().any(|branch| branch == name) {
                        self.message = "Branch already exists. Choose a new name or open it from the branch picker.".into();
                    } else {
                        self.review();
                        self.message.clear();
                    }
                    Effect::None
                }
                _ => Effect::None,
            },
            // y confirms; n and Esc go back one step and keep the typed name.
            Step::Confirm => match self.confirm.as_mut().and_then(|c| c.key(key)) {
                Some(true) => self.open(),
                Some(false) => {
                    self.confirm = None;
                    self.step = if self.new { Step::Name } else { Step::Branch };
                    Effect::None
                }
                None => Effect::None,
            },
        })
    }

    pub fn status_label(&self) -> &'static str {
        if self.step == Step::Branch && self.finder.searching() {
            return "SEARCH";
        }
        match self.step {
            Step::Branch => "NORMAL",
            Step::Name => "INSERT",
            Step::Confirm => "CONFIRM",
        }
    }

    fn shortcuts(&self) -> (&'static str, &'static [Binding]) {
        match self.step {
            Step::Branch => self.finder.footer_help(),
            Step::Name => (
                "Type branch name",
                const {
                    &[
                        Binding::new("Enter", "review").priority(PINNED),
                        Binding::new("Esc", "close").priority(PINNED),
                    ]
                },
            ),
            Step::Confirm => (
                "",
                const {
                    &[
                        Binding::new("y", "yes, go ahead"),
                        Binding::new("n/Esc", "back"),
                        Binding::new("?", "help"),
                    ]
                },
            ),
        }
    }

    pub fn help(&self, theme: &Theme) -> Vec<Line<'static>> {
        let (text, keys) = self.shortcuts();
        let mut lines = vec![prose(text, theme)];
        lines.extend(tuikit::help_lines(keys, theme));
        lines.extend([
            Line::default(),
            prose(
                "Search uses smartcase; n/N visit matches and wrap at either end.",
                theme,
            ),
            prose(
                "Source branch is the starting point for the new branch.",
                theme,
            ),
            prose(
                "Enter on a branch shows what opens before anything runs.",
                theme,
            ),
            prose(
                "The worktree opens in the project's configured multiplexer.",
                theme,
            ),
        ]);
        lines
    }
}

pub fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &mut WorktreeState,
    theme: &Theme,
    cursor: bool,
) -> Rect {
    frame.render_widget(Clear, area);
    if state.step == Step::Branch || (state.step == Step::Confirm && !state.new) {
        state.finder.render(frame, area, theme, cursor);
        if let Some(confirm) = &state.confirm {
            confirm.render(frame, area, theme);
        }
        return Block::bordered().inner(area);
    }
    let [content, footer] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(5)])
        .areas(area);
    let title = format!(
        " {} / {} ",
        state.slug,
        if state.new {
            "New worktree"
        } else {
            "Open branch"
        }
    );
    let block = panels::frame(&title, true, content.width, theme);
    let lines = vec![
        Line::from(format!("Source branch: {}", state.branch())),
        Line::from(""),
        Line::from("New branch name:"),
        Line::from(state.name.clone()),
        Line::from(""),
        prose(
            "A separate working directory will be created for this branch.",
            theme,
        ),
    ];
    let inner = block.inner(content);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        content,
    );
    if cursor && state.step == Step::Name && inner.height > 3 && inner.width > 0 {
        frame.set_cursor_position((
            inner.x + (state.name.chars().count() as u16).min(inner.width - 1),
            inner.y + 3,
        ));
    }
    let block = panels::frame("Worktree / shortcuts", true, footer.width, theme);
    let [status, shortcuts] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(block.inner(footer));
    frame.render_widget(block, footer);
    frame.render_widget(Paragraph::new(state.message.as_str()), status);
    let (text, keys) = state.shortcuts();
    frame.render_widget(
        Paragraph::new(hints(text, keys, theme)).wrap(Wrap { trim: true }),
        shortcuts,
    );
    if let Some(confirm) = &state.confirm {
        confirm.render(frame, area, theme);
    }
    Block::bordered().inner(content)
}

#[cfg(test)]
impl WorktreeState {
    pub(crate) fn fixture(new: bool) -> Self {
        let branches = ["main", "feature/one", "Feature/Two"];
        let mut state = Self::with(&branches, "main", new);
        state.name = "feature/new".into();
        if new {
            state.review();
        }
        state
    }

    fn with(branches: &[&str], base: &str, new: bool) -> Self {
        let branches = branches.iter().map(|branch| branch.to_string()).collect();
        Self::new("project".into(), ".".into(), branches, base, new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use workspace_core::process::ExternalCommand;

    #[test]
    fn branch_search_selects_the_original_branch_without_opening_on_search_enter() {
        for new in [false, true] {
            let mut state = WorktreeState::fixture(new);
            state.step = Step::Branch;
            let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
            state.handle_key(key(KeyCode::Char('/'))).unwrap();
            assert_eq!(state.status_label(), "SEARCH");
            for character in "feature/".chars() {
                assert_eq!(
                    state.handle_key(key(KeyCode::Char(character))).unwrap(),
                    Effect::None
                );
            }
            assert_eq!(state.handle_key(key(KeyCode::Enter)).unwrap(), Effect::None);
            assert_eq!(state.step, Step::Branch);
            assert_eq!(state.branch(), "feature/one");
            state.handle_key(key(KeyCode::Char('n'))).unwrap();
            assert_eq!(state.branch(), "Feature/Two");
            state.handle_key(key(KeyCode::Char('N'))).unwrap();
            assert_eq!(state.branch(), "feature/one");
            if new {
                state.handle_key(key(KeyCode::Enter)).unwrap();
                assert_eq!(state.step, Step::Name);
            }
            // Enter reviews first, for an existing branch too: nothing runs yet.
            assert_eq!(state.handle_key(key(KeyCode::Enter)).unwrap(), Effect::None);
            assert_eq!(state.step, Step::Confirm);
            let confirm = state.confirm.as_ref().unwrap();
            assert!(confirm.target.contains("feature/one"), "{confirm:?}");
            assert!(confirm.scope.contains("project"), "{confirm:?}");
            std::thread::sleep(Confirm::GUARD);
            let effect = state.handle_key(key(KeyCode::Char('y'))).unwrap();
            let Effect::Suspend(ExternalCommand::Projects(args)) = effect else {
                panic!("expected the selected branch to open");
            };
            assert_eq!(args.last().unwrap(), "feature/one");
            if new {
                assert_eq!(args[3], "feature/new");
                assert_eq!(args[4], "--from");
            }
        }
    }

    #[test]
    fn search_keys_do_not_close_the_picker_or_toggle_help_and_one_esc_closes() {
        let mut state = WorktreeState::fixture(false);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        state.handle_key(key(KeyCode::Char('j'))).unwrap();
        state.handle_key(key(KeyCode::Char('g'))).unwrap();
        for character in "/q?j/n".chars() {
            assert_eq!(
                state.handle_key(key(KeyCode::Char(character))).unwrap(),
                Effect::None
            );
        }
        assert_eq!(state.status_label(), "SEARCH");
        assert_eq!(
            state.handle_key(key(KeyCode::Esc)).unwrap(),
            Effect::CloseCreateProject
        );
    }

    #[test]
    fn branch_picker_shows_the_query_and_search_hint_in_a_small_terminal() {
        let mut state = WorktreeState::fixture(false);
        for character in "/missing".chars() {
            state
                .handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE))
                .unwrap();
        }
        let theme = *Theme::get();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12)).unwrap();
        terminal
            .draw(|frame| {
                render(frame, frame.area(), &mut state, &theme, true);
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("/missing"), "{text}");
        assert!(text.contains("[Esc] close"), "{text}");
        state
            .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        terminal
            .draw(|frame| {
                render(frame, frame.area(), &mut state, &theme, true);
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("No match for \"missing\""), "{text}");
        assert_eq!(state.branch(), "main");
    }

    #[test]
    fn confirmation_uses_source_and_new_name_and_can_go_back() {
        let mut state = {
            let mut state = WorktreeState::with(&["main"], "main", true);
            state.name = "feature/new".into();
            state.review();
            state
        };
        std::thread::sleep(Confirm::GUARD);
        assert_eq!(
            state
                .handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
                .unwrap(),
            Effect::Suspend(ExternalCommand::Projects(vec![
                "open".into(),
                "project".into(),
                "-b".into(),
                "feature/new".into(),
                "--from".into(),
                "main".into()
            ]))
        );
        state
            .handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(state.step, Step::Name);
        state.review();
        std::thread::sleep(Confirm::GUARD);
        assert_eq!(
            state
                .handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
                .unwrap(),
            Effect::None,
            "Esc goes back one step instead of closing the flow"
        );
        assert_eq!(
            (state.step, state.name.as_str()),
            (Step::Name, "feature/new")
        );
        let mut open = WorktreeState::fixture(false);
        open.review();
        std::thread::sleep(Confirm::GUARD);
        open.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(open.step, Step::Branch, "back to the picker");
    }
    #[test]
    fn popup_keeps_name_source_and_shortcuts_inside_terminal() {
        let mut state = {
            let mut state = WorktreeState::with(&["main"], "main", true);
            state.step = Step::Name;
            state.name = "feature/new".into();
            state
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        let theme = *Theme::get();
        terminal
            .draw(|frame| {
                render(frame, frame.area(), &mut state, &theme, true);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Source branch: main"));
        assert!(text.contains("feature/new"));
        assert!(text.contains("[Enter] review"));
        assert!(text.contains("Worktree / shortcuts"));
    }
    #[test]
    fn vim_first_last_require_two_lowercase_g_presses() {
        let mut state = {
            let mut state = WorktreeState::with(&["a", "b", "c"], "b", true);
            state.step = Step::Branch;
            state.name = String::new();
            state
        };
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        state.handle_key(key('g')).unwrap();
        assert_eq!(state.branch(), "b");
        state.handle_key(key('g')).unwrap();
        assert_eq!(state.branch(), "a");
        state.handle_key(key('G')).unwrap();
        assert_eq!(state.branch(), "c");
        state.handle_key(key('g')).unwrap();
        state.handle_key(key('k')).unwrap();
        state.handle_key(key('g')).unwrap();
        assert_eq!(state.branch(), "b");
    }
}
