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
    /// Flags the help must list before Factory starts a job.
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
    /// Readable lines for one JSON event, for the live transcript; `full` keeps
    /// every character (and line break) of what went to and from the model.
    fn transcript(&self, _value: &Value, _full: bool) -> Vec<String> {
        Vec::new()
    }
    /// What a job started with `args` may and may not do, one line each.
    fn limits(&self, _args: &[String]) -> Vec<String> {
        Vec::new()
    }
    /// The conversation (session or thread) ID an event announces.
    fn conversation(&self, _value: &Value) -> Option<String> {
        None
    }
    /// The API this CLI calls, when its requests can pass through the capture
    /// proxy; `home` is the configuration directory the job runs with.
    fn upstream(&self, _home: Option<&Path>) -> Option<String> {
        None
    }
    /// Point the CLI at the capture proxy listening on `url`.
    fn route(&self, _url: &str, _command: &mut std::process::Command, _args: &mut Vec<String>) {}
}

/// File next to a job's schema that keeps its raw JSONL stream.
pub const EVENTS: &str = "events.jsonl";
/// File next to a job's schema that keeps the exact prompt sent on stdin.
pub const PROMPT: &str = "prompt.txt";

/// The last conversation a job's saved stream announced; a task that retried
/// after failed checks ran more than one.
pub fn conversation(client: &dyn JobClient, path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|value| client.conversation(&value))
        .last()
}

/// Readable transcript of a job's saved stream, from at most its last `limit` bytes.
pub fn transcript(client: &dyn JobClient, path: &Path, limit: u64, full: bool) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let start = file.metadata().map_or(0, |m| m.len().saturating_sub(limit));
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    // A tail that starts mid-line drops that partial line; the last one may still be arriving.
    text.lines()
        .skip(usize::from(start > 0))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .flat_map(|value| client.transcript(&value, full))
        .flat_map(|entry| entry.lines().map(str::to_owned).collect::<Vec<_>>())
        .collect()
}

/// At most `max` characters without control characters; unbounded text keeps its line breaks.
pub fn clip(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .map(|c| {
            if c.is_control() && !(max == usize::MAX && c == '\n') {
                ' '
            } else {
                c
            }
        })
        .take(max)
        .collect();
    if text.chars().count() > max {
        format!("{line}…")
    } else {
        line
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
