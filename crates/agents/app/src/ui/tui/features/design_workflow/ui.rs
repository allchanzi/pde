//! Workflow view state and keyboard handling.
//!
//! Interaction model, shared with the other Factory views:
//! - Five views as tabs: `1` Findings, `2` Document, `3` Brief, `4` Jobs, `5` Tasks
//!   (`[`/`]` cycle). Digits only navigate; they never start a job.
//! - Workflow steps are capital letters available in every view:
//!   `W` write (draft, answers, revision), `R` review, `A` approve,
//!   `I` implement, `T` test stack. Paid or consequential steps always ask first.
//! - Findings are decided directly from the list or the detail with
//!   `a`/`r`/`d`/`u`; the cursor then moves to the next undecided finding.
//!   `c` comments, `x` toggles inclusion, `e` cycles the resolution.
//! - Text entry owns every printable key; `Esc` finishes editing and keeps
//!   the text. One-line confirmations take `y`/`Enter` or `n`/`Esc`.
use super::{
    engine::{Effect, Engine},
    model::*,
    store::Store,
    tasks_ui::TaskAction,
    text::TextField,
};
use crate::contracts::workflow::JobEvent;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    None,
    /// Leave the workflow view; jobs continue.
    Close,
    /// Show Factory help for the workflow context.
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Start,
    Brief,
    Import,
    Questions,
    /// Findings list and detail.
    Main,
    Document,
    ReviewConfirm,
    Feedback,
    Approve,
    Jobs,
    /// Read-only original brief, context files and author Q&A.
    BriefView,
    /// Hand the approved revision over for implementation.
    Implement,
    /// Implementation tasks of the approved revision.
    Tasks,
    /// Who runs this workflow's jobs.
    Team,
    /// QA test stack: compose file and service versions.
    Stack,
}

/// The tabbed views, in digit order.
pub(crate) const VIEWS: [(Page, &str); 6] = [
    (Page::Main, "Findings"),
    (Page::Document, "Document"),
    (Page::BriefView, "Brief"),
    (Page::Jobs, "Jobs"),
    (Page::Tasks, "Tasks"),
    (Page::Team, "Team"),
];

/// Where keyboard focus is on the Findings view. `Comment` and `Reason` are
/// only focused while their text is edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    List,
    Text,
    Comment,
    Reason,
}

/// Workflow steps, bound to capital letters in every view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Write,
    Review,
    Approve,
    Implement,
}

/// A one-line confirmation waiting for `y`/`Enter` or `n`/`Esc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Pending {
    Draft,
    Stop(JobRow),
    Retry(String),
    PlanTasks,
    Task(TaskAction, u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Filter {
    #[default]
    All,
    Undecided,
    Accepted,
    Rejected,
    Deferred,
}
impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Undecided => "Undecided",
            Self::Accepted => "Accepted",
            Self::Rejected => "Rejected",
            Self::Deferred => "Deferred",
        }
    }
    fn next(self) -> Self {
        match self {
            Self::All => Self::Undecided,
            Self::Undecided => Self::Accepted,
            Self::Accepted => Self::Rejected,
            Self::Rejected => Self::Deferred,
            Self::Deferred => Self::All,
        }
    }
    fn keeps(self, finding: &Finding) -> bool {
        match self {
            Self::All => true,
            Self::Undecided => finding.decision == Decision::Undecided,
            Self::Accepted => finding.decision == Decision::Accepted,
            Self::Rejected => finding.decision == Decision::Rejected,
            Self::Deferred => finding.decision == Decision::Deferred,
        }
    }
}

/// Generic form: text fields followed by a row of buttons. The first button
/// is the primary action, also bound to Ctrl+s.
#[derive(Clone, Debug, Default)]
pub(crate) struct Form {
    pub fields: Vec<TextField>,
    pub buttons: Vec<&'static str>,
    pub focus: usize,
    pub editing: bool,
    pub error: Option<String>,
}
impl Form {
    fn new(fields: Vec<TextField>, buttons: Vec<&'static str>) -> Self {
        Self {
            fields,
            buttons,
            ..Self::default()
        }
    }
    fn count(&self) -> usize {
        self.fields.len() + self.buttons.len()
    }
    pub fn button(&self) -> Option<usize> {
        self.focus.checked_sub(self.fields.len())
    }
    fn text(&self, index: usize) -> &str {
        &self.fields[index].text
    }
    fn typed(&self) -> bool {
        self.fields.iter().any(|f| !f.text.trim().is_empty())
    }
}

/// Clickable regions recorded while drawing, in screen coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Start(usize),
    Field(usize),
    FormButton(usize),
    Preview,
    /// A view tab in the header.
    Tab(usize),
    /// A workflow step in the bottom bar.
    Bar(usize),
    PageButton(usize),
    List,
    Finding(String),
    DetailText,
    Decision(usize),
    Resolution(usize),
    Include,
    Comment,
    Reason,
    Document,
    Jobs,
    JobRow(usize),
    Tasks,
    TaskRow(usize),
    ConfirmYes,
    ConfirmNo,
}

pub(crate) struct DesignWorkflow {
    state: PathBuf,
    project: PathBuf,
    program: PathBuf,
    pub engine: std::result::Result<Engine, String>,
    pub page: Page,
    /// The view a form or confirmation page returns to.
    came_from: Page,
    pub start_cursor: usize,
    pub form: Form,
    /// Unsaved New brief / Existing document input, kept across navigation.
    brief_draft: Option<Form>,
    import_draft: Option<Form>,
    /// Fixes queued in Temporal by sentui and gtui, listed on the Start page.
    pub fixes: Vec<fixes::Pending>,
    pub fixes_error: Option<String>,
    /// The fix the New brief came from; closed in Temporal once the brief is saved.
    taking: Option<String>,
    pub focus: Stop,
    /// Pane that editing returns to.
    return_focus: Stop,
    /// After the reject reason is entered, move on from this finding.
    advance_from: Option<String>,
    pub detail_open: bool,
    pub selected: Option<String>,
    pub filter: Filter,
    /// Revision whose findings are listed; None follows the latest reviewed one.
    pub revision: Option<u32>,
    pub detail_scroll: u16,
    pub comment: TextField,
    pub reason: TextField,
    /// Finding the comment/reason fields belong to.
    pub bound: Option<String>,
    pub editing: bool,
    pub doc_revision: Option<u32>,
    pub doc_scroll: u16,
    pub jobs_cursor: usize,
    pub tasks_cursor: usize,
    pub team_cursor: usize,
    /// Jobs and Tasks details show the exact model input instead of the overview.
    pub input_view: bool,
    pub preview_scroll: u16,
    pub confirm: Option<Pending>,
    pub notice: String,
    pub notice_error: bool,
    pub wide: bool,
    pub too_small: bool,
    pub vim: bool,
    /// Plain footer style: Shift+W instead of ⇧W.
    pub plain: bool,
    /// An assistant session is running: Implement pastes into it.
    pub assistant: bool,
    seen_findings: usize,
    pub new_findings: usize,
    ticks: u32,
    /// Mouse targets of the last frame; drawing takes `&self`, hence the cell.
    pub text_area: std::cell::Cell<ratatui::layout::Rect>,
    pub hits: std::cell::RefCell<Vec<(ratatui::layout::Rect, Hit)>>,
}

pub(super) fn plain(key: &KeyEvent) -> bool {
    !key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
}
pub(super) fn ctrl(key: &KeyEvent, ch: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(ch)
}
pub(super) const HALF_PAGE: u16 = 10;

fn brief_form(task: &str) -> Form {
    Form::new(
        vec![
            TextField::new("Task description", true, task),
            TextField::new("Document path (optional)", false, ""),
            TextField::new("Context files (optional, one per line)", true, ""),
        ],
        vec!["Save brief", "Save and draft", "Cancel"],
    )
}

impl DesignWorkflow {
    /// Open the project's workflow store. Errors stay visible on the Start page.
    pub fn open(state: PathBuf, project: PathBuf, program: PathBuf) -> Self {
        let engine =
            Store::open(&state, &project).and_then(|store| Engine::new(store, program.clone()));
        let seen = engine
            .as_ref()
            .ok()
            .and_then(|e| e.workflow.as_ref())
            .map_or(0, |w| w.findings.len());
        Self {
            state,
            project,
            program,
            engine,
            page: Page::Start,
            came_from: Page::Main,
            start_cursor: 0,
            form: Form::default(),
            brief_draft: None,
            import_draft: None,
            fixes: Vec::new(),
            fixes_error: None,
            taking: None,
            focus: Stop::List,
            return_focus: Stop::List,
            advance_from: None,
            detail_open: false,
            selected: None,
            filter: Filter::All,
            revision: None,
            detail_scroll: 0,
            comment: TextField::new("Comment", true, ""),
            reason: TextField::new("Reject reason", true, ""),
            bound: None,
            editing: false,
            doc_revision: None,
            doc_scroll: 0,
            jobs_cursor: 0,
            tasks_cursor: 0,
            team_cursor: 0,
            input_view: false,
            preview_scroll: 0,
            confirm: None,
            notice: String::new(),
            notice_error: false,
            wide: true,
            too_small: false,
            vim: false,
            plain: false,
            assistant: false,
            seen_findings: seen,
            new_findings: 0,
            ticks: 0,
            text_area: Default::default(),
            hits: Default::default(),
        }
    }
    pub fn project(&self) -> &std::path::Path {
        &self.project
    }
    pub fn workflow(&self) -> Option<&Workflow> {
        self.engine.as_ref().ok()?.workflow.as_ref()
    }
    /// Show the entry chooser, keeping every other view position.
    pub fn show_start(&mut self) {
        self.flush();
        self.stash_form();
        self.confirm = None;
        self.page = Page::Start;
        self.start_cursor = 0;
        self.load_fixes();
    }
    /// Read the fix inbox from Temporal; a failure is shown on the Start page.
    pub fn load_fixes(&mut self) {
        if cfg!(test) {
            return; // tests set `fixes` themselves and must not reach a local server
        }
        match fixes::Queue::from_env().pending() {
            Ok(list) => {
                self.fixes = list;
                self.fixes_error = None;
            }
            Err(error) => self.fixes_error = Some(error),
        }
        let last = self.start_options().len() + self.fixes.len() - 1;
        self.start_cursor = self.start_cursor.min(last);
    }
    /// The fix names a checkout other than this workflow's project.
    pub fn fix_elsewhere(&self, fix: &fixes::Fix) -> bool {
        let canonical = |p: &std::path::Path| p.canonicalize().ok();
        !fix.project.is_empty()
            && canonical(fix.project.as_ref()).is_none_or(|p| Some(p) != canonical(&self.project))
    }
    /// Open the fix as a prefilled New brief; saving the brief closes it in Temporal.
    fn take_fix(&mut self, index: usize) {
        let Some(pending) = self.fixes.get(index).cloned() else {
            return;
        };
        if self.fix_elsewhere(&pending.fix) {
            self.fail(format!(
                "This fix is for {}: open Factory there to take it.",
                pending.fix.project
            ));
        } else if self.brief_draft.is_some() {
            self.fail("An unsaved New brief is open: save or cancel it first.");
        } else if self.can_mutate() {
            self.brief_draft = Some(brief_form(&pending.fix.brief()));
            self.taking = Some(pending.id);
            self.go(Page::Brief);
            self.say("Fix loaded into the brief. Saving it removes the fix from the inbox.");
        }
    }
    fn dismiss_fix(&mut self, index: usize) {
        let Some(id) = self.fixes.get(index).map(|p| p.id.clone()) else {
            return;
        };
        match fixes::Queue::from_env().close(&id, "dismissed in factory") {
            Ok(()) => {
                self.fixes.remove(index);
                self.start_cursor = self.start_cursor.saturating_sub(1);
                self.say(format!("Fix {id} dismissed."));
            }
            Err(error) => self.fail(error),
        }
    }
    pub fn take_effects(&mut self) -> Vec<Effect> {
        match self.engine.as_mut() {
            Ok(engine) => std::mem::take(&mut engine.effects),
            Err(_) => Vec::new(),
        }
    }
    /// True while typed characters belong to a text field.
    pub fn text_entry(&self) -> bool {
        match self.page {
            Page::Brief | Page::Import | Page::Questions | Page::Feedback | Page::Stack => {
                self.form.editing
            }
            Page::Main => self.editing,
            _ => false,
        }
    }
    pub fn active_jobs(&self) -> bool {
        self.workflow().is_some_and(Workflow::busy)
    }
    pub(super) fn say(&mut self, text: impl Into<String>) {
        self.notice = text.into();
        self.notice_error = false;
    }
    pub(super) fn fail(&mut self, text: impl Into<String>) {
        self.notice = text.into();
        self.notice_error = true;
    }
    pub(super) fn report(&mut self, result: std::result::Result<(), String>, success: &str) {
        match result {
            Ok(()) => self.say(success),
            Err(error) => self.fail(error),
        }
    }
    pub fn set_size(&mut self, width: u16, height: u16) {
        self.wide = width >= 100 && height >= 28;
        self.too_small = width < 60 || height < 16;
        if self.wide {
            self.detail_open = false;
        } else if !self.detail_open && self.focus != Stop::List {
            // Keep the focused detail (or the edited text) visible in the single-pane layout.
            self.detail_open = true;
        }
    }

    /// Apply a provider job event. Selection is kept by ID; new findings are
    /// appended and announced instead of moving the cursor.
    pub fn on_event(&mut self, event: JobEvent) {
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        if let Err(error) = engine.on_event(event) {
            self.fail(format!("Could not record the job result: {error}"));
        }
        let count = self.workflow().map_or(0, |w| w.findings.len());
        if count > self.seen_findings {
            self.new_findings += count - self.seen_findings;
            self.seen_findings = count;
        }
    }
    /// Periodic refresh of the working document/evidence identity.
    pub fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        if let Ok(engine) = self.engine.as_mut() {
            engine.poll_stack();
            if self.ticks.is_multiple_of(60) {
                engine.refresh_live();
            }
        }
    }

    // ----- findings selection -------------------------------------------------

    /// Revision whose findings are shown.
    pub fn shown_revision(&self) -> Option<u32> {
        let workflow = self.workflow()?;
        self.revision
            .filter(|r| workflow.revisions.iter().any(|v| v.number == *r))
            .or_else(|| workflow.attempts.last().map(|a| a.revision))
            .or_else(|| workflow.latest_revision().map(|r| r.number))
    }
    pub fn visible(&self) -> Vec<&Finding> {
        let Some(workflow) = self.workflow() else {
            return Vec::new();
        };
        let revision = self.shown_revision();
        workflow
            .findings
            .iter()
            .filter(|f| Some(f.revision) == revision && self.filter.keeps(f))
            .collect()
    }
    /// The finding the detail shows: the one being edited, the selected one,
    /// or an explicit fallback.
    pub fn current(&self) -> Option<&Finding> {
        if self.editing
            && let Some(id) = &self.bound
            && let Some(finding) = self
                .workflow()
                .and_then(|w| w.findings.iter().find(|f| &f.id == id))
        {
            return Some(finding);
        }
        let visible = self.visible();
        self.selected
            .as_ref()
            .and_then(|id| visible.iter().find(|f| &f.id == id).copied())
            .or_else(|| visible.first().copied())
    }
    pub fn selection_hidden(&self) -> Option<&str> {
        let id = self.selected.as_deref()?;
        (!self.visible().iter().any(|f| f.id == id)).then_some(id)
    }
    fn move_selection(&mut self, delta: isize) {
        let ids: Vec<String> = self.visible().iter().map(|f| f.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let index = self
            .current()
            .and_then(|c| ids.iter().position(|id| *id == c.id))
            .unwrap_or(0);
        let next = (index as isize + delta).clamp(0, ids.len() as isize - 1) as usize;
        self.select(Some(ids[next].clone()));
    }
    fn select(&mut self, id: Option<String>) {
        if id != self.selected {
            self.flush();
            self.selected = id;
            self.detail_scroll = 0;
        }
    }
    /// Select the next undecided finding after `from` (wrapping), if any is visible.
    fn advance(&mut self, from: &str) {
        let Some(workflow) = self.workflow() else {
            return;
        };
        let revision = self.shown_revision();
        let order: Vec<&Finding> = workflow
            .findings
            .iter()
            .filter(|f| Some(f.revision) == revision)
            .collect();
        let start = order.iter().position(|f| f.id == from).map_or(0, |p| p + 1);
        let next = order
            .iter()
            .cycle()
            .skip(start)
            .take(order.len())
            .find(|f| f.id != from && f.decision == Decision::Undecided && self.filter.keeps(f))
            .map(|f| f.id.clone());
        if let Some(next) = next {
            self.select(Some(next));
        }
    }
    /// Bind the comment fields to the current finding, saving the previous one.
    /// While text is edited the binding never changes underneath it.
    pub fn bind(&mut self) {
        if self.editing {
            return;
        }
        let id = self.current().map(|f| f.id.clone());
        self.bind_to(id);
    }
    fn bind_to(&mut self, id: Option<String>) {
        if id == self.bound {
            return;
        }
        self.flush();
        self.editing = false;
        let texts = id.as_ref().and_then(|id| {
            self.workflow()?
                .findings
                .iter()
                .find(|f| &f.id == id)
                .map(|f| (f.comment.clone(), f.reason.clone()))
        });
        match texts {
            Some((comment, reason)) => {
                self.comment = TextField::new("Comment", true, &comment);
                self.reason = TextField::new("Reject reason", true, &reason);
                self.bound = id;
            }
            None => self.bound = None,
        }
    }
    /// Persist comment drafts and answers at a navigation boundary.
    pub fn flush(&mut self) {
        let mut errors = Vec::new();
        if let (Some(id), Ok(engine)) = (self.bound.clone(), self.engine.as_mut()) {
            for (reason, field) in [(false, &self.comment), (true, &self.reason)] {
                if let Err(error) = engine.set_text(&id, reason, &field.text) {
                    errors.push(error);
                }
            }
        }
        if let Ok(engine) = self.engine.as_mut() {
            match self.page {
                Page::Questions => {
                    for (index, field) in self.form.fields.iter().enumerate() {
                        if let Err(error) = engine.set_answer(index, &field.text) {
                            errors.push(error);
                        }
                    }
                }
                Page::Feedback => {
                    if let Some(field) = self.form.fields.first()
                        && let Err(error) = engine.set_request(&field.text)
                    {
                        errors.push(error);
                    }
                }
                _ => {}
            }
        }
        if let Some(error) = errors.into_iter().next() {
            self.fail(format!("Draft not saved: {error}"));
        }
    }
    /// Keep typed New brief / Existing document input when leaving the form.
    fn stash_form(&mut self) {
        let slot = match self.page {
            Page::Brief => &mut self.brief_draft,
            Page::Import => &mut self.import_draft,
            _ => return,
        };
        if self.form.typed() {
            let mut form = std::mem::take(&mut self.form);
            form.editing = false;
            *slot = Some(form);
        }
    }

    // ----- pages ----------------------------------------------------------------

    pub fn is_view(page: Page) -> bool {
        VIEWS.iter().any(|(p, _)| *p == page)
    }
    pub(super) fn go(&mut self, page: Page) {
        self.flush();
        if page != self.page {
            self.stash_form();
        }
        if Self::is_view(self.page) && !Self::is_view(page) {
            self.came_from = self.page;
        }
        self.confirm = None;
        self.page = page;
        self.form.editing = false;
        match page {
            Page::Brief => {
                self.form = self.brief_draft.take().unwrap_or_else(|| brief_form(""));
            }
            Page::Stack => {
                let stack = self.workflow().map(|w| w.stack.clone()).unwrap_or_default();
                self.form = Form::new(
                    vec![
                        TextField::new("Compose file", false, &stack.compose),
                        TextField::new(
                            "Versions of other services (service=branch|tag|commit, one per line)",
                            true,
                            &stack.versions,
                        ),
                    ],
                    vec!["Save", "Start stack", "Cancel"],
                );
            }
            Page::Import => {
                self.form = self.import_draft.take().unwrap_or_else(|| {
                    Form::new(
                        vec![
                            TextField::new("Existing Markdown document", false, ""),
                            TextField::new("Context files (optional, one per line)", true, ""),
                        ],
                        vec!["Import", "Cancel"],
                    )
                });
            }
            Page::Questions => {
                let questions = self
                    .workflow()
                    .and_then(Workflow::pending_questions)
                    .map(|e| (e.questions.clone(), e.answers.clone()))
                    .unwrap_or_default();
                let fields = questions
                    .1
                    .iter()
                    .map(|answer| TextField::new("Answer", true, answer))
                    .collect();
                self.form = Form::new(fields, vec!["Continue", "Back"]);
            }
            Page::Feedback => {
                let draft = self
                    .workflow()
                    .map(|w| w.request_draft.clone())
                    .unwrap_or_default();
                self.form = Form::new(
                    vec![TextField::new(
                        "Additional change request (optional)",
                        true,
                        &draft,
                    )],
                    vec![
                        "Submit to author",
                        "Ship to tasks",
                        "Export / copy",
                        "Cancel",
                    ],
                );
                self.preview_scroll = 0;
            }
            Page::Document => {
                self.doc_revision = self
                    .workflow()
                    .and_then(|w| w.latest_revision().map(|r| r.number));
                self.doc_scroll = 0;
            }
            Page::Approve | Page::ReviewConfirm | Page::Implement => {
                self.doc_scroll = 0;
                if let Ok(engine) = self.engine.as_mut() {
                    engine.refresh_live();
                }
            }
            Page::Jobs => {
                self.jobs_cursor = 0;
                self.doc_scroll = 0;
            }
            Page::BriefView => self.doc_scroll = 0,
            Page::Tasks => {
                let last = self.tasks().len().saturating_sub(1);
                self.select_task(self.tasks_cursor.min(last));
                if let Ok(engine) = self.engine.as_mut() {
                    engine.refresh_live();
                }
            }
            Page::Team => {
                self.team_cursor = 0;
                if let Ok(engine) = self.engine.as_mut() {
                    let _ = engine.load_roles();
                }
            }
            Page::Start | Page::Main => {}
        }
    }
    /// Leave a form or confirmation page for the view it was opened from.
    fn back(&mut self) {
        let page = if self.workflow().is_some() {
            self.came_from
        } else {
            Page::Start
        };
        self.go(page);
    }
    /// Switch to the n-th tab (0-based). Already there: nothing changes.
    pub fn show_view(&mut self, index: usize) {
        let Some((page, _)) = VIEWS.get(index).copied() else {
            return;
        };
        if self.page == page {
            return;
        }
        let Some(workflow) = self.workflow() else {
            self.fail("Create or import a workflow first.");
            return;
        };
        if page == Page::Document && workflow.revisions.is_empty() {
            let document = workflow.document.clone();
            self.fail(format!(
                "No document revision yet: [W]rite draft generates {document}."
            ));
            return;
        }
        self.go(page);
    }
    fn view_index(&self) -> Option<usize> {
        VIEWS.iter().position(|(p, _)| *p == self.page)
    }
    pub fn start_options(&self) -> Vec<&'static str> {
        let mut options = Vec::new();
        if self.workflow().is_some() {
            options.push("Continue saved workflow");
        }
        options.extend(["New brief", "Existing document"]);
        if self.engine.is_err() {
            options.push("Try again");
        }
        options
    }

    pub fn paste(&mut self, text: &str) {
        if !self.text_entry() {
            self.say("Paste ignored: start editing a text field first ([c]omment, or Enter on a form field).");
            return;
        }
        match self.page {
            Page::Main => {
                if self.focus == Stop::Reason {
                    self.reason.insert(text);
                } else {
                    self.comment.insert(text);
                }
            }
            _ => {
                let focus = self.form.focus;
                if let Some(field) = self.form.fields.get_mut(focus) {
                    field.insert(text);
                }
            }
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        if self.too_small && !self.text_entry() {
            return if key.code == KeyCode::Esc {
                Outcome::Close
            } else {
                Outcome::None
            };
        }
        if self.confirm.is_some() && !self.text_entry() {
            self.confirm_key(key);
            return Outcome::None;
        }
        if !self.text_entry() {
            // Messages last until the next action; warnings have their own line.
            self.notice.clear();
            if plain(&key) && key.code == KeyCode::Char('?') {
                return Outcome::Help;
            }
        }
        match self.page {
            Page::Start => self.start_key(key),
            Page::Brief | Page::Import | Page::Questions | Page::Feedback | Page::Stack => {
                self.form_key(key);
                Outcome::None
            }
            Page::Main
            | Page::Document
            | Page::BriefView
            | Page::Jobs
            | Page::Tasks
            | Page::Team => {
                if !self.text_entry()
                    && let Some(outcome) = self.view_key(key)
                {
                    return outcome;
                }
                match self.page {
                    Page::Main => self.main_key(key),
                    Page::Jobs => {
                        self.jobs_key(key);
                        Outcome::None
                    }
                    Page::Tasks => {
                        self.tasks_key(key);
                        Outcome::None
                    }
                    Page::Team => {
                        self.team_key(key);
                        Outcome::None
                    }
                    _ => {
                        self.reader_key(key);
                        Outcome::None
                    }
                }
            }
            Page::ReviewConfirm | Page::Approve | Page::Implement => {
                self.step_page_key(key);
                Outcome::None
            }
        }
    }
    /// Keys shared by the tabbed views (never during text entry).
    fn view_key(&mut self, key: KeyEvent) -> Option<Outcome> {
        if !plain(&key) {
            return None;
        }
        match key.code {
            KeyCode::Char(ch @ '1'..='6') => self.show_view(ch as usize - '1' as usize),
            KeyCode::Char(ch @ ('[' | ']')) => {
                let index = self.view_index().unwrap_or(0);
                let next = if ch == ']' {
                    (index + 1) % VIEWS.len()
                } else {
                    (index + VIEWS.len() - 1) % VIEWS.len()
                };
                // Skip Document while there is no revision.
                let skip = self.workflow().is_some_and(|w| w.revisions.is_empty())
                    && VIEWS[next].0 == Page::Document;
                let next = if skip {
                    if ch == ']' {
                        (next + 1) % VIEWS.len()
                    } else {
                        (next + VIEWS.len() - 1) % VIEWS.len()
                    }
                } else {
                    next
                };
                self.show_view(next);
            }
            KeyCode::Char('W') => self.command(Command::Write),
            KeyCode::Char('R') => self.command(Command::Review),
            KeyCode::Char('A') => self.command(Command::Approve),
            KeyCode::Char('I') => self.command(Command::Implement),
            KeyCode::Char('T') => self.go(Page::Stack),
            KeyCode::Char('q') => {
                self.flush();
                return Some(Outcome::Close);
            }
            _ => return None,
        }
        Some(Outcome::None)
    }
    fn confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => self.run_confirm(),
            KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                self.confirm = None;
                self.say("Cancelled.");
            }
            _ => {}
        }
    }
    fn run_confirm(&mut self) {
        let Some(pending) = self.confirm.take() else {
            return;
        };
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        match pending {
            Pending::PlanTasks => {
                let result = engine.plan_tasks();
                self.report(
                    result,
                    "Task planning started; it uses your provider allowance.",
                );
            }
            Pending::Task(action, number) => self.confirm_task(action, number),
            Pending::Draft => {
                let result = engine.start_author(None);
                self.report(
                    result,
                    "Draft job started; it uses your provider allowance.",
                );
            }
            Pending::Stop(row) => {
                let result = match row {
                    JobRow::Author(_) => engine.stop_author(),
                    JobRow::Check { .. } => engine.stop_review(),
                };
                self.report(result, "Stop requested for the selected job only.");
            }
            Pending::Retry(attempt) => {
                let result = engine.retry(&attempt);
                self.report(
                    result,
                    "Retry started as a new review attempt for the same revision.",
                );
            }
        }
    }
    /// The question a pending confirmation asks.
    pub fn confirm_text(&self) -> Option<String> {
        let pending = self.confirm.as_ref()?;
        let workflow = self.workflow()?;
        Some(match pending {
            Pending::PlanTasks => format!(
                "Split approved {} into tasks? It uses your provider allowance.",
                workflow.document
            ),
            Pending::Task(action, number) => self.task_question(*action, *number),
            Pending::Draft => format!(
                "Start a draft job for {}? It uses your provider allowance.",
                workflow.document
            ),
            Pending::Stop(JobRow::Author(_)) => "Stop the running author job?".into(),
            Pending::Stop(JobRow::Check { attempt, .. }) => {
                let number = workflow
                    .attempts
                    .iter()
                    .find(|a| &a.id == attempt)
                    .map_or(0, |a| a.number);
                format!("Stop Review {number} (its running and queued checks)?")
            }
            Pending::Retry(attempt) => {
                let number = workflow
                    .attempts
                    .iter()
                    .find(|a| &a.id == attempt)
                    .map_or(0, |a| a.number);
                format!(
                    "Retry the unfinished checks of Review {number}? Uses your provider allowance."
                )
            }
        })
    }

    fn start_key(&mut self, key: KeyEvent) -> Outcome {
        let options = self.start_options();
        // Rows: the options, then the fix inbox.
        let rows = options.len() + self.fixes.len();
        let fix = self.start_cursor.checked_sub(options.len());
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.start_cursor = (self.start_cursor + 1) % rows;
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.start_cursor = (self.start_cursor + rows - 1) % rows;
            }
            KeyCode::Char('g') | KeyCode::Home => self.start_cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.start_cursor = rows - 1,
            _ if ctrl(&key, 'r') => {
                self.load_fixes();
                self.say(format!("Fix inbox: {} waiting.", self.fixes.len()));
            }
            KeyCode::Char('d') => match fix {
                Some(index) => self.dismiss_fix(index),
                None => self.fail("Move to a fix in the inbox to dismiss it."),
            },
            KeyCode::Enter | KeyCode::Char('l' | ' ') if fix.is_some() => {
                self.take_fix(fix.unwrap_or_default());
            }
            KeyCode::Enter | KeyCode::Char('l' | ' ') => {
                match options.get(self.start_cursor).copied() {
                    Some("Continue saved workflow") => {
                        let page = if Self::is_view(self.came_from) {
                            self.came_from
                        } else {
                            Page::Main
                        };
                        self.go(page);
                    }
                    Some("New brief") if self.can_mutate() => self.go(Page::Brief),
                    Some("Existing document") if self.can_mutate() => self.go(Page::Import),
                    Some("Try again") => {
                        *self = Self {
                            vim: self.vim,
                            assistant: self.assistant,
                            ..Self::open(
                                self.state.clone(),
                                self.project.clone(),
                                self.program.clone(),
                            )
                        };
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Outcome::None
    }
    fn can_mutate(&mut self) -> bool {
        match &self.engine {
            Err(error) => {
                let error = error.clone();
                self.fail(error);
                false
            }
            Ok(engine) if engine.workflow.as_ref().is_some_and(Workflow::busy) => {
                self.fail(
                    "A job is still active. Stop it in [4] Jobs or [5] Tasks before starting a new workflow.",
                );
                false
            }
            Ok(engine) => match engine.no_open_worktrees("starting a new workflow") {
                Ok(()) => true,
                Err(error) => {
                    self.fail(error);
                    false
                }
            },
        }
    }

    fn form_key(&mut self, key: KeyEvent) {
        let count = self.form.count();
        if ctrl(&key, 's') {
            if self.form.editing {
                self.form.editing = false;
                self.flush();
            }
            if let Some(primary) = self.form.buttons.first().copied() {
                self.form_button(primary);
            }
            return;
        }
        if self.form.editing {
            match key.code {
                KeyCode::Esc => {
                    self.form.editing = false;
                    self.flush();
                }
                KeyCode::Tab | KeyCode::BackTab => {
                    self.form.editing = false;
                    self.flush();
                    self.form.focus = if key.code == KeyCode::Tab {
                        (self.form.focus + 1) % count
                    } else {
                        (self.form.focus + count - 1) % count
                    };
                }
                KeyCode::Enter if !self.form.fields[self.form.focus].multiline => {
                    self.form.editing = false;
                    self.form.focus = (self.form.focus + 1) % count;
                }
                _ => {
                    let focus = self.form.focus;
                    self.form.fields[focus].key(key);
                }
            }
            return;
        }
        let plain = plain(&key);
        match key.code {
            KeyCode::Esc => self.back(),
            KeyCode::Tab | KeyCode::Down => self.form.focus = (self.form.focus + 1) % count,
            KeyCode::Char('j') if plain => self.form.focus = (self.form.focus + 1) % count,
            KeyCode::BackTab | KeyCode::Up => {
                self.form.focus = (self.form.focus + count - 1) % count
            }
            KeyCode::Char('k') if plain => self.form.focus = (self.form.focus + count - 1) % count,
            KeyCode::Left | KeyCode::Char('h') if self.form.button().is_some_and(|b| b > 0) => {
                self.form.focus -= 1
            }
            KeyCode::Right | KeyCode::Char('l')
                if self.form.button().is_some() && self.form.focus + 1 < count =>
            {
                self.form.focus += 1
            }
            KeyCode::PageDown => self.preview_scroll = self.preview_scroll.saturating_add(5),
            KeyCode::PageUp => self.preview_scroll = self.preview_scroll.saturating_sub(5),
            KeyCode::Char('d') if ctrl(&key, 'd') => {
                self.preview_scroll = self.preview_scroll.saturating_add(5)
            }
            KeyCode::Char('u') if ctrl(&key, 'u') => {
                self.preview_scroll = self.preview_scroll.saturating_sub(5)
            }
            KeyCode::Enter | KeyCode::Char('i') if self.form.focus < self.form.fields.len() => {
                self.form.editing = true
            }
            KeyCode::Enter => {
                if let Some(button) = self.form.button() {
                    let label = self.form.buttons[button];
                    self.form_button(label);
                }
            }
            _ => {}
        }
    }
    fn form_button(&mut self, label: &str) {
        self.form.error = None;
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        let result: std::result::Result<Option<String>, String> = match label {
            "Cancel" | "Back" => {
                // An explicit Cancel discards an unsaved brief; Esc keeps it.
                if matches!(self.page, Page::Brief | Page::Import) {
                    self.form = Form::default();
                    self.taking = None;
                }
                self.back();
                return;
            }
            "Save brief" | "Save and draft" => {
                let (brief, document, evidence) = (
                    self.form.text(0).to_owned(),
                    self.form.text(1).to_owned(),
                    self.form.text(2).to_owned(),
                );
                let saved = engine.create_brief(&brief, &document, &evidence);
                // The brief now holds the fix; a failed close leaves it in the inbox to dismiss.
                let closed = match (&saved, self.taking.take()) {
                    (Ok(()), Some(id)) => fixes::Queue::from_env()
                        .close(&id, &format!("brief saved in {}", self.project.display()))
                        .err()
                        .map(|e| format!(" The fix stays in the inbox: {e}"))
                        .unwrap_or_default(),
                    (Err(_), taking) => {
                        self.taking = taking;
                        String::new()
                    }
                    (Ok(()), None) => String::new(),
                };
                saved
                    .and_then(|()| {
                        if label == "Save and draft" {
                            engine.start_author(None).map(|()| {
                                Some("Brief saved. Draft job started; it uses your provider allowance.".into())
                            })
                        } else {
                            Ok(Some("Brief saved and skeleton created. Edit it yourself, or [W]rite draft lets the author write it (uses your provider allowance).".into()))
                        }
                    })
                    .map(|message: Option<String>| message.map(|m| m + &closed))
            }
            "Import" => {
                let (document, evidence) =
                    (self.form.text(0).to_owned(), self.form.text(1).to_owned());
                engine.import(&document, &evidence).map(|()| {
                    Some("Document imported as v1. The original file was not changed. [R]eview starts the checks.".into())
                })
            }
            "Continue" => {
                for (index, field) in self.form.fields.iter().enumerate() {
                    if let Err(error) = engine.set_answer(index, &field.text) {
                        self.form.error = Some(error);
                        return;
                    }
                }
                engine
                    .continue_answers()
                    .map(|()| Some("Answers sent. The author job is running.".into()))
            }
            "Submit to author" => {
                let request = self.form.text(0).to_owned();
                engine
                    .submit_feedback(&request)
                    .map(|()| Some("Feedback submitted. A revision job is running.".into()))
            }
            "Ship to tasks" => {
                let request = self.form.text(0).to_owned();
                match engine.ship(&request) {
                    Ok(revision) => {
                        // Before implementation: the versions the test stack pulls.
                        self.form.fields[0].text.clear();
                        self.go(Page::Stack);
                        self.say(format!("Review notes added, v{revision} approved; task planning started (uses your provider allowance). Set the test stack versions, or Esc."));
                        return;
                    }
                    Err(error) => Err(error),
                }
            }
            "Save" | "Start stack" => {
                let stack = super::stack::Stack {
                    compose: self.form.text(0).trim().to_owned(),
                    versions: self.form.text(1).to_owned(),
                };
                engine.set_stack(stack).and_then(|()| {
                    if label == "Save" {
                        Ok(Some("Test stack saved.".into()))
                    } else {
                        engine.start_stack().map(|log| {
                            Some(format!(
                                "Test stack starting (Pants builds, Docker pulls); log: {log}"
                            ))
                        })
                    }
                })
            }
            "Export / copy" => {
                let request = self.form.text(0).to_owned();
                match engine.export_feedback(&request) {
                    Ok(path) => {
                        self.say(format!(
                            "Feedback exported to {path}; clipboard copy requested."
                        ));
                        return;
                    }
                    Err(error) => Err(error),
                }
            }
            _ => Ok(None),
        };
        match result {
            Ok(message) => {
                if label == "Submit to author" || label == "Ship to tasks" {
                    self.form.fields[0].text.clear();
                }
                self.focus = Stop::List;
                self.selected = None;
                self.bound = None;
                self.page = Page::Main;
                self.came_from = Page::Main;
                self.seen_findings = self.workflow().map_or(0, |w| w.findings.len());
                if let Some(message) = message {
                    self.say(message);
                }
            }
            // The input stays in the form so nothing typed is lost.
            Err(error) => self.form.error = Some(error),
        }
    }

    fn finish_editing(&mut self) {
        self.editing = false;
        self.flush();
        self.focus = self.return_focus;
        if !self.wide && self.focus == Stop::List {
            self.detail_open = false;
        }
        if let Some(id) = self.advance_from.take() {
            self.advance(&id);
        }
    }
    fn open_detail(&mut self) {
        if let Some(id) = self.current().map(|f| f.id.clone()) {
            self.select(Some(id));
            self.detail_open = !self.wide;
            self.focus = Stop::Text;
        }
    }
    fn close_detail(&mut self) {
        self.detail_open = false;
        self.focus = Stop::List;
    }
    fn main_key(&mut self, key: KeyEvent) -> Outcome {
        self.bind();
        // The arrival announcement lasts until the user acts again.
        self.new_findings = 0;
        if self.editing {
            let field = if self.focus == Stop::Reason {
                &mut self.reason
            } else {
                &mut self.comment
            };
            match key.code {
                KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab => self.finish_editing(),
                _ => {
                    field.key(key);
                }
            }
            return Outcome::None;
        }
        let plain = plain(&key);
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                if self.focus == Stop::List {
                    self.open_detail();
                } else {
                    self.close_detail();
                }
                return Outcome::None;
            }
            KeyCode::Esc => {
                if self.focus == Stop::List {
                    self.flush();
                    return Outcome::Close;
                }
                self.close_detail();
                return Outcome::None;
            }
            KeyCode::Char('f') if plain => {
                self.filter = self.filter.next();
                let hidden = self.selection_hidden().map(str::to_owned);
                match (hidden, self.current().map(|f| f.id.clone())) {
                    (Some(id), Some(shown)) => self.say(format!(
                        "Filter {}: {id} is hidden; showing {shown}. Clearing the filter restores {id}.",
                        self.filter.label()
                    )),
                    (Some(id), None) => self.say(format!(
                        "Filter {}: no matches; {id} is hidden.",
                        self.filter.label()
                    )),
                    _ => self.say(format!("Filter: {}", self.filter.label())),
                }
                return Outcome::None;
            }
            KeyCode::Char(ch @ ('<' | '>')) => {
                self.cycle_revision(ch == '>');
                return Outcome::None;
            }
            KeyCode::Char('b') if plain => {
                self.go(Page::BriefView);
                return Outcome::None;
            }
            KeyCode::Char('a') if plain => {
                self.decide_key(Decision::Accepted);
                return Outcome::None;
            }
            KeyCode::Char('d') if plain => {
                self.decide_key(Decision::Deferred);
                return Outcome::None;
            }
            KeyCode::Char('u') if plain => {
                self.decide_key(Decision::Undecided);
                return Outcome::None;
            }
            KeyCode::Char('r') if plain => {
                self.reject_key();
                return Outcome::None;
            }
            KeyCode::Char('c') if plain => {
                self.edit(Stop::Comment, None);
                return Outcome::None;
            }
            KeyCode::Char('x') if plain => {
                self.toggle_include();
                return Outcome::None;
            }
            KeyCode::Char('e') if plain => {
                self.cycle_resolution();
                return Outcome::None;
            }
            _ => {}
        }
        match self.focus {
            Stop::List => match key.code {
                KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
                KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
                KeyCode::Home | KeyCode::Char('g') => self.move_selection(-10_000),
                KeyCode::End | KeyCode::Char('G') => self.move_selection(10_000),
                KeyCode::PageDown => self.move_selection(HALF_PAGE as isize),
                KeyCode::PageUp => self.move_selection(-(HALF_PAGE as isize)),
                _ if ctrl(&key, 'd') || ctrl(&key, 'f') => self.move_selection(HALF_PAGE as isize),
                _ if ctrl(&key, 'u') || ctrl(&key, 'b') => {
                    self.move_selection(-(HALF_PAGE as isize))
                }
                KeyCode::Enter | KeyCode::Char('l' | ' ') | KeyCode::Right => self.open_detail(),
                _ => {}
            },
            _ => match key.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    self.detail_scroll = self.detail_scroll.saturating_add(1)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.detail_scroll = self.detail_scroll.saturating_sub(1)
                }
                KeyCode::PageDown => {
                    self.detail_scroll = self.detail_scroll.saturating_add(HALF_PAGE)
                }
                KeyCode::PageUp => {
                    self.detail_scroll = self.detail_scroll.saturating_sub(HALF_PAGE)
                }
                _ if ctrl(&key, 'd') || ctrl(&key, 'f') => {
                    self.detail_scroll = self.detail_scroll.saturating_add(HALF_PAGE)
                }
                _ if ctrl(&key, 'u') || ctrl(&key, 'b') => {
                    self.detail_scroll = self.detail_scroll.saturating_sub(HALF_PAGE)
                }
                KeyCode::Home | KeyCode::Char('g') => self.detail_scroll = 0,
                KeyCode::End | KeyCode::Char('G') => self.detail_scroll = 10_000,
                KeyCode::Char('h') | KeyCode::Left => self.close_detail(),
                _ => {}
            },
        }
        Outcome::None
    }
    /// Decide from the keyboard; a first decision moves on to the next undecided finding.
    fn decide_key(&mut self, decision: Decision) {
        let Some((id, was)) = self.current().map(|f| (f.id.clone(), f.decision)) else {
            self.fail("No finding to decide.");
            return;
        };
        self.decide(decision);
        let now = self
            .workflow()
            .and_then(|w| w.findings.iter().find(|f| f.id == id))
            .map(|f| f.decision);
        if was == Decision::Undecided && decision != Decision::Undecided && now == Some(decision) {
            self.advance(&id);
        }
    }
    /// Reject and type the reason right away; Esc saves it and moves on.
    fn reject_key(&mut self) {
        let Some((id, was)) = self.current().map(|f| (f.id.clone(), f.decision)) else {
            self.fail("No finding to reject.");
            return;
        };
        if was != Decision::Rejected {
            self.decide(Decision::Rejected);
        }
        let rejected = self
            .workflow()
            .and_then(|w| w.findings.iter().find(|f| f.id == id))
            .is_some_and(|f| f.decision == Decision::Rejected);
        if !rejected {
            return;
        }
        self.edit(Stop::Reason, Some(id.clone()));
        if was == Decision::Undecided {
            self.advance_from = Some(id);
        }
    }
    /// Start editing the comment or reason of `id` (default: the current finding).
    fn edit(&mut self, target: Stop, id: Option<String>) {
        let Some(id) = id.or_else(|| self.current().map(|f| f.id.clone())) else {
            self.fail("No finding selected.");
            return;
        };
        self.bind_to(Some(id));
        self.return_focus = if self.focus == Stop::List {
            Stop::List
        } else {
            Stop::Text
        };
        if !self.wide {
            self.detail_open = true;
        }
        self.focus = target;
        self.editing = true;
    }
    fn cycle_resolution(&mut self) {
        let Some((decision, resolution)) = self.current().map(|f| (f.decision, f.resolution))
        else {
            self.fail("No finding selected.");
            return;
        };
        if decision != Decision::Accepted {
            self.fail("Resolution applies to accepted findings: [a]ccept it first.");
            return;
        }
        let index = Resolution::ALL
            .iter()
            .position(|r| *r == resolution)
            .unwrap_or(0);
        self.set_resolution(Resolution::ALL[(index + 1) % Resolution::ALL.len()]);
    }
    fn cycle_revision(&mut self, forward: bool) {
        let Some(workflow) = self.workflow() else {
            return;
        };
        let numbers: Vec<u32> = workflow.revisions.iter().map(|r| r.number).collect();
        let Some(current) = self.shown_revision() else {
            return;
        };
        let index = numbers.iter().position(|n| *n == current).unwrap_or(0);
        let next = if forward {
            (index + 1).min(numbers.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.flush();
        self.revision = Some(numbers[next]);
        self.say(format!("Showing findings for document v{}.", numbers[next]));
    }
    fn with_current(
        &mut self,
        change: impl FnOnce(&mut Engine, &str) -> std::result::Result<String, String>,
    ) {
        let Some(id) = self.current().map(|f| f.id.clone()) else {
            self.fail("Select a finding first.");
            return;
        };
        self.selected = Some(id.clone());
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        match change(engine, &id) {
            Ok(message) => self.say(message),
            Err(error) => self.fail(format!("Not saved: {error}")),
        }
    }
    fn decide(&mut self, decision: Decision) {
        self.with_current(|engine, id| {
            engine.decide(id, decision).map(|()| {
                format!(
                    "{id}: {} (saved; [u] undoes). A decision does not change the document.",
                    decision.label()
                )
            })
        });
    }
    fn set_resolution(&mut self, resolution: Resolution) {
        self.with_current(|engine, id| {
            engine
                .resolve(id, resolution)
                .map(|()| format!("{id}: {} (saved).", resolution.label()))
        });
    }
    fn toggle_include(&mut self) {
        self.with_current(|engine, id| {
            engine.toggle_include(id).map(|include| {
                format!(
                    "{id} {} the next author feedback.",
                    if include {
                        "is included in"
                    } else {
                        "is excluded from"
                    }
                )
            })
        });
    }
    pub fn author_label(&self) -> &'static str {
        match self.workflow() {
            Some(w) if w.pending_questions().is_some() => "Questions",
            Some(w) if w.revisions.is_empty() => "Draft",
            _ => "Revise",
        }
    }
    /// The workflow steps of the bottom bar, with their labels.
    pub fn bar(&self) -> Vec<(String, Command)> {
        let w = self.shift('W');
        let write = match self.author_label() {
            "Questions" => format!("[{w}] Answer questions"),
            "Draft" => format!("[{w}]rite draft"),
            _ => format!("[{w}]rite revision"),
        };
        vec![
            (write, Command::Write),
            (format!("[{}]eview", self.shift('R')), Command::Review),
            (format!("[{}]pprove", self.shift('A')), Command::Approve),
            (format!("[{}]mplement", self.shift('I')), Command::Implement),
        ]
    }
    /// A Shift letter as shown in bars and hints.
    pub fn shift(&self, letter: char) -> String {
        if self.plain {
            format!("Shift+{letter}")
        } else {
            format!("⇧{letter}")
        }
    }
    pub fn command(&mut self, command: Command) {
        if self.workflow().is_none() {
            self.fail("Create or import a workflow first.");
            return;
        }
        match command {
            Command::Write => match self.author_label() {
                "Questions" => self.go(Page::Questions),
                "Draft" => {
                    if self.active_jobs() {
                        self.fail("A job is active. Wait for it or stop it in [4] Jobs first.");
                    } else {
                        self.confirm = Some(Pending::Draft);
                    }
                }
                _ => self.go(Page::Feedback),
            },
            Command::Review => self.go(Page::ReviewConfirm),
            Command::Approve => self.go(Page::Approve),
            Command::Implement => self.go(Page::Implement),
        }
    }

    /// Document and Brief: read-only, scrollable.
    fn reader_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.go(Page::Main),
            KeyCode::Down | KeyCode::Char('j') => {
                self.doc_scroll = self.doc_scroll.saturating_add(1)
            }
            KeyCode::Up | KeyCode::Char('k') => self.doc_scroll = self.doc_scroll.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE)
            }
            KeyCode::PageUp => self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE),
            _ if ctrl(&key, 'd') || ctrl(&key, 'f') => {
                self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE)
            }
            _ if ctrl(&key, 'u') || ctrl(&key, 'b') => {
                self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE)
            }
            KeyCode::Home | KeyCode::Char('g') => self.doc_scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.doc_scroll = 10_000,
            KeyCode::Char(ch @ ('<' | '>')) if self.page == Page::Document => {
                if let Some(workflow) = self.workflow() {
                    let last = workflow.revisions.len() as u32;
                    let current = self.doc_revision.unwrap_or(last);
                    self.doc_revision = Some(if ch == '>' {
                        (current + 1).min(last)
                    } else {
                        current.saturating_sub(1).max(1)
                    });
                    self.doc_scroll = 0;
                }
            }
            _ => {}
        }
    }

    /// Rows on the Jobs page: (label, kind) newest first.
    pub fn job_rows(&self) -> Vec<JobRow> {
        let Some(workflow) = self.workflow() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for attempt in workflow.attempts.iter().rev() {
            for check in &attempt.checks {
                rows.push(JobRow::Check {
                    attempt: attempt.id.clone(),
                    job: check.job.clone(),
                });
            }
        }
        for job in workflow.author_jobs.iter().rev() {
            rows.push(JobRow::Author(job.id.clone()));
        }
        rows
    }
    fn jobs_key(&mut self, key: KeyEvent) {
        let last = self.job_rows().len().saturating_sub(1);
        let plain = plain(&key);
        match key.code {
            KeyCode::Esc => self.go(Page::Main),
            KeyCode::Down | KeyCode::Char('j') => {
                self.jobs_cursor = (self.jobs_cursor + 1).min(last);
                self.doc_scroll = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.jobs_cursor = self.jobs_cursor.saturating_sub(1);
                self.doc_scroll = 0;
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.jobs_cursor = 0;
                self.doc_scroll = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.jobs_cursor = last;
                self.doc_scroll = 0;
            }
            KeyCode::PageDown => self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE),
            KeyCode::PageUp => self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE),
            _ if ctrl(&key, 'd') || ctrl(&key, 'f') => {
                self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE)
            }
            _ if ctrl(&key, 'u') || ctrl(&key, 'b') => {
                self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE)
            }
            KeyCode::Char('s') if plain => self.job_action(0),
            KeyCode::Char('t') if plain => self.job_action(1),
            KeyCode::Char('e') if plain => self.job_action(2),
            KeyCode::Char('i') if plain => self.job_action(3),
            KeyCode::Char('o') if plain => self.job_action(4),
            _ => {}
        }
    }
    /// Show what went to the model instead of the overview, or back.
    pub(super) fn toggle_input(&mut self) {
        self.input_view = !self.input_view;
        self.doc_scroll = 0;
    }
    /// Jobs actions: 0 stop, 1 retry, 2 export the latest revision, 3 input.
    /// Continue a finished author job's conversation; reviewers keep none.
    fn job_chat(&mut self, row: Option<JobRow>) {
        let job = match (&row, self.workflow()) {
            (Some(JobRow::Author(id)), Some(w)) => {
                w.author_jobs.iter().find(|j| &j.id == id).cloned()
            }
            (Some(JobRow::Check { .. }), _) => {
                return self.fail("Reviewers start fresh and keep no conversation to open.");
            }
            _ => None,
        };
        let Some(job) = job else {
            return self.fail("Select an author job.");
        };
        if job.state.active() {
            return self.fail("The job is running; stop it or wait, then open its chat.");
        }
        let result = match self.engine.as_mut() {
            Ok(engine) => {
                let cwd = engine.store.project().to_path_buf();
                engine.open_chat(&job.id, &job.role, cwd)
            }
            Err(error) => Err(error.clone()),
        };
        if let Err(error) = result {
            self.fail(error);
        }
    }
    fn job_action(&mut self, index: usize) {
        let row = self.job_rows().get(self.jobs_cursor).cloned();
        match index {
            3 => self.toggle_input(),
            4 => self.job_chat(row),
            0 => {
                let active = row.as_ref().is_some_and(|row| self.row_active(row));
                match row {
                    Some(row) if active => self.confirm = Some(Pending::Stop(row)),
                    Some(_) => self.fail("The selected job is not running."),
                    None => self.fail("Select a job."),
                }
            }
            1 => match row {
                Some(JobRow::Check { attempt, .. }) => {
                    if self.active_jobs() {
                        self.fail("A job is active. Wait for it or stop it first.");
                    } else {
                        self.confirm = Some(Pending::Retry(attempt));
                    }
                }
                _ => self.fail("Select a review check to retry."),
            },
            _ => {
                let Ok(engine) = self.engine.as_mut() else {
                    return;
                };
                let result = engine.write_latest();
                self.report(result, "Latest revision written to the working document.");
            }
        }
    }
    fn row_active(&self, row: &JobRow) -> bool {
        let Some(workflow) = self.workflow() else {
            return false;
        };
        match row {
            JobRow::Author(id) => workflow
                .author_jobs
                .iter()
                .any(|j| &j.id == id && j.state.active()),
            JobRow::Check { attempt, .. } => workflow
                .attempts
                .iter()
                .any(|a| &a.id == attempt && a.checks.iter().any(|c| c.state.active())),
        }
    }

    /// Labels of the action buttons on Jobs and the step pages; the key is in the label.
    pub fn page_buttons(&self) -> Vec<String> {
        match self.page {
            // While a job runs, a new review cannot start: offer Jobs instead.
            Page::ReviewConfirm if self.active_jobs() => {
                vec!["[Enter] Open Jobs".into(), "[Esc] Cancel".into()]
            }
            Page::ReviewConfirm => vec!["[Enter] Start review".into(), "[Esc] Cancel".into()],
            Page::Approve => {
                let check = self
                    .engine
                    .as_ref()
                    .ok()
                    .and_then(|e| e.approval_check().ok());
                let revision = check.as_ref().map_or(0, |c| c.revision);
                let blocked = check.as_ref().is_none_or(|c| {
                    !c.working_matches || !c.undecided.is_empty() || !c.blocking.is_empty()
                }) || self.active_jobs();
                vec![
                    if blocked {
                        format!("[Enter] Approve v{revision} (blocked)")
                    } else {
                        format!("[Enter] Approve v{revision}")
                    },
                    "[r] Record accepted risks".into(),
                    "[u] Show undecided".into(),
                    "[Esc] Cancel".into(),
                ]
            }
            Page::Implement => {
                let ready = self
                    .engine
                    .as_ref()
                    .is_ok_and(|e| e.implementable().is_ok());
                let label = if self.assistant {
                    "[Enter] Paste into the assistant"
                } else {
                    "[Enter] Copy to clipboard"
                };
                vec![
                    if ready {
                        label.into()
                    } else {
                        format!("{label} (blocked)")
                    },
                    "[Esc] Cancel".into(),
                ]
            }
            Page::Jobs => vec![
                "[s]top".into(),
                "re[t]ry missing checks".into(),
                "[e]xport to file".into(),
                if self.input_view {
                    "[i]nput: on".into()
                } else {
                    "[i]nput".into()
                },
                "[o]pen chat".into(),
            ],
            Page::Tasks => self.task_buttons(),
            _ => Vec::new(),
        }
    }
    /// Review, Approve and Implement pages: Enter does the step, Esc cancels.
    fn step_page_key(&mut self, key: KeyEvent) {
        let plain = plain(&key);
        match key.code {
            KeyCode::Esc | KeyCode::Char('n' | 'q') if plain || key.code == KeyCode::Esc => {
                self.back()
            }
            KeyCode::Enter | KeyCode::Char('y') => self.page_button(0),
            KeyCode::Char('r') if plain && self.page == Page::Approve => self.page_button(1),
            KeyCode::Char('u') if plain && self.page == Page::Approve => self.page_button(2),
            KeyCode::Down | KeyCode::Char('j') => {
                self.doc_scroll = self.doc_scroll.saturating_add(1)
            }
            KeyCode::Up | KeyCode::Char('k') => self.doc_scroll = self.doc_scroll.saturating_sub(1),
            KeyCode::PageDown => self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE),
            KeyCode::PageUp => self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE),
            _ if ctrl(&key, 'd') => self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE),
            _ if ctrl(&key, 'u') => self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE),
            _ => {}
        }
    }
    pub fn page_button(&mut self, index: usize) {
        if self.page == Page::Jobs {
            self.job_action(index);
            return;
        }
        if self.page == Page::Tasks {
            self.task_button(index);
            return;
        }
        let assistant = self.assistant;
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        match (self.page, index) {
            (Page::ReviewConfirm, 0) if engine.wf().is_ok_and(Workflow::busy) => {
                self.go(Page::Jobs)
            }
            (Page::ReviewConfirm, 0) => {
                match engine.start_review() {
                    Ok(()) => {
                        self.revision = None;
                        self.page = Page::Main;
                        self.focus = Stop::List;
                        self.say("Review started: sequential checks, each a fresh provider conversation.");
                    }
                    Err(error) => self.fail(error),
                }
            }
            (Page::Approve, 0) => match engine.approve() {
                Ok(revision) => {
                    self.page = Page::Main;
                    self.say(format!(
                        "Approved v{revision}. Next: [I]mplement hands the plan to the assistant, [5] Tasks splits it."
                    ));
                }
                Err(error) => self.fail(error),
            },
            (Page::Approve, 2) => {
                // Jump to the findings that still need a decision on this revision.
                let revision = engine.approval_check().ok().map(|c| c.revision);
                self.revision = revision;
                self.filter = Filter::Undecided;
                self.page = Page::Main;
                self.focus = Stop::List;
                self.selected = None;
                self.say(
                    "Showing undecided findings: [a]ccept, [r]eject or [d]efer each, then [A]pprove.",
                );
            }
            (Page::Approve, 1) => {
                let result = engine.accept_risks();
                self.report(result, "Blocking findings recorded as accepted risks.");
            }
            (Page::Implement, 0) => match engine.hand_off(assistant) {
                Ok(path) => {
                    self.page = Page::Main;
                    self.focus = Stop::List;
                    if assistant {
                        self.say(format!(
                            "Implementation prompt pasted into the assistant (not sent). Saved to {path}."
                        ));
                    } else {
                        self.say(format!(
                            "No assistant is running: the implementation prompt was copied to the clipboard and saved to {path}. Paste it into your assistant to start."
                        ));
                    }
                }
                Err(error) => self.fail(error),
            },
            _ => self.back(),
        }
    }

    /// Status-line hints, most important first: the view's own keys, then the
    /// workflow steps, then global ones. The footer drops from the end.
    pub fn hints(&self) -> Vec<String> {
        let parts = |items: &[&str]| -> Vec<String> { items.iter().map(|&i| i.into()).collect() };
        if self.text_entry() {
            return parts(&[
                "[Esc] Finish editing (text is kept)",
                "[Ctrl+s] Save on forms",
            ]);
        }
        if self.confirm.is_some() {
            return parts(&["[y/Enter] Confirm", "[n/Esc] Cancel"]);
        }
        let mut hints = match self.page {
            Page::Start if self.start_cursor >= self.start_options().len() => parts(&[
                "[j/k] Select",
                "[Enter] Brief from fix",
                "[d] Dismiss fix",
                "[Ctrl+r] Reload inbox",
            ]),
            Page::Start => parts(&["[j/k] Select", "[Enter] Choose", "[Ctrl+r] Reload inbox"]),
            Page::Brief | Page::Import | Page::Questions | Page::Feedback | Page::Stack => {
                let primary = self.form.buttons.first().copied().unwrap_or("Save");
                if self.form.button().is_some() {
                    vec![
                        "[Enter] Activate".into(),
                        "[h/l] Button".into(),
                        format!("[Ctrl+s] {primary}"),
                    ]
                } else {
                    vec![
                        "[Enter/i] Edit".into(),
                        "[j/k] Field".into(),
                        format!("[Ctrl+s] {primary}"),
                    ]
                }
            }
            Page::Main if self.focus == Stop::List => parts(&[
                "[j/k] Move",
                "[a/r/d/u] Decide",
                "[c] Comment",
                "[f] Filter",
                "[Enter] Open",
            ]),
            Page::Main => parts(&[
                "[j/k] Scroll",
                "[a/r/d/u] Decide",
                "[c] Comment",
                "[x] Include",
                "[e] Resolution",
            ]),
            Page::Jobs => parts(&["[j/k] Job", "[s]top", "re[t]ry", "[e]xport to file"]),
            Page::Tasks => vec![
                "[j/k] Task".into(),
                "[p]lan".into(),
                "e[x]ecute".into(),
                "[s]top".into(),
                "[m]erge".into(),
                format!("[{}]iscard", self.shift('D')),
            ],
            Page::Document => parts(&["[j/k] Scroll", "[</>] Revision"]),
            Page::BriefView => parts(&["[j/k] Scroll"]),
            Page::Team => parts(&["[j/k] Role", "[h/l] Template", "[Space] Job on/off"]),
            Page::Approve => parts(&["[Enter] Approve", "[r] Accept risks", "[u] Undecided"]),
            Page::ReviewConfirm | Page::Implement => parts(&["[Enter] Confirm", "[j/k] Scroll"]),
        };
        let view = Self::is_view(self.page);
        if view {
            let steps: Vec<_> = ['W', 'R', 'A', 'I'].map(|l| self.shift(l)).into();
            hints.push(format!("[{}] Steps", steps.join(" ")));
        }
        hints.push(
            match self.page {
                Page::Main if self.focus != Stop::List => "[h/Esc] List",
                Page::Start | Page::Main => "[Esc] Close",
                _ if view => "[Esc] Findings",
                Page::Brief | Page::Import | Page::Questions | Page::Feedback | Page::Stack => {
                    "[Esc] Back"
                }
                _ => "[Esc] Cancel",
            }
            .into(),
        );
        hints.push("[?] Help".into());
        if view {
            hints.push("[1-6] View".into());
        }
        hints
    }
    /// The current view's keys as a table, then the full reference by topic.
    pub fn help(&self) -> Vec<String> {
        let mut lines = vec!["◆ KEYS IN THIS VIEW".to_owned()];
        lines.extend(
            self.hints()
                .into_iter()
                .map(|hint| match hint.split_once("] ") {
                    Some((keys, label)) => format!("  {:<16} {label}", format!("{keys}]")),
                    None => format!("  {hint}"),
                }),
        );
        let sections = [
            (
                "◆ OVERVIEW",
                "Design workflow: brief or existing document → draft → three independent reviews → decisions → revision → explicit approval → implementation handoff. Views (tabs): 1 Findings, 2 Document, 3 Brief, 4 Jobs, 5 Tasks, 6 Team; [ and ] cycle them. Digits only switch views, they never start a job.",
            ),
            (
                "◆ WORKFLOW STEPS",
                "Shift letters, in every view: ⇧W write (draft, answer the author's questions, or revise with your feedback), ⇧R review, ⇧A approve, ⇧I implement. Steps that use your provider allowance or change files ask first.",
            ),
            (
                "◆ FINDINGS",
                "j/k move, g/G first/last, Enter or l opens the detail, h or Esc returns to the list, Tab switches list and detail. a accept, r reject (type the reason, Esc saves it), d defer, u undecide; after a first decision the cursor moves to the next undecided finding. c comments, x includes or excludes the finding from the next author feedback, e cycles the resolution of an accepted finding, f filters, < and > switch the reviewed revision, b shows the brief. Severity: ◆ blocker, ▲ major, △ minor, · note. Decision: ? open, ✓ accepted, ✗ rejected, ⧗ deferred.",
            ),
            (
                "◆ TEXT FIELDS",
                "Enter or i starts editing on forms, c and r start it on findings; every letter, ? and / is text; Esc finishes editing and keeps the text; Ctrl+s runs a form's main button. Esc on a form returns and keeps an unsaved brief; its Cancel button discards it.",
            ),
            (
                "◆ DECISIONS",
                "Decisions are saved immediately and are reversible (u). They never edit the document. Resolution is separate.",
            ),
            (
                "◆ JOBS",
                "Review and author jobs use your Codex allowance. They only start after an explicit confirmation or Submit/Continue. Jobs (4): s stops the selected job, t retries the checks that did not succeed, e exports the latest revision to the working document file; each asks first where it matters.",
            ),
            (
                "◆ APPROVE",
                "Approval is blocked until every major/blocker finding on that revision is decided, and accepted ones are Resolved or recorded as accepted risks. Approve records the exact revision and content digest; changing the document afterwards shows that the approval no longer applies.",
            ),
            (
                "◆ IMPLEMENT",
                "Implement (⇧I) starts the realization of the approved plan: it shows the exact prompt, then pastes it into the running assistant session without sending it, so you read it and press Enter there. Without an assistant it copies the prompt to the clipboard. The handoff is recorded with the approved revision.",
            ),
            (
                "◆ TEST STACK",
                "Test stack (⇧T) is the QA step: it saves the compose file and service=branch|tag|commit versions, then Start stack builds the services this branch touched (Pants dependents) from the checkout, pulls the others, and runs docker compose up -d with an override kept in the workflow store; lazydocker shows the containers.",
            ),
            (
                "◆ SHIP",
                "Ship to tasks (in ⇧W) goes from a review straight to implementation: it appends the included accepted findings to the document as \"## Review notes\", saves that as a new revision, approves it and starts the task planner.",
            ),
            (
                "◆ TASKS",
                "Tasks (5) splits the approved plan instead: p plans the tasks, x executes the selected one (or tries again), s stops it, m merges it, ⇧D discards its worktree and branch after a confirmation that names the task. Each task's agent works in its own git worktree and branch, started from your current commit; uncommitted changes are not included. Factory then runs the task's checks shown in its detail, unsandboxed, gives a failure back to the agent once, and commits what passed. Your checkout changes only when you merge, and only to a commit that was verified on top of your current branch.",
            ),
            (
                "◆ NAVIGATION",
                "Esc goes back: editing → detail → list → close. q closes from any view; ? shows this help. Closing the workflow leaves jobs running. Start screen: Ctrl+r reloads the fix inbox.",
            ),
        ];
        for (heading, text) in sections {
            lines.extend([String::new(), heading.into(), text.into()]);
        }
        lines
    }
}

impl DesignWorkflow {
    fn hit(&self, column: u16, row: u16) -> Option<Hit> {
        let position = ratatui::layout::Position::new(column, row);
        // Specific targets are recorded after the areas that contain them.
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(position))
            .map(|(_, hit)| hit.clone())
    }
    /// A completed left click (no drag). Buttons activate; fields start editing.
    /// Clicked decisions do not move the cursor: the pointer chose the target.
    pub fn click(&mut self, column: u16, row: u16) {
        let Some(hit) = self.hit(column, row) else {
            return;
        };
        let editing_target = matches!(hit, Hit::Field(_) | Hit::Comment | Hit::Reason);
        if self.text_entry() && !editing_target {
            self.form.editing = false;
            self.editing = false;
            self.advance_from = None;
            self.flush();
        }
        match hit {
            Hit::ConfirmYes => self.run_confirm(),
            Hit::ConfirmNo => self.confirm = None,
            _ if self.confirm.is_some() => {}
            Hit::Start(index) => {
                self.start_cursor = index;
                self.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            Hit::Field(index) => {
                if self.form.focus != index {
                    self.form.editing = false;
                    self.flush();
                }
                self.form.focus = index;
                self.form.editing = true;
            }
            Hit::FormButton(index) => {
                self.form.focus = self.form.fields.len() + index;
                if let Some(label) = self.form.buttons.get(index).copied() {
                    self.form_button(label);
                }
            }
            Hit::Tab(index) => self.show_view(index),
            Hit::Bar(index) => {
                if let Some((_, command)) = self.bar().get(index).cloned() {
                    self.command(command);
                }
            }
            Hit::PageButton(index) => self.page_button(index),
            Hit::Finding(id) => {
                let again = self.focus == Stop::List && self.current().is_some_and(|f| f.id == id);
                self.select(Some(id));
                self.focus = Stop::List;
                if again && !self.wide {
                    self.detail_open = true;
                    self.focus = Stop::Text;
                }
            }
            Hit::List => self.focus = Stop::List,
            Hit::DetailText => self.focus = Stop::Text,
            Hit::Decision(index) => {
                self.focus = Stop::Text;
                self.decide(Decision::ALL[index]);
            }
            Hit::Resolution(index) => {
                self.focus = Stop::Text;
                self.set_resolution(Resolution::ALL[index]);
            }
            Hit::Include => {
                self.focus = Stop::Text;
                self.toggle_include();
            }
            Hit::Comment | Hit::Reason => {
                let stop = if hit == Hit::Comment {
                    Stop::Comment
                } else {
                    Stop::Reason
                };
                if self.editing && self.focus != stop {
                    self.editing = false;
                    self.flush();
                }
                if !self.editing {
                    self.focus = Stop::Text;
                    self.edit(stop, None);
                }
            }
            Hit::JobRow(index) => {
                self.jobs_cursor = index;
                self.doc_scroll = 0;
            }
            Hit::TaskRow(index) => self.select_task(index),
            Hit::Preview | Hit::Document | Hit::Jobs | Hit::Tasks => {}
        }
    }
    /// Mouse wheel over a list or text area scrolls it without moving focus.
    pub fn wheel(&mut self, column: u16, row: u16, down: bool) {
        let step: i32 = if down { 3 } else { -3 };
        let scroll = |value: u16| -> u16 { (i32::from(value) + step).clamp(0, 10_000) as u16 };
        match self.hit(column, row) {
            Some(Hit::List | Hit::Finding(_)) => self.move_selection(if down { 1 } else { -1 }),
            Some(Hit::DetailText) => self.detail_scroll = scroll(self.detail_scroll),
            Some(Hit::Document) => self.doc_scroll = scroll(self.doc_scroll),
            Some(Hit::Preview) => self.preview_scroll = scroll(self.preview_scroll),
            Some(Hit::Tasks | Hit::TaskRow(_)) => {
                let last = self.tasks().len().saturating_sub(1);
                self.select_task(if down {
                    (self.tasks_cursor + 1).min(last)
                } else {
                    self.tasks_cursor.saturating_sub(1)
                });
            }
            Some(Hit::Jobs | Hit::JobRow(_)) => {
                let last = self.job_rows().len().saturating_sub(1);
                self.jobs_cursor = if down {
                    (self.jobs_cursor + 1).min(last)
                } else {
                    self.jobs_cursor.saturating_sub(1)
                };
            }
            _ => {}
        }
    }
}

#[cfg(test)]
impl DesignWorkflow {
    /// Add finding F-1 to the latest revision, as a completed review would.
    pub fn inject_finding_for_tests(&mut self) {
        let engine = self.engine.as_mut().unwrap();
        let workflow = engine.workflow.as_mut().unwrap();
        let revision = workflow.latest_revision().unwrap().number;
        workflow.findings.push(Finding {
            id: "F-1".into(),
            workflow: workflow.id.clone(),
            attempt: "attempt".into(),
            revision,
            perspective: Perspective::Architecture,
            job: "job".into(),
            severity: Severity::Major,
            title: "Token renewal".into(),
            explanation: "Missing expiry.".into(),
            evidence: Vec::new(),
            recommendation: "Add it.".into(),
            decision: Decision::Undecided,
            reason: String::new(),
            resolution: Resolution::NeedsChanges,
            comment: String::new(),
            include: true,
            accepted_risk: false,
            decided: None,
        });
        engine.save().unwrap();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JobRow {
    Author(String),
    Check { attempt: String, job: String },
}
