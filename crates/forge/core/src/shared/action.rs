//! Write actions: the contract slices use to describe a form or confirmation.
//! The TUI form that edits a [`Spec`] lives in the binary (`ui/tui/form.rs`).
use std::collections::BTreeMap;
use std::fmt;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::cli::CliError;
use super::doc::TextLine;
use super::identity::{HostRef, RepoRef};

/// Delay before a commit button accepts Enter, so a held or queued key from
/// the previous screen cannot confirm.
pub const ARM_DELAY: Duration = Duration::from_millis(350);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text(String),
    Multiline(String),
    Choice {
        options: Vec<String>,
        selected: usize,
    },
    Toggle(bool),
    /// Values of one object (labels of one issue), not a selection of objects.
    Multi {
        options: Vec<String>,
        chosen: Vec<bool>,
    },
    /// Read-only line in the form.
    Info(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub required: bool,
    /// Never written to drafts or Activity (CI variables, tokens).
    pub sensitive: bool,
    pub unsupported: Option<String>,
}

impl Field {
    fn new(key: &'static str, label: &'static str, kind: Kind) -> Self {
        Self {
            key,
            label,
            kind,
            required: false,
            sensitive: false,
            unsupported: None,
        }
    }

    pub fn text(key: &'static str, label: &'static str, value: &str) -> Self {
        Self::new(key, label, Kind::Text(value.to_owned()))
    }

    pub fn multiline(key: &'static str, label: &'static str, value: &str) -> Self {
        Self::new(key, label, Kind::Multiline(value.replace("\r\n", "\n")))
    }

    pub fn choice(
        key: &'static str,
        label: &'static str,
        options: Vec<String>,
        selected: &str,
    ) -> Self {
        let index = options.iter().position(|o| o == selected).unwrap_or(0);
        Self::new(
            key,
            label,
            Kind::Choice {
                options,
                selected: index,
            },
        )
    }

    pub fn toggle(key: &'static str, label: &'static str, on: bool) -> Self {
        Self::new(key, label, Kind::Toggle(on))
    }

    pub fn multi(
        key: &'static str,
        label: &'static str,
        options: Vec<String>,
        chosen: &[String],
    ) -> Self {
        let mut options = options;
        for c in chosen {
            if !options.contains(c) {
                options.push(c.clone());
            }
        }
        let chosen = options.iter().map(|o| chosen.contains(o)).collect();
        Self::new(key, label, Kind::Multi { options, chosen })
    }

    pub fn info(label: &'static str, text: impl Into<String>) -> Self {
        Self::new("", label, Kind::Info(text.into()))
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn sensitive(mut self) -> Self {
        self.sensitive = true;
        self
    }

    pub fn unsupported(mut self, reason: impl Into<String>) -> Self {
        self.unsupported = Some(reason.into());
        self
    }

    pub fn value(&self) -> String {
        match &self.kind {
            Kind::Text(text) | Kind::Multiline(text) => text.clone(),
            Kind::Choice { options, selected } => {
                options.get(*selected).cloned().unwrap_or_default()
            }
            Kind::Toggle(on) => on.to_string(),
            Kind::Multi { options, chosen } => options
                .iter()
                .zip(chosen)
                .filter(|(_, c)| **c)
                .map(|(o, _)| o.as_str())
                .collect::<Vec<_>>()
                .join(","),
            Kind::Info(text) => text.clone(),
        }
    }

    pub fn set_value(&mut self, value: &str) {
        match &mut self.kind {
            Kind::Text(text) => *text = value.to_owned(),
            Kind::Multiline(text) => *text = value.replace("\r\n", "\n"),
            Kind::Choice { options, selected } => {
                if let Some(i) = options.iter().position(|o| o == value) {
                    *selected = i;
                }
            }
            Kind::Toggle(on) => *on = value == "true",
            Kind::Multi { options, chosen } => {
                let wanted: Vec<&str> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .collect();
                *chosen = options
                    .iter()
                    .map(|o| wanted.contains(&o.as_str()))
                    .collect();
            }
            Kind::Info(_) => {}
        }
    }

    pub fn focusable(&self) -> bool {
        !matches!(self.kind, Kind::Info(_)) && self.unsupported.is_none()
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, Kind::Text(_) | Kind::Multiline(_))
    }
}

/// Values of a submitted form.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Values(pub BTreeMap<String, String>);

impl Values {
    pub fn get(&self, key: &str) -> &str {
        self.0.get(key).map_or("", String::as_str)
    }

    pub fn trimmed(&self, key: &str) -> String {
        self.get(key).trim().to_owned()
    }

    pub fn flag(&self, key: &str) -> bool {
        self.get(key) == "true"
    }

    /// Comma-separated list, empty entries removed.
    pub fn list(&self, key: &str) -> Vec<String> {
        self.get(key)
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// `key=value` lines (CI inputs and variables).
    pub fn pairs(&self, key: &str) -> Result<Vec<(String, String)>, String> {
        self.get(key)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|line| {
                line.split_once('=')
                    .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                    .filter(|(k, _)| !k.is_empty())
                    .ok_or_else(|| format!("`{line}` is not key=value"))
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    /// Fill in, Review, then the named commit button.
    Write,
    /// Impact summary with Cancel focused first.
    Confirm,
}

/// What to reload after a successful write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refresh {
    Nothing,
    List,
    Detail,
    Both,
    Repos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpState {
    Running,
    Succeeded,
    Failed,
    /// Accepted but not finished (auto-merge, dispatch, deletion requested).
    Pending,
    /// Sent, result not known: check the remote before retrying.
    Unknown,
    Cancelled,
}

impl OpState {
    pub fn word(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::Pending => "PENDING",
            Self::Unknown => "UNKNOWN",
            Self::Cancelled => "CANCELLED",
        }
    }
}

/// Result of an executed action.
#[derive(Clone, Debug, Serialize)]
pub struct Outcome {
    pub state: OpState,
    pub message: String,
    /// The remote changed since review: back to the form, draft kept.
    pub conflict: bool,
    /// A local path that now holds the repository (clone).
    pub local_path: Option<(RepoRef, String)>,
    /// The engine the user chose for pulls, remembered for next time.
    pub engine: Option<String>,
    /// A next step offered after a partial result (Retry clone).
    pub follow_up: Option<Action>,
    /// Text put on the clipboard on success: (what, text).
    pub copy: Option<(String, String)>,
}

impl Outcome {
    fn new(state: OpState, message: impl Into<String>) -> Self {
        Self {
            state,
            message: message.into(),
            conflict: false,
            local_path: None,
            engine: None,
            follow_up: None,
            copy: None,
        }
    }

    pub fn done(message: impl Into<String>) -> Self {
        Self::new(OpState::Succeeded, message)
    }

    pub fn pending(message: impl Into<String>) -> Self {
        Self::new(OpState::Pending, message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(OpState::Failed, message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(OpState::Cancelled, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        let mut outcome = Self::new(OpState::Failed, message);
        outcome.conflict = true;
        outcome
    }

    /// A failed write maps to a state; a timeout never claims failure.
    pub fn from_error(error: &CliError) -> Self {
        match error {
            CliError::Timeout(_) => Self::new(
                OpState::Unknown,
                "Outcome unknown — check remote state (refresh or open web) before retrying",
            ),
            other => Self::new(OpState::Failed, other.to_string()),
        }
    }
}

/// Progress of a running operation, for front ends that stream it (CLI, SSE).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// One chunk of output, as [`OpHandle::log`] received it.
    Log { text: String },
}

/// Output and cancellation of one running operation, shared with Activity.
#[derive(Clone, Default)]
pub struct OpHandle {
    log: Arc<Mutex<String>>,
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
    events: Option<Sender<Event>>,
}

impl OpHandle {
    /// A handle that also sends every logged chunk to `events`.
    pub fn with_events(events: Sender<Event>) -> Self {
        Self {
            events: Some(events),
            ..Self::default()
        }
    }

    pub fn log(&self, text: &str) {
        if let Some(events) = &self.events {
            // A closed receiver only means nobody is listening any more.
            let _ = events.send(Event::Log {
                text: text.to_owned(),
            });
        }
        if let Ok(mut log) = self.log.lock() {
            log.push_str(text);
            if !text.ends_with('\n') {
                log.push('\n');
            }
            // Keep the end of very long output.
            if log.len() > 512 * 1024 {
                let cut = log.len() - 256 * 1024;
                let at = (cut..log.len())
                    .find(|&i| log.is_char_boundary(i))
                    .unwrap_or(cut);
                log.replace_range(..at, "…\n");
            }
        }
    }

    pub fn text(&self) -> String {
        self.log.lock().map(|l| l.clone()).unwrap_or_default()
    }

    pub fn set_child(&self, child: Option<Child>) {
        if let Ok(mut slot) = self.child.lock() {
            *slot = child;
        }
    }

    pub fn with_child<R>(&self, f: impl FnOnce(&mut Child) -> R) -> Option<R> {
        self.child.lock().ok()?.as_mut().map(f)
    }

    pub fn take_child(&self) -> Option<Child> {
        self.child.lock().ok()?.take()
    }

    /// Whether a local process can be stopped now.
    pub fn cancellable(&self) -> bool {
        self.child.lock().map(|c| c.is_some()).unwrap_or(false)
    }

    /// Stops the local process. The remote side may still finish its work.
    pub fn cancel(&self) -> bool {
        self.cancelled.store(true, Ordering::SeqCst);
        self.with_child(|child| child.kill().is_ok())
            .unwrap_or(false)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

pub type Reviewer = Arc<dyn Fn(&Values) -> Result<Vec<TextLine>, String> + Send + Sync>;
pub type Executor = Arc<dyn Fn(&Values, &OpHandle) -> Result<Outcome, CliError> + Send + Sync>;

/// A prepared action: target, fields and how to execute it.
#[derive(Clone, Serialize)]
pub struct Spec {
    pub title: String,
    /// Exact target, always written in the form (`Target: github.com/team/payments PR #42`).
    pub target: Vec<String>,
    /// Impact summary shown above the fields.
    pub summary: Vec<TextLine>,
    pub fields: Vec<Field>,
    pub style: Style,
    /// Name of the commit button (`Publish`, `Merge PR #42`).
    pub commit: String,
    /// Builds the Review page (may call the provider); `None` skips Review.
    #[serde(skip)]
    pub review: Option<Reviewer>,
    #[serde(skip)]
    pub execute: Executor,
    /// Local draft key: host/account/repo/object/action.
    pub draft: Option<String>,
    pub refresh: Refresh,
    /// What Activity shows, without parameters or tokens.
    pub activity: String,
    /// Long local work (pull, clone): the form closes and Activity tracks it.
    pub background: bool,
    /// The user must type this text before the commit button works.
    pub typed: Option<String>,
}

impl Spec {
    pub fn new(
        title: impl Into<String>,
        style: Style,
        commit: impl Into<String>,
        execute: Executor,
    ) -> Self {
        Self {
            title: title.into(),
            target: Vec::new(),
            summary: Vec::new(),
            fields: Vec::new(),
            style,
            commit: commit.into(),
            review: None,
            execute,
            draft: None,
            refresh: Refresh::Both,
            activity: String::new(),
            background: false,
            typed: None,
        }
    }

    pub fn target(mut self, line: impl Into<String>) -> Self {
        self.target.push(line.into());
        self
    }

    pub fn summary(mut self, lines: Vec<TextLine>) -> Self {
        self.summary = lines;
        self
    }

    pub fn field(mut self, field: Field) -> Self {
        self.fields.push(field);
        self
    }

    pub fn review(mut self, review: Reviewer) -> Self {
        self.review = Some(review);
        self
    }

    pub fn draft(mut self, key: impl Into<String>) -> Self {
        self.draft = Some(key.into());
        self
    }

    pub fn refresh(mut self, refresh: Refresh) -> Self {
        self.refresh = refresh;
        self
    }

    pub fn activity(mut self, text: impl Into<String>) -> Self {
        self.activity = text.into();
        self
    }

    pub fn background(mut self) -> Self {
        self.background = true;
        self
    }

    pub fn typed(mut self, text: impl Into<String>) -> Self {
        self.typed = Some(text.into());
        self
    }

    /// Current values of the fields (Info lines have no key and are left out).
    pub fn values(&self) -> Values {
        Values(
            self.fields
                .iter()
                .filter(|f| !f.key.is_empty())
                .map(|f| (f.key.to_owned(), f.value()))
                .collect(),
        )
    }

    /// Required fields and typed confirmation; the reason when not satisfied.
    pub fn validate(&self, values: &Values) -> Result<(), String> {
        for field in &self.fields {
            if field.required && values.get(field.key).trim().is_empty() {
                return Err(format!("{} is required", field.label));
            }
        }
        if let Some(typed) = &self.typed {
            let entered = values.trimmed("confirm");
            if entered != *typed {
                return Err(format!("Type {typed} to confirm"));
            }
        }
        Ok(())
    }
}

/// What a builder may know about the user's environment.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    /// Login of the account the CLI uses for the target host.
    pub me: Option<String>,
    /// Local checkout of the target repository, if known.
    pub local_path: Option<String>,
    pub branch: Option<String>,
    /// Remembered image engine (`docker` / `podman`).
    pub engine: Option<String>,
    /// Hosts with an installed CLI and their account.
    pub hosts: Vec<(HostRef, Option<String>)>,
    /// Directory gtui was started in; default parent for clones and downloads.
    pub cwd: String,
}

/// Prepares a spec in the background, reading fresh data from the provider.
pub type Builder = Arc<dyn Fn(&Ctx) -> Result<Spec, CliError> + Send + Sync>;

#[derive(Clone)]
pub enum ActionKind {
    Form(Builder),
    /// Hands the terminal to an official command (registry login).
    Handoff(String, Vec<String>),
}

/// A named action of an object.
#[derive(Clone, Serialize)]
pub struct Action {
    pub name: &'static str,
    #[serde(skip)]
    pub kind: ActionKind,
    /// Why it cannot run on this object, shown in the palette.
    pub blocked: Option<String>,
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Action({})", self.name)
    }
}

impl Action {
    pub fn form(name: &'static str, builder: Builder) -> Self {
        Self {
            name,
            kind: ActionKind::Form(builder),
            blocked: None,
        }
    }

    pub fn handoff(name: &'static str, program: &str, args: Vec<String>) -> Self {
        Self {
            name,
            kind: ActionKind::Handoff(program.to_owned(), args),
            blocked: None,
        }
    }

    pub fn blocked(name: &'static str, reason: impl Into<String>) -> Self {
        let never: Builder = Arc::new(|_| Err(CliError::Unsupported("not available".into())));
        Self {
            name,
            kind: ActionKind::Form(never),
            blocked: Some(reason.into()),
        }
    }
}

/// A target for clones and downloads must not exist, or be an empty
/// directory; nothing is ever overwritten.
pub fn check_target(path: &std::path::Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let empty = std::fs::read_dir(path)
        .map(|mut d| d.next().is_none())
        .unwrap_or(false);
    if path.is_dir() && empty {
        Ok(())
    } else {
        Err(format!(
            "{} exists and is not empty; choose another path",
            path.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_must_be_empty_or_missing() {
        let dir = std::env::temp_dir().join(format!("gtui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(check_target(&dir).is_ok());
        std::fs::create_dir_all(&dir).unwrap();
        assert!(check_target(&dir).is_ok());
        std::fs::write(dir.join("x"), "1").unwrap();
        assert!(check_target(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn validate_checks_required_and_typed() {
        let execute: Executor = Arc::new(|_, _| Ok(Outcome::done("ok")));
        let spec = Spec::new("Delete", Style::Confirm, "Delete", execute)
            .field(Field::text("confirm", "Type image name", "").required())
            .typed("api");
        assert_eq!(
            spec.validate(&spec.values()).unwrap_err(),
            "Type image name is required"
        );
        let mut values = spec.values();
        values.0.insert("confirm".into(), "app".into());
        assert_eq!(spec.validate(&values).unwrap_err(), "Type api to confirm");
        values.0.insert("confirm".into(), "api".into());
        assert!(spec.validate(&values).is_ok());
    }

    #[test]
    fn handle_streams_logged_output() {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = OpHandle::with_events(tx);
        handle.log("cloning");
        assert_eq!(handle.text(), "cloning\n");
        assert_eq!(
            rx.try_recv().unwrap(),
            Event::Log {
                text: "cloning".into()
            }
        );
    }

    #[test]
    fn values_parse_pairs() {
        let mut v = Values::default();
        v.0.insert("inputs".into(), "env=prod\n# note\n debug = true ".into());
        assert_eq!(
            v.pairs("inputs").unwrap(),
            vec![
                ("env".into(), "prod".into()),
                ("debug".into(), "true".into())
            ]
        );
        v.0.insert("inputs".into(), "oops".into());
        assert!(v.pairs("inputs").is_err());
    }
}
