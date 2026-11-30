//! Noninteractive provider jobs requested by the design workflow and run by
//! the app through agent_session. Workflow state itself stays in its feature.
use super::provider::Provider;
use serde::Serialize;
use std::{path::PathBuf, time::Duration};

/// Which side of the Elephant-Goldfish split a job belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobRole {
    /// Retains the brief, evidence and author exchange; runs in the project.
    Author,
    /// Sees only a frozen snapshot; runs in the snapshot directory.
    Reviewer,
    /// Edits files in its own git worktree; never in the user's checkout.
    Implementer,
}

/// One bounded, noninteractive provider run. The prompt is sent on stdin.
#[derive(Clone, Debug)]
pub struct JobRequest {
    pub id: String,
    pub role: JobRole,
    /// Client whose CLI contract `program` follows.
    pub provider: Provider,
    /// Provider executable; the client CLI in production, a fixture in tests.
    pub program: PathBuf,
    /// Working directory and provider workspace root.
    pub cwd: PathBuf,
    pub prompt: String,
    /// JSON Schema the final structured response must follow.
    pub schema: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub timeout: Duration,
    /// Limit for all stdout bytes; the final message has its own limit.
    pub max_output: usize,
    /// Fresh provider home for this job only (reviewers): just the login is
    /// linked in, so global instructions, skills, plugins, MCP servers,
    /// memories and history of the user's own home are not loaded.
    pub isolated_home: Option<PathBuf>,
}

#[cfg(any(test, feature = "test-support"))]
impl JobRequest {
    pub fn sample(provider: Provider, role: JobRole) -> Self {
        Self {
            id: "j".into(),
            role,
            provider,
            program: provider.program().into(),
            cwd: "/p".into(),
            prompt: String::new(),
            schema: "/s".into(),
            model: None,
            effort: None,
            timeout: Duration::from_secs(1),
            max_output: 1,
            isolated_home: None,
        }
    }
}

/// Lifecycle updates for a job, delivered without blocking the UI thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobEvent {
    Started {
        id: String,
        /// Exact provider arguments, recorded so the context is auditable.
        args: Vec<String>,
    },
    Finished {
        id: String,
        outcome: JobOutcome,
    },
    /// What a running task is doing now.
    Progress {
        id: String,
        text: String,
    },
    TaskFinished {
        id: String,
        outcome: TaskOutcome,
    },
}

/// Where one implementation task works.
#[derive(Clone, Debug)]
pub struct TaskGit {
    pub project: PathBuf,
    /// Its base name is unique: git names the worktree's metadata after it.
    pub worktree: PathBuf,
    pub branch: String,
    /// Branch of the checkout the plan was made for.
    pub target: String,
}

#[derive(Clone, Debug)]
pub struct TaskRequest {
    pub id: String,
    pub place: TaskGit,
    pub step: TaskStep,
}

#[derive(Clone, Debug)]
pub enum TaskStep {
    /// Implement, verify and commit in the task's worktree.
    Run(Box<TaskRun>),
    /// Fast-forward the checkout to the verified `commit`. When the target
    /// moved, update and verify the worktree instead.
    Integrate {
        commit: String,
        verify: Vec<String>,
        verify_timeout: Duration,
    },
    /// Delete the task's worktree and branch.
    Discard,
}

#[derive(Clone, Debug)]
pub struct TaskRun {
    /// Its answer is JSON with `summary` and, when the agent gave up, `blocked`.
    /// The runner sets `cwd` to the worktree.
    pub job: JobRequest,
    /// Approved document, relative to the project; the agent must not edit it.
    pub document: String,
    pub verify: Vec<String>,
    /// Limit of each verification command.
    pub verify_timeout: Duration,
    pub commit_message: String,
    pub attempts: u32,
    /// Verification output of an earlier run in the same worktree.
    pub feedback: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskOutcome {
    Verified {
        commit: String,
        /// The agent's report; `None` when no agent ran.
        summary: Option<String>,
    },
    Merged {
        /// Why the worktree or branch could not be removed.
        note: Option<String>,
    },
    Discarded,
    Failed {
        error: String,
        log: String,
    },
    /// Nothing changed; the reason is for the user.
    Kept(String),
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobOutcome {
    /// Clean exit, a completed turn and a final message. The workflow still
    /// validates the message against its own schema.
    Completed {
        message: String,
        thread: Option<String>,
        /// Tool calls or attempts seen in the stream or the provider log.
        tools: Vec<String>,
    },
    Failed(String),
    Cancelled,
}

/// Agent id of the design-workflow coordinator in the shared evidence snapshot.
/// The map shows its children (author and reviewer jobs) without `x`.
pub const MAP_COORDINATOR: &str = "fleetui-design-workflow";
/// `Communication::observation_id` prefix of workflow assignments; their
/// messages are an assignment and a returned result, not hook captures.
pub const MAP_OBSERVATION_PREFIX: &str = "workflow:";
