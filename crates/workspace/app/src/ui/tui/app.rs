use std::path::PathBuf;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tuikit::{Confirm, Message, ScrollPopup, Status, Theme};
use whichkey::{Outcome, WhichKey};

use crate::ui::tui::{
    features::{
        create_project::CreateProjectState, workspace::WorkspaceState, worktree::WorktreeState,
    },
    shared::ui::details::Details,
};
use workspace_core::{
    create_project::{self, CreateProjectSpec},
    process::ExternalCommand,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    Quit,
    Message(String),
    ToggleHelp,
    Suspend(ExternalCommand),
    /// Ask in a [`Confirm`] dialog before running `command`.
    ConfirmCommand {
        title: String,
        target: String,
        scope: String,
        command: ExternalCommand,
    },
    OpenWorktree {
        slug: String,
        path: String,
        base: Option<String>,
        new: bool,
    },
    OpenCreateProject,
    OpenEditProject(String),
    CloseCreateProject,
    /// Esc on a changed form: close it but keep it for the next open.
    ParkCreateProject,
    CreateProjectSubmit(CreateProjectSpec),
}

// One Mode lives for the whole app, so boxing its large forms would save nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Mode {
    Workspace,
    CreateProject(CreateProjectState),
    Worktree(WorktreeState),
}

pub struct App {
    pub text_area: std::cell::Cell<ratatui::layout::Rect>,
    pub mode: Mode,
    /// A changed new/edit project form closed with Esc; the next open of it continues here.
    parked: Option<CreateProjectState>,
    pub workspace: WorkspaceState,
    pub theme: &'static Theme,
    /// Status-line message; expires unless it is an error, Esc drops it.
    pub message: Option<Message>,
    pub show_help: bool,
    pub details: Details,
    pub details_max_scroll: usize,
    pub which_key: WhichKey<&'static str>,
    pub pending_command: Option<(Confirm, ExternalCommand)>,
    pub help_popup: ScrollPopup,
}

impl App {
    /// The kept form for a new project (`None`) or for editing `slug`, if there is one.
    fn unpark(&mut self, slug: Option<&str>) -> Option<CreateProjectState> {
        if self.parked.as_ref()?.edit_slug() != slug {
            return None;
        }
        self.say(
            Status::Modified,
            "Your unsaved form is back · [q] discards it",
        );
        self.parked.take()
    }

    pub fn new(root: PathBuf) -> Result<Self> {
        Ok(Self {
            mode: Mode::Workspace,
            parked: None,
            workspace: WorkspaceState::load(root)?,
            theme: Theme::get(),
            message: None,
            show_help: false,
            details: Details::default(),
            details_max_scroll: 0,
            which_key: crate::ui::tui::leader::which_key(),
            pending_command: None,
            text_area: Default::default(),
            help_popup: ScrollPopup::default(),
        })
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Result<Effect> {
        if key.kind == KeyEventKind::Release || matches!(key.code, KeyCode::Modifier(_)) {
            return Ok(Effect::None);
        }
        if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            return self.cancel_pending();
        }
        if self.show_help {
            if self.help_popup.key(key) {
                self.show_help = false;
            }
            return Ok(Effect::None);
        }
        if let Some((confirm, command)) = &mut self.pending_command {
            return Ok(match confirm.key(key) {
                Some(true) => {
                    let command = command.clone();
                    self.pending_command = None;
                    Effect::Suspend(command)
                }
                Some(false) => {
                    self.pending_command = None;
                    self.say(Status::Idle, "Cancelled, nothing changed");
                    Effect::None
                }
                None => Effect::None,
            });
        }
        if self.details.open {
            if key.code == KeyCode::Char('?') {
                self.help_popup.reset();
                self.show_help = true;
            } else {
                self.details.key(key, self.details_max_scroll);
            }
            return Ok(Effect::None);
        }
        let browse_path = matches!(self.mode, Mode::CreateProject(_))
            && key.code == KeyCode::Char('f')
            && key.modifiers == KeyModifiers::CONTROL;
        if !matches!(self.mode, Mode::Workspace)
            && !browse_path
            && matches!(key.code, KeyCode::Char(_))
            && key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Ok(Effect::None);
        }
        if self.workspace.search_input().is_some() && matches!(self.mode, Mode::Workspace) {
            let effect = self.workspace.handle_key(key)?;
            return self.apply_local_effect(effect);
        }
        if matches!(self.mode, Mode::Workspace) {
            if key.code == KeyCode::Esc {
                // Esc acknowledges the message, errors included.
                self.message = None;
            }
            if self.which_key.is_open() {
                return self.handle_leader_key(key);
            }
            if key.code == KeyCode::Char(' ') && key.modifiers.is_empty() {
                self.which_key.open();
                return Ok(Effect::None);
            }
        }
        if matches!(self.mode, Mode::Workspace)
            && key.code == KeyCode::Char('v')
            && key.modifiers.is_empty()
        {
            self.details.open = true;
            self.details.scroll = 0;
            return Ok(Effect::None);
        }
        let effect = match &mut self.mode {
            Mode::Workspace => self.workspace.handle_key(key)?,
            Mode::CreateProject(state) => state.handle_key(key)?,
            Mode::Worktree(state) => state.handle_key(key)?,
        };
        self.apply_local_effect(effect)
    }

    fn handle_leader_key(&mut self, key: KeyEvent) -> Result<Effect> {
        let outcome = match key.code {
            KeyCode::Backspace => self.which_key.back(),
            KeyCode::Char(character) => self.which_key.press(character),
            _ => {
                self.which_key.cancel();
                return Ok(Effect::None);
            }
        };
        match outcome {
            Outcome::Action("help") => self.apply_local_effect(Effect::ToggleHelp),
            Outcome::Action("quit") => Ok(Effect::Quit),
            Outcome::Action("find") => {
                self.workspace.start_search();
                Ok(Effect::None)
            }
            Outcome::Action(action) => match crate::ui::tui::leader::key_for(action) {
                Some(character) => {
                    self.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE))
                }
                None => Ok(Effect::None),
            },
            Outcome::Unknown => {
                self.say(Status::Warning, "Unknown Space key");
                Ok(Effect::None)
            }
            Outcome::Pending | Outcome::Cancelled => Ok(Effect::None),
        }
    }

    /// Ctrl+c cancels what is open or pending. It never quits.
    fn cancel_pending(&mut self) -> Result<Effect> {
        self.which_key.cancel();
        self.show_help = false;
        self.pending_command = None;
        self.details.open = false;
        self.workspace.cancel_search();
        if matches!(self.mode, Mode::Workspace) {
            return Ok(Effect::None);
        }
        self.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
    }

    pub fn root(&self) -> &std::path::Path {
        self.workspace.root()
    }

    pub fn refresh_after_external_command(&mut self, succeeded: bool) -> Result<()> {
        if succeeded && matches!(self.mode, Mode::Worktree(_)) {
            self.mode = Mode::Workspace;
        }
        self.workspace.refresh_from_external()?;
        self.say(Status::Done, "Returned to TUI and refreshed");
        Ok(())
    }

    /// Shows `text` in the status line.
    pub fn say(&mut self, status: Status, text: impl Into<String>) {
        self.message = Some(Message::new(status, text));
    }

    fn apply_local_effect(&mut self, effect: Effect) -> Result<Effect> {
        Ok(match effect {
            Effect::Message(message) => {
                self.say(Status::Ready, message);
                Effect::None
            }
            Effect::ToggleHelp => {
                self.help_popup.reset();
                self.show_help = !self.show_help;
                Effect::None
            }
            Effect::ConfirmCommand {
                title,
                target,
                scope,
                command,
            } => {
                self.pending_command = Some((Confirm::new(title, target, scope), command));
                Effect::None
            }
            Effect::OpenWorktree {
                slug,
                path,
                base,
                new,
            } => {
                match WorktreeState::load(slug, path, base, new) {
                    Ok(state) => self.mode = Mode::Worktree(state),
                    Err(error) => self.say(Status::Error, error.to_string()),
                }
                Effect::None
            }
            Effect::OpenEditProject(slug) => {
                if let Some(state) = self.unpark(Some(&slug)) {
                    self.mode = Mode::CreateProject(state);
                    return Ok(Effect::None);
                }
                match CreateProjectState::edit(self.root(), &slug) {
                    Ok(state) => {
                        self.mode = Mode::CreateProject(state);
                        self.say(Status::Ready, "Edit project details and layout");
                    }
                    Err(error) => self.say(Status::Error, error.to_string()),
                }
                Effect::None
            }
            Effect::OpenCreateProject => {
                match self.unpark(None) {
                    Some(state) => self.mode = Mode::CreateProject(state),
                    None => {
                        self.mode = Mode::CreateProject(CreateProjectState::new());
                        self.say(Status::Ready, "Fill in project details");
                    }
                }
                Effect::None
            }
            Effect::ParkCreateProject => {
                if let Mode::CreateProject(state) =
                    std::mem::replace(&mut self.mode, Mode::Workspace)
                {
                    self.parked = Some(state);
                }
                self.say(
                    Status::Modified,
                    "Form kept · it comes back when you open it again ([q] in the form discards)",
                );
                Effect::None
            }
            Effect::CloseCreateProject => {
                self.mode = Mode::Workspace;
                self.message = None;
                Effect::None
            }
            Effect::CreateProjectSubmit(spec) => {
                let slug = match create_project::create_project(self.root(), &spec, |_| {}) {
                    Ok(slug) => slug,
                    Err(error) => {
                        self.say(Status::Error, error.to_string());
                        return Ok(Effect::None);
                    }
                };
                self.workspace.refresh_from_external()?;
                self.mode = Mode::Workspace;
                let done = format!(
                    "{} project: {slug}",
                    if spec.edit_slug.is_some() {
                        "Updated"
                    } else {
                        "Created"
                    }
                );
                self.say(Status::Done, done);
                Effect::None
            }
            passthrough => passthrough,
        })
    }
}

#[cfg(test)]
impl App {
    pub(crate) fn fixture() -> Self {
        let workspace = WorkspaceState::fixture();
        Self {
            theme: Theme::get(),
            workspace,
            mode: Mode::Workspace,
            parked: None,
            message: None,
            show_help: false,
            details: Details::default(),
            details_max_scroll: 0,
            which_key: crate::ui::tui::leader::which_key(),
            pending_command: None,
            text_area: Default::default(),
            help_popup: ScrollPopup::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn successful_return_from_opening_or_creating_a_worktree_closes_the_dialog() {
        for new in [false, true] {
            let mut app = App::fixture();
            app.mode = Mode::Worktree(WorktreeState::fixture(new));
            if !new {
                // Enter on a branch only shows what opens.
                assert_eq!(app.handle_key(key(KeyCode::Enter)).unwrap(), Effect::None);
            }
            past_guard();
            let open = key(KeyCode::Char('y'));
            assert!(matches!(app.handle_key(open).unwrap(), Effect::Suspend(_)));
            app.refresh_after_external_command(true).unwrap();
            assert!(matches!(app.mode, Mode::Workspace));
            assert!(!app.show_help);
        }
    }

    #[test]
    fn failed_worktree_command_keeps_the_dialog_and_its_original_arguments() {
        let mut app = App::fixture();
        app.mode = Mode::Worktree(WorktreeState::fixture(true));
        past_guard();
        let expected = app.handle_key(key(KeyCode::Char('y'))).unwrap();
        assert!(matches!(expected, Effect::Suspend(_)));
        app.refresh_after_external_command(false).unwrap();
        assert!(matches!(app.mode, Mode::Worktree(_)));
        assert_eq!(app.handle_key(key(KeyCode::Char('y'))).unwrap(), expected);
    }

    #[test]
    fn ctrl_c_cancels_and_never_quits() {
        let control_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut app = App::fixture();
        assert_eq!(app.handle_key(control_c).unwrap(), Effect::None);
        app.handle_key(key(KeyCode::Char('d'))).unwrap();
        assert_eq!(app.handle_key(control_c).unwrap(), Effect::None);
        assert!(app.pending_command.is_none());
        app.handle_key(key(KeyCode::Char('?'))).unwrap();
        app.handle_key(control_c).unwrap();
        assert!(!app.show_help);
        app.handle_key(key(KeyCode::Char('/'))).unwrap();
        app.handle_key(control_c).unwrap();
        assert_eq!(app.workspace.search_input(), None);
    }

    #[test]
    fn space_is_text_while_searching_and_opens_the_menu_otherwise() {
        let mut app = App::fixture();
        app.handle_key(key(KeyCode::Char('/'))).unwrap();
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(!app.which_key.is_open());
        assert_eq!(app.workspace.search_input(), Some(" "));
        app.handle_key(key(KeyCode::Esc)).unwrap();
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(app.which_key.is_open());
        app.handle_key(key(KeyCode::Char('f'))).unwrap();
        assert_eq!(app.workspace.search_input(), Some(""));
    }

    #[test]
    fn help_closes_with_q_and_does_not_quit() {
        let mut app = App::fixture();
        app.handle_key(key(KeyCode::Char('?'))).unwrap();
        assert_eq!(
            app.handle_key(key(KeyCode::Char('q'))).unwrap(),
            Effect::None
        );
        assert!(!app.show_help);
    }

    #[test]
    fn control_letters_do_not_type_into_forms() {
        let mut app = App::fixture();
        app.mode = Mode::CreateProject(CreateProjectState::new());
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
            .unwrap();
        assert!(
            app.pending_command.is_none(),
            "Ctrl+c on a clean form closes it through Esc"
        );
        assert!(matches!(app.mode, Mode::Workspace));
        app.mode = Mode::CreateProject(CreateProjectState::new());
        let control_f = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL);
        app.handle_key(control_f).unwrap();
        let Mode::CreateProject(form) = &app.mode else {
            panic!("form closed")
        };
        assert_eq!(
            form.status_label(),
            "INSERT",
            "Ctrl+F outside Path neither types nor opens"
        );
        app.handle_key(key(KeyCode::Tab)).unwrap();
        app.handle_key(control_f).unwrap();
        let Mode::CreateProject(form) = &app.mode else {
            panic!("form closed")
        };
        assert_eq!(
            form.status_label(),
            "NORMAL",
            "Ctrl+F in Path opens the folder picker"
        );
    }

    /// Waits out the dialog's guard against held and queued keys.
    fn past_guard() {
        std::thread::sleep(Confirm::GUARD);
    }

    #[test]
    fn delete_runs_only_after_an_explicit_yes() {
        let mut app = App::fixture();
        assert_eq!(
            app.handle_key(key(KeyCode::Char('d'))).unwrap(),
            Effect::None
        );
        let confirm = &app.pending_command.as_ref().unwrap().0;
        assert!(confirm.target.contains("session-0"), "{confirm:?}");
        assert!(confirm.scope.contains("unsaved work"), "{confirm:?}");
        // A held d or y right after the dialog opens never confirms.
        for held in ['d', 'y', 'j'] {
            assert_eq!(
                app.handle_key(key(KeyCode::Char(held))).unwrap(),
                Effect::None
            );
        }
        assert!(app.pending_command.is_some());
        past_guard();
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert!(app.pending_command.is_none());
        app.handle_key(key(KeyCode::Char('d'))).unwrap();
        past_guard();
        assert!(matches!(
            app.handle_key(key(KeyCode::Char('Y'))).unwrap(),
            Effect::Suspend(_)
        ));
        assert!(app.pending_command.is_none());
    }

    #[test]
    fn every_consequential_action_asks_with_target_and_consequence() {
        let mut app = App::fixture();
        app.handle_key(key(KeyCode::Char('u'))).unwrap();
        let (confirm, command) = app.pending_command.as_ref().unwrap();
        assert_eq!(confirm.title, "Update PDE?");
        assert!(confirm.scope.contains("reinstalls"), "{confirm:?}");
        assert_eq!(*command, workspace_core::workspace::update_command());
        past_guard();
        app.handle_key(key(KeyCode::Char('n'))).unwrap();
        assert!(app.pending_command.is_none());
        assert!(app.message.is_some(), "cancel says nothing changed");
    }

    #[test]
    fn confirm_dialog_shows_the_whole_consequence_at_80_columns() {
        let mut app = App::fixture();
        app.handle_key(key(KeyCode::Char('d'))).unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| crate::ui::tui::render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        let squashed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for expected in ["Kill session?", "tmux session-0", "unsaved work", "is lost"] {
            assert!(squashed.contains(expected), "{expected}: {squashed}");
        }
    }

    #[test]
    fn messages_expire_but_errors_wait_for_esc() {
        let mut app = App::fixture();
        app.say(Status::Error, "boom");
        app.message
            .take_if(|m| m.expired(std::time::Instant::now() + Message::TTL * 10));
        assert!(app.message.is_some(), "errors stay");
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert!(app.message.is_none(), "Esc acknowledges it");
        app.handle_key(key(KeyCode::Char('3'))).unwrap();
        assert!(
            app.message.is_none(),
            "changing focus leaves the hints visible"
        );
    }

    #[test]
    fn esc_does_not_quit_the_workspace_but_q_does() {
        let mut app = App::fixture();
        assert_eq!(app.handle_key(key(KeyCode::Esc)).unwrap(), Effect::None);
        assert_eq!(
            app.handle_key(key(KeyCode::Char('q'))).unwrap(),
            Effect::Quit
        );
    }

    #[test]
    fn details_are_modal_and_close_without_changing_form_input() {
        let mut app = App::fixture();
        app.handle_key(key(KeyCode::Char('v'))).unwrap();
        assert!(app.details.open);
        app.handle_key(key(KeyCode::Char('3'))).unwrap();
        assert_eq!(app.details.tab, 2);
        app.handle_key(key(KeyCode::Char('?'))).unwrap();
        assert!(app.show_help);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert!(!app.show_help);
        assert!(app.details.open);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert!(!app.details.open);
        app.mode = Mode::CreateProject(CreateProjectState::new());
        for c in ['v', 'i', 'a', 'j', 'k'] {
            app.handle_key(key(KeyCode::Char(c))).unwrap();
        }
        assert!(!app.details.open);
        assert!(matches!(app.mode, Mode::CreateProject(_)));
    }

    #[test]
    fn esc_keeps_a_changed_new_project_form_for_the_next_open() {
        let mut app = App::fixture();
        app.apply_local_effect(Effect::OpenCreateProject).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(matches!(app.mode, Mode::Workspace));
        app.apply_local_effect(Effect::OpenEditProject("other".into()))
            .unwrap();
        assert!(
            app.parked.is_some(),
            "an edit form does not take the new-project draft"
        );
        app.mode = Mode::Workspace;
        app.apply_local_effect(Effect::OpenCreateProject).unwrap();
        let Mode::CreateProject(form) = &app.mode else {
            panic!("form not open")
        };
        assert_eq!(form.edit_slug(), None);
        let message = app.message.as_ref().unwrap();
        assert!(message.text.starts_with("Your unsaved"), "{message:?}");
        assert!(app.parked.is_none());
    }
}
