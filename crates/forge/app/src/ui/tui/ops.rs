//! Write actions in the workspace: preparing a form from fresh data, Review,
//! the commit, the result in Activity, drafts, quit protection and the
//! external editor. Nothing is retried automatically.
use std::collections::HashMap;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tuikit::ScrollPopup;

use super::form::{Form, FormEvent, Stage};
use super::jobs::{Kind, Output};
use super::overlay::{ActionView, Overlay};
use super::{ActivityEntry, App, Handoff, HandoffKind, Panel};
use forge_core::features::{issues, repositories, requests};
use forge_core::shared::action::{
    Action, ActionKind, Ctx, OpHandle, OpState, Outcome, Refresh, Spec,
};
use forge_core::shared::cli::{self, CliError};
use forge_core::shared::doc::{RowData, TextLine, Tone, WorkView};
use forge_core::shared::identity::RepoRef;
use forge_core::shared::store::PendingOp;
use forge_core::shared::time;

/// What the app must remember about a submitted write.
pub struct OpMeta {
    refresh: Refresh,
    draft: Option<String>,
}

/// Per-app bookkeeping of actions, kept apart from the panel state.
#[derive(Default)]
pub struct Actions {
    /// Token of the action being prepared.
    pub preparing: Option<(u64, &'static str)>,
    pub running: HashMap<u64, OpMeta>,
}

impl App {
    /// Writes that were running when gtui stopped are shown as unverified.
    pub(super) fn mark_interrupted(&mut self) {
        let pending = std::mem::take(&mut self.store.pending);
        if pending.is_empty() {
            return;
        }
        for op in &pending {
            self.activity.push(ActivityEntry {
                id: op.id,
                action: op.action.clone(),
                target: op.target.clone(),
                started: op.started,
                finished: None,
                state: OpState::Unknown.word(),
                output: "gtui stopped while this ran; its result was not verified. Check the remote state before retrying."
                    .into(),
                handle: None,
                write: true,
            });
        }
        let _ = self.store.save();
        self.say(
            format!(
                "{} operation(s) from the last session were not verified · Space A",
                pending.len()
            ),
            Tone::Warn,
        );
    }

    /// Named actions of the object under the cursor, then of the view.
    pub fn current_actions(&self) -> Vec<Action> {
        let mut out: Vec<Action> = Vec::new();
        match self.focus {
            Panel::Context => {}
            Panel::Repos => {
                if let Some(RowData::Repo(repo)) = self.repos.selected().map(|r| &r.data) {
                    out.extend(repositories::object_actions(repo));
                }
                out.extend(repositories::view_actions());
            }
            Panel::Work => {
                if let Some(ws) = &self.active {
                    if let Some(row) = self.current_list().and_then(|l| l.selected()) {
                        out.extend(row.actions.iter().cloned());
                    }
                    out.extend(forge_core::work::view_actions(ws.view, &ws.repo));
                }
            }
            Panel::Detail => {
                if let Some(frame) = self.detail.shown()
                    && let Some(row) = frame.list.selected().filter(|_| frame.is_list())
                {
                    out.extend(row.actions.iter().cloned());
                }
                // Sub-views (diff, conversation) act on the object that owns them.
                if let Some(frame) = self
                    .detail
                    .stack
                    .iter()
                    .rev()
                    .chain(self.detail.preview.frame.iter())
                    .find(|f| !f.detail.actions.is_empty())
                {
                    out.extend(frame.detail.actions.iter().cloned());
                }
            }
        }
        if let Some(follow_up) = &self.follow_up {
            out.push(follow_up.clone());
        }
        let mut seen = Vec::new();
        out.retain(|a| {
            let fresh = !seen.contains(&a.name);
            seen.push(a.name);
            fresh
        });
        out
    }

    pub fn find_action(&self, name: &str) -> Result<Action, String> {
        match self.current_actions().into_iter().find(|a| a.name == name) {
            Some(action) => match &action.blocked {
                Some(reason) => Err(format!("{name}: {reason}")),
                None => Ok(action),
            },
            None => Err(format!(
                "{name} is not available for {}",
                self.target_text().trim_start_matches("Target: ")
            )),
        }
    }

    /// The action `a` creates in this context.
    pub fn create_action_name(&self) -> Result<&'static str, String> {
        match (self.focus, self.active.as_ref()) {
            (Panel::Repos, _) => Ok(repositories::CREATE),
            (Panel::Work, Some(ws)) if ws.view == WorkView::Requests => {
                Ok(requests::create_name(ws.repo.provider))
            }
            (Panel::Work, Some(ws)) if ws.view == WorkView::Issues => Ok(issues::CREATE),
            _ => Err(
                "[a]dd creates a repository in [2], or a request or issue in those views".into(),
            ),
        }
    }

    /// The repository an action from the current focus targets.
    fn action_repo(&self) -> Option<RepoRef> {
        match (self.focus, self.repos.selected().map(|r| &r.data)) {
            (Panel::Repos, Some(RowData::Repo(repo))) => Some(repo.clone()),
            _ => self.active.as_ref().map(|w| w.repo.clone()),
        }
    }

    fn ctx(&self) -> Ctx {
        let repo = self.action_repo();
        let local_path = repo.as_ref().and_then(|r| self.local_path_of(r));
        let checkout_root = self.checkout.as_ref().map(|c| c.root.display().to_string());
        let branch = match &local_path {
            Some(path) if Some(path) == checkout_root.as_ref() => {
                self.checkout.as_ref().and_then(|c| c.branch.clone())
            }
            Some(path) => cli::run_in(
                "git",
                &["rev-parse", "--abbrev-ref", "HEAD"],
                "",
                Some(Path::new(path)),
            )
            .ok()
            .map(|b| b.trim().to_owned()),
            None => None,
        };
        Ctx {
            me: repo.as_ref().and_then(|r| self.me(&r.host_ref())),
            local_path,
            branch,
            engine: self.store.engine.clone(),
            hosts: self
                .hosts
                .iter()
                .filter(|h| h.cli_installed)
                .map(|h| (h.host.clone(), self.me(&h.host)))
                .collect(),
            cwd: self.cwd.display().to_string(),
        }
    }

    pub fn start_action(&mut self, action: Action) {
        if let Some(reason) = &action.blocked {
            self.say(format!("{}: {reason}", action.name), Tone::Warn);
            return;
        }
        match action.kind {
            ActionKind::Handoff(program, args) => {
                self.handoff = Some(Handoff {
                    program,
                    args,
                    kind: HandoffKind::Command(action.name.into()),
                });
            }
            ActionKind::Form(builder) => {
                let token = self.jobs.token();
                self.actions.preparing = Some((token, action.name));
                let ctx = self.ctx();
                self.say(
                    format!("Preparing {}… (reading current state)", action.name),
                    Tone::Muted,
                );
                self.jobs
                    .spawn(token, Kind::Prepare { name: action.name }, move || {
                        Output::Spec(builder(&ctx))
                    });
            }
        }
    }

    pub(super) fn prepared(
        &mut self,
        token: u64,
        name: &'static str,
        result: Result<Spec, CliError>,
    ) {
        if self.actions.preparing.map(|(t, _)| t) != Some(token) {
            return;
        }
        self.actions.preparing = None;
        match result {
            Ok(spec) => {
                let draft = spec
                    .draft
                    .as_ref()
                    .and_then(|k| self.store.drafts.get(k))
                    .cloned();
                let mut form = Form::new(spec);
                if let Some(values) = draft {
                    form.restore(&values);
                }
                self.overlays.push(Overlay::Action(Box::new(ActionView {
                    form,
                    token: 0,
                    op: None,
                })));
                self.message = None;
                self.flush_input = true;
            }
            Err(error) => self.say(format!("{name}: {}", error.detail()), Tone::Warn),
        }
    }

    pub(super) fn reviewed(&mut self, token: u64, result: Result<Vec<TextLine>, String>) {
        let Some(Overlay::Action(view)) = self.overlays.last_mut() else {
            return;
        };
        if view.token != token {
            return;
        }
        match result {
            Ok(lines) => {
                view.form.show_review(lines);
                self.flush_input = true;
            }
            Err(reason) => view.form.back_to_edit(Some(reason)),
        }
    }

    pub(super) fn action_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Action(view)) = self.overlays.last_mut() else {
            return;
        };
        match view.form.key(key) {
            FormEvent::None => {}
            FormEvent::Close => {
                self.overlays.pop();
            }
            FormEvent::Discard => {
                let (key, dirty) = (view.form.spec.draft.clone(), view.form.is_dirty());
                let dropped = key.is_some_and(|key| self.store.drafts.remove(&key).is_some());
                if dropped {
                    self.save_store();
                }
                if dropped || dirty {
                    self.say("Changes discarded", Tone::Muted);
                }
                self.overlays.pop();
            }
            FormEvent::SaveDraftAndClose => {
                if let Some(key) = view.form.spec.draft.clone() {
                    let values = view.form.draft_values();
                    self.store.drafts.insert(key, values);
                    self.save_store();
                }
                self.overlays.pop();
                self.say(
                    "Draft kept · it comes back when you open this again",
                    Tone::Good,
                );
            }
            FormEvent::RequestReview => match view.form.spec.review.clone() {
                Some(review) => {
                    let token = self.jobs.token();
                    view.token = token;
                    view.form.stage = Stage::Submitting;
                    view.form.notice = Some("Preparing review…".into());
                    let values = view.form.values();
                    self.jobs
                        .spawn(token, Kind::Review, move || Output::Review(review(&values)));
                }
                None => self.commit(),
            },
            FormEvent::Commit => self.commit(),
            FormEvent::Help => self.open_action_help(),
            FormEvent::ExternalEditor(field) => self.open_editor(field),
        }
    }

    fn commit(&mut self) {
        let Some(Overlay::Action(view)) = self.overlays.last_mut() else {
            return;
        };
        let spec = view.form.spec.clone();
        let values = view.form.values();
        let id = self.jobs.token();
        let handle = OpHandle::default();
        let target = spec
            .target
            .first()
            .cloned()
            .unwrap_or_default()
            .trim_start_matches("Target: ")
            .to_owned();
        let activity = if spec.activity.is_empty() {
            spec.title.clone()
        } else {
            spec.activity.clone()
        };
        if spec.background {
            self.overlays.pop();
            self.say(format!("{activity} · progress in Space A"), Tone::Muted);
        } else {
            view.op = Some(id);
            view.form.stage = Stage::Submitting;
            view.form.notice = Some(format!("{activity}…"));
        }
        self.activity.insert(
            0,
            ActivityEntry {
                id,
                action: activity.clone(),
                target: target.clone(),
                started: time::now(),
                finished: None,
                state: OpState::Running.word(),
                output: String::new(),
                handle: Some(handle.clone()),
                write: true,
            },
        );
        self.store.pending.push(PendingOp {
            id,
            action: activity.clone(),
            target,
            started: time::now(),
        });
        self.save_store();
        self.actions.running.insert(
            id,
            OpMeta {
                refresh: spec.refresh,
                draft: spec.draft.clone(),
            },
        );
        let execute = spec.execute.clone();
        self.jobs.spawn(id, Kind::Op { id }, move || {
            Output::Op(execute(&values, &handle))
        });
    }

    pub(super) fn op_done(&mut self, id: u64, result: Result<Outcome, CliError>) {
        let meta = self.actions.running.remove(&id);
        let entry = self.activity.iter_mut().find(|e| e.id == id);
        let cancelled = entry
            .as_ref()
            .and_then(|e| e.handle.as_ref())
            .is_some_and(OpHandle::is_cancelled);
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(_) if cancelled => {
                Outcome::cancelled("Cancelled; the remote or engine may have done part of the work")
            }
            Err(error) => Outcome::from_error(&error),
        };
        if let Some(entry) = entry {
            entry.state = outcome.state.word();
            entry.finished = Some(time::now());
            entry.output = outcome.message.clone();
        }
        self.store.pending.retain(|p| p.id != id);
        if let Some((repo, path)) = &outcome.local_path {
            self.store.local_paths.insert(repo.full(), path.clone());
        }
        if let Some(engine) = &outcome.engine {
            self.store.engine = Some(engine.clone());
        }
        if let Some(follow_up) = outcome.follow_up.clone() {
            self.follow_up = Some(follow_up);
        }
        if let Some((what, text)) = &outcome.copy {
            let label = self
                .activity
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.target.clone())
                .unwrap_or_default();
            self.copy_text(what, text, &label);
        }
        let succeeded = matches!(outcome.state, OpState::Succeeded | OpState::Pending);
        let draft = meta.as_ref().and_then(|m| m.draft.clone());
        // The form that submitted it, if it is still open.
        let open = self
            .overlays
            .iter()
            .position(|o| matches!(o, Overlay::Action(v) if v.op == Some(id)));
        if let Some(index) = open {
            if succeeded {
                self.overlays.remove(index);
            } else if let Overlay::Action(view) = &mut self.overlays[index] {
                view.op = None;
                view.form.notice = None;
                view.form.back_to_edit(Some(outcome.message.clone()));
                // Unknown or failed writes keep the text, also across restarts.
                if let Some(key) = &draft {
                    self.store
                        .drafts
                        .insert(key.clone(), view.form.draft_values());
                }
            }
        }
        if succeeded && let Some(key) = &draft {
            self.store.drafts.remove(key);
        }
        self.save_store();
        let tone = match outcome.state {
            OpState::Succeeded => Tone::Good,
            OpState::Pending | OpState::Cancelled => Tone::Warn,
            _ => Tone::Bad,
        };
        let follow = if outcome.follow_up.is_some() {
            " · Space Space → Retry clone"
        } else {
            ""
        };
        self.say(format!("{}{follow}", outcome.message), tone);
        if succeeded {
            match meta.map_or(Refresh::Nothing, |m| m.refresh) {
                Refresh::Nothing => {}
                Refresh::List => self.refresh_list_after_write(),
                Refresh::Detail => self.reload_detail(),
                Refresh::Both => {
                    self.refresh_list_after_write();
                    self.reload_detail();
                }
                Refresh::Repos => self.refresh_repos(false),
            }
        }
    }

    fn refresh_list_after_write(&mut self) {
        self.detail.cache.clear();
        self.detail.preview.key = None;
        self.load_view(false);
    }

    /// Writes (and pulls) that are still running.
    pub fn running_writes(&self) -> Vec<&ActivityEntry> {
        self.activity
            .iter()
            .filter(|e| e.write && e.state == OpState::Running.word())
            .collect()
    }

    /// `q` at the root: quit, unless something is still running.
    pub fn request_quit(&mut self) {
        let running = self.running_writes();
        if running.is_empty() {
            self.quit = true;
            return;
        }
        let names: Vec<String> = running
            .iter()
            .map(|e| format!("{} · {}", e.action, e.target))
            .collect();
        let confirm = tuikit::Confirm::new(
            "Quit with operations running?",
            names.join("; "),
            "local processes (pull, clone) stop; remote writes may still finish, unverified",
        );
        self.overlays.push(Overlay::Quit(confirm));
        self.flush_input = true;
    }

    pub(super) fn quit_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Quit(confirm)) = self.overlays.last_mut() else {
            return;
        };
        match confirm.key(key) {
            Some(true) => {
                // Local processes stop; remote writes stay listed as unverified.
                for entry in self.running_writes() {
                    if let Some(handle) = &entry.handle {
                        handle.cancel();
                    }
                }
                self.quit = true;
            }
            Some(false) => {
                self.overlays.pop();
            }
            None => {}
        }
    }

    /// Ctrl+c or `c` on an operation opened in Activity.
    pub(super) fn cancel_op(&mut self, index: usize) {
        let Some(entry) = self.activity.get(index) else {
            return;
        };
        let message = match &entry.handle {
            Some(handle) if entry.state == OpState::Running.word() && handle.cancellable() => {
                handle.cancel();
                format!(
                    "Cancel requested for {}; waiting for the process to stop",
                    entry.action
                )
            }
            Some(_) if entry.state == OpState::Running.word() => {
                format!(
                    "{} is a remote request; it cannot be cancelled from here",
                    entry.action
                )
            }
            _ => "This operation is not running".to_owned(),
        };
        self.say(message, Tone::Warn);
    }

    fn open_editor(&mut self, field: usize) {
        let Some(Overlay::Action(view)) = self.overlays.last() else {
            return;
        };
        let Some(text) = view.form.spec.fields.get(field).map(|f| f.value()) else {
            return;
        };
        let editor = std::env::var("VISUAL")
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "vi".into());
        let mut words = editor.split_whitespace().map(str::to_owned);
        let Some(program) = words.next() else { return };
        let dir = match cli::private_temp_dir() {
            Ok(dir) => dir,
            Err(error) => return self.say(format!("Edit externally: {error}"), Tone::Bad),
        };
        let path = dir.join(format!("edit-{}.md", self.jobs.token()));
        if let Err(error) = cli::write_private(&path, text.as_bytes()) {
            return self.say(format!("Edit externally: {error}"), Tone::Bad);
        }
        let mut args: Vec<String> = words.collect();
        args.push(path.display().to_string());
        self.handoff = Some(Handoff {
            program,
            args,
            kind: HandoffKind::Editor { path, field },
        });
    }

    pub(super) fn editor_done(
        &mut self,
        path: &Path,
        field: usize,
        status: Result<std::process::ExitStatus, String>,
    ) {
        let text = std::fs::read_to_string(path);
        let _ = std::fs::remove_file(path);
        match (status, text) {
            (Ok(s), Ok(text)) if s.success() => {
                if let Some(Overlay::Action(view)) = self.overlays.last_mut() {
                    view.form.set_field_text(field, text.trim_end_matches('\n'));
                    view.form.notice =
                        Some("Text taken from the external editor; nothing was published".into());
                }
            }
            (Ok(s), _) => self.say(
                format!("Editor exited with {s}; the text was not changed or published"),
                Tone::Warn,
            ),
            (Err(e), _) => self.say(format!("Could not start the editor: {e}"), Tone::Bad),
        }
        self.flush_input = true;
    }

    fn open_action_help(&mut self) {
        let lines = vec![
            TextLine::tone("Form and confirmation", Tone::Heading),
            TextLine::new("  Tab / Shift+Tab   next / previous field or button"),
            TextLine::new("  text field        typing is text (INSERT); Esc returns to FORM"),
            TextLine::new(
                "  multi-line field  Enter adds a line; E in FORM edits in $VISUAL/$EDITOR",
            ),
            TextLine::new(
                "  choice            Enter opens the list; h/l cycle; toggles flip with Space",
            ),
            TextLine::new(
                "  value picker      Enter opens; Space marks a value; Enter applies, Esc reverts",
            ),
            TextLine::new(
                "  [Review]          shows exactly what will be written; nothing is sent yet",
            ),
            TextLine::new(
                "  commit button     the only key that writes; Cancel/Back are focused first",
            ),
            TextLine::new(
                "  Esc               close at once; changes stay as a local draft. [Cancel] discards",
            ),
            TextLine::blank(),
            TextLine::tone(
                "Esc, ? or q close this help and return to the same field",
                Tone::Muted,
            ),
        ];
        self.overlays.push(Overlay::Text {
            title: " Help ".into(),
            lines: lines.iter().map(super::render::to_line).collect(),
            popup: ScrollPopup::default(),
        });
    }

    /// Ctrl+c inside a form only leaves the text field; it never cancels a write.
    pub fn is_ctrl_c(key: &KeyEvent) -> bool {
        key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
    }
}
