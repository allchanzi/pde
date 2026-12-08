//! Persisted design workflow schema. Kept apart from session journals.
use crate::contracts::provider::Provider;
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}
impl JobState {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "QUEUED",
            Self::Running => "RUNNING",
            Self::Succeeded => "DONE",
            Self::Failed => "FAILED",
            Self::Cancelled => "STOPPED",
            Self::Interrupted => "INTERRUPTED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Origin {
    Brief,
    Imported { original: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    pub job: String,
    pub questions: Vec<String>,
    pub answers: Vec<String>,
    /// Answers were sent to the author with an explicit Continue.
    pub sent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionSource {
    Draft,
    Revision,
    Imported,
    /// The working document was edited outside Factory before a review froze it.
    WorkingCopy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub number: u32,
    pub digest: String,
    pub bytes: u64,
    pub created: u64,
    pub source: RevisionSource,
    pub job: Option<String>,
    /// The content was written to the working document path.
    pub written: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorKind {
    Draft,
    Revision,
    /// Splits the approved document into implementation tasks.
    Split,
}
impl AuthorKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Revision => "revision",
            Self::Split => "task plan",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorJob {
    pub id: String,
    pub kind: AuthorKind,
    pub base_revision: Option<u32>,
    pub feedback: Option<String>,
    pub state: JobState,
    pub error: Option<String>,
    pub result: Option<String>,
    pub args: Vec<String>,
    pub created: u64,
    pub finished: Option<u64>,
    #[serde(default)]
    pub role: Role,
    /// Tools the author used (it may read the project); recorded for audit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Perspective {
    Architecture,
    Requirements,
    Readiness,
    /// A reviewer defined in the project's role templates, by name.
    #[serde(untagged)]
    Custom(String),
}
impl Perspective {
    pub const BUILT_IN: [Self; 3] = [Self::Architecture, Self::Requirements, Self::Readiness];
    /// A built-in reviewer by its short name or title, else a custom one.
    pub fn named(name: &str) -> Self {
        Self::BUILT_IN
            .into_iter()
            .find(|p| {
                let title = p.title();
                name.eq_ignore_ascii_case(title)
                    || serde_json::to_value(p).is_ok_and(|key| {
                        key.as_str()
                            .is_some_and(|key| key.eq_ignore_ascii_case(name))
                    })
            })
            .unwrap_or_else(|| Self::Custom(name.to_owned()))
    }
    pub fn title(&self) -> &str {
        match self {
            Self::Architecture => "Architecture",
            Self::Requirements => "Requirements and clarity",
            Self::Readiness => "Implementation readiness",
            Self::Custom(name) => name,
        }
    }
}

/// Client, model and effort of one job; unset values use the client's defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Role {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Name of the template the unset values come from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}
impl Role {
    pub fn provider(&self) -> Provider {
        self.provider.unwrap_or_default()
    }
    /// "Claude haiku, effort low", after "opus · " when a template set it.
    pub fn label(&self) -> String {
        format!(
            "{}{} {}{}",
            self.template
                .as_ref()
                .map(|t| format!("{t} · "))
                .unwrap_or_default(),
            self.provider().short_name(),
            self.model.as_deref().unwrap_or("default model"),
            self.effort
                .as_ref()
                .map(|e| format!(", effort {e}"))
                .unwrap_or_default()
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceItem {
    pub path: String,
    pub digest: String,
    pub bytes: u64,
    /// File name inside the attempt's frozen snapshot.
    pub frozen: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub perspective: Perspective,
    pub job: String,
    pub state: JobState,
    pub error: Option<String>,
    pub args: Vec<String>,
    #[serde(default)]
    pub role: Role,
    /// Rubric from the role template, when it replaced the built-in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// What context the reviewer actually had, including known limitations.
    pub context: String,
    pub findings: Option<u32>,
    pub summary: Option<String>,
    pub finished: Option<u64>,
    /// Tools the reviewer used or attempted; any entry voids the result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub id: String,
    pub number: u32,
    pub revision: u32,
    pub document_digest: String,
    /// Directory name of the frozen snapshot inside the workflow store.
    pub snapshot: String,
    pub evidence: Vec<EvidenceItem>,
    pub retry_of: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub created: u64,
    pub checks: Vec<Check>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocker,
    Major,
    Minor,
    Note,
}
impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Blocker => "BLOCKER",
            Self::Major => "MAJOR",
            Self::Minor => "MINOR",
            Self::Note => "NOTE",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    #[default]
    Undecided,
    Accepted,
    Rejected,
    Deferred,
}
impl Decision {
    pub const ALL: [Self; 4] = [
        Self::Accepted,
        Self::Rejected,
        Self::Deferred,
        Self::Undecided,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Undecided => "Undecided",
            Self::Accepted => "Accepted",
            Self::Rejected => "Rejected",
            Self::Deferred => "Deferred",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    #[default]
    NeedsChanges,
    NeedsVerification,
    Resolved,
}
impl Resolution {
    pub const ALL: [Self; 3] = [Self::NeedsChanges, Self::NeedsVerification, Self::Resolved];
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsChanges => "Needs changes",
            Self::NeedsVerification => "Needs verification",
            Self::Resolved => "Resolved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub id: String,
    pub workflow: String,
    pub attempt: String,
    pub revision: u32,
    pub perspective: Perspective,
    pub job: String,
    pub severity: Severity,
    pub title: String,
    pub explanation: String,
    pub evidence: Vec<String>,
    pub recommendation: String,
    pub decision: Decision,
    pub reason: String,
    pub resolution: Resolution,
    pub comment: String,
    /// Selected for the next author feedback.
    pub include: bool,
    /// Explicitly recorded as an accepted risk before approval.
    pub accepted_risk: bool,
    pub decided: Option<u64>,
}
impl Finding {
    pub fn blocks_approval(&self) -> bool {
        self.decision == Decision::Accepted
            && self.resolution != Resolution::Resolved
            && self.severity <= Severity::Major
            && !self.accepted_risk
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub revision: u32,
    pub digest: String,
    pub created: u64,
    pub accepted_risks: Vec<String>,
    /// Findings that were still rejected, deferred or unresolved, with state.
    pub remaining: Vec<String>,
}

/// An approved revision handed over for implementation. Factory never runs the
/// implementation itself: the prompt goes to the assistant session (pasted,
/// not sent) or to the clipboard, and the user decides when it starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub id: String,
    pub approval: String,
    pub revision: u32,
    pub digest: String,
    pub created: u64,
    /// "assistant session" or "clipboard".
    pub target: String,
    /// The exact prompt, saved in the workflow store.
    pub prompt: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feedback {
    pub id: String,
    pub created: u64,
    pub revision: Option<u32>,
    pub text: String,
    pub findings: Vec<String>,
    pub job: Option<String>,
    pub exported: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    #[default]
    Planned,
    /// An agent, a verification, a merge or a discard is in progress.
    Running,
    /// Committed in its worktree after the verification passed.
    Verified,
    Merged,
    Failed,
    Stopped,
    Interrupted,
}
impl TaskState {
    pub fn active(self) -> bool {
        self == Self::Running
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Planned => "PLANNED",
            Self::Running => "RUNNING",
            Self::Verified => "VERIFIED",
            Self::Merged => "MERGED",
            Self::Failed => "FAILED",
            Self::Stopped => "STOPPED",
            Self::Interrupted => "INTERRUPTED",
        }
    }
}

/// One implementation task of an approved revision.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    pub number: u32,
    pub title: String,
    pub instructions: String,
    /// Files the planner expects to change; guidance, not a limit.
    pub files: Vec<String>,
    /// Numbers of tasks that must be merged first.
    pub depends: Vec<u32>,
    pub verify: Vec<String>,
    pub state: TaskState,
    /// State before the running step; a step that changes nothing restores it.
    pub before: TaskState,
    /// Job ID of the running step.
    pub run: Option<String>,
    /// Job ID of the last implementer run, kept after it ends so its input and stream stay readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_run: Option<String>,
    #[serde(skip)]
    pub progress: String,
    /// The task's worktree exists, or may exist after an interruption.
    pub worktree: bool,
    pub path: String,
    pub branch: String,
    /// The verified commit.
    pub commit: Option<String>,
    pub summary: Option<String>,
    pub error: Option<String>,
    /// Output of the verification that failed last.
    pub log: String,
    pub role: Role,
    pub args: Vec<String>,
}

/// The approved revision split into tasks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub id: String,
    pub approval: String,
    pub revision: u32,
    /// Branch the tasks start from and are merged into.
    pub target: String,
    pub created: u64,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workflow {
    pub schema_version: u32,
    pub id: String,
    pub project: String,
    pub title: String,
    pub created: u64,
    pub updated: u64,
    pub origin: Origin,
    pub brief: String,
    /// Working document, relative to the project.
    pub document: String,
    /// Selected evidence, relative to the project.
    pub evidence: Vec<String>,
    pub exchanges: Vec<Exchange>,
    pub revisions: Vec<Revision>,
    pub author_jobs: Vec<AuthorJob>,
    pub attempts: Vec<Attempt>,
    pub findings: Vec<Finding>,
    pub approvals: Vec<Approval>,
    pub feedback: Vec<Feedback>,
    /// Unsent free-text revision request, kept across navigation and restarts.
    pub request_draft: String,
    pub next_finding: u32,
    /// Digest of the skeleton Factory created at the document path when the
    /// brief was saved; unchanged, it may be replaced by the first draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skeleton: Option<String>,
    /// Implementation handoffs of approved revisions, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handoffs: Vec<Handoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Split>,
    /// Who runs this workflow's jobs, chosen on its Team page; the project's
    /// roles until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<super::roles::Roles>,
    /// Compose file and service versions of the QA test stack.
    #[serde(default, skip_serializing_if = "is_default")]
    pub stack: super::stack::Stack,
}
fn is_default(stack: &super::stack::Stack) -> bool {
    *stack == super::stack::Stack::default()
}
impl Workflow {
    pub fn latest_revision(&self) -> Option<&Revision> {
        self.revisions.last()
    }
    pub fn pending_questions(&self) -> Option<&Exchange> {
        self.exchanges.last().filter(|e| !e.sent)
    }
    pub fn active_author(&self) -> Option<&AuthorJob> {
        self.author_jobs.iter().find(|j| j.state.active())
    }
    pub fn active_attempt(&self) -> Option<&Attempt> {
        self.attempts
            .iter()
            .find(|a| a.checks.iter().any(|c| c.state.active()))
    }
    pub fn active_task(&self) -> bool {
        self.split
            .iter()
            .any(|s| s.tasks.iter().any(|t| t.state.active()))
    }
    pub fn busy(&self) -> bool {
        self.active_author().is_some() || self.active_attempt().is_some() || self.active_task()
    }
}
