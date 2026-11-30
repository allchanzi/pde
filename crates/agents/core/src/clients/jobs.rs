//! Noninteractive runs of a client CLI (design-workflow author and reviewers).
use crate::contracts::workflow::JobRequest;
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// How one client CLI runs a bounded job: prompt on stdin, JSON lines on stdout.
pub trait JobClient: Sync {
    /// Arguments that print the help listing `required_flags`.
    fn help_args(&self) -> &'static [&'static str];
    /// Flags the help must list before Fleetui starts a job.
    fn required_flags(&self) -> &'static [&'static str];
    /// Command that signs the user in.
    fn login(&self) -> &'static str;
    /// What a reviewer's context contains, shown before and stored with a review.
    fn review_context(&self) -> &'static str;
    /// Literal arguments; never a shell string and never a bypass flag.
    fn args(&self, request: &JobRequest) -> Result<Vec<String>, String>;
    /// Environment that isolates a reviewer, prepared under `home`. `source` is
    /// the user's own client home.
    fn isolate(
        &self,
        home: &Path,
        source: Option<PathBuf>,
    ) -> Result<Vec<(&'static str, OsString)>, String>;
    /// Apply one JSON event of the stream to `stream`.
    fn event(&self, value: &Value, stream: &mut JobStream);
    /// Tool attempts that only appear in the client's log.
    fn log_tool_attempts(&self, _log: &str) -> Vec<String> {
        Vec::new()
    }
}

/// Accumulates the JSONL stream; frames may arrive fragmented across reads.
#[derive(Debug, Default)]
pub struct JobStream {
    pending: Vec<u8>,
    pub thread: Option<String>,
    pub message: Option<String>,
    pub completed: bool,
    pub error: Option<String>,
    pub invalid: usize,
    pub oversized: bool,
    /// Tool calls the model made or attempted, as short descriptions.
    pub tools: Vec<String>,
    seen: Vec<String>,
}
impl JobStream {
    pub fn feed(&mut self, client: &dyn JobClient, bytes: &[u8], max_line: usize) {
        for byte in bytes {
            if *byte == b'\n' {
                let line = std::mem::take(&mut self.pending);
                self.line(client, &line);
            } else if self.pending.len() < max_line {
                self.pending.push(*byte);
            } else {
                self.oversized = true;
            }
        }
    }
    pub fn finish(&mut self, client: &dyn JobClient) {
        if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            self.line(client, &line);
        }
    }
    fn line(&mut self, client: &dyn JobClient, line: &[u8]) {
        let Ok(text) = std::str::from_utf8(line) else {
            self.invalid += 1;
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        match serde_json::from_str::<Value>(text) {
            Ok(value) => client.event(&value, self),
            Err(_) => self.invalid += 1,
        }
    }
    /// Record a tool call once: its started and completed events share `id`.
    pub fn tool(&mut self, id: &str, kind: &str, detail: &str) {
        let detail: String = detail
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        let entry = format!("{kind}: {detail}");
        let key = if id.is_empty() {
            entry.clone()
        } else {
            id.to_owned()
        };
        if !self.seen.contains(&key) && self.tools.len() < 50 {
            self.seen.push(key);
            self.tools.push(entry);
        }
    }
}
