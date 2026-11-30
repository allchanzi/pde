//! PDE domain logic without any UI: projects, layouts, workspaces, worktrees and the
//! external commands that act on them. The TUI, CLI and HTTP API are thin front ends.

pub mod create_project;
pub mod process;
pub mod root;
pub mod workspace;
pub mod worktree;

use serde::{Deserialize, Serialize};

/// Progress reported by long-running operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Step { message: String },
    Output { line: String, stderr: bool },
}

impl Event {
    /// The variant name in snake_case, used as the SSE event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Step { .. } => "step",
            Self::Output { .. } => "output",
        }
    }
}
