mod history;
mod jobs;
mod journal;
mod supervisor;
mod tasks;
use crate::contracts::transport::{Control, Event, Launch};
use crate::{
    Result,
    contracts::{config::JournalConfig as Config, provider::Provider},
};
pub use jobs::Jobs;
#[cfg(any(test, feature = "test-support"))]
pub use jobs::fake_provider;
use journal::{Journal, now};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    time::Instant,
};
pub use supervisor::run as run_supervisor;

pub use crate::contracts::State;
pub struct PreparedSession {
    journal: Journal,
}
impl PreparedSession {
    pub fn identity(&self) -> &str {
        &self.journal.record.id
    }
}
pub fn state_directory() -> Result<std::path::PathBuf> {
    Journal::directory()
}
pub fn recover(directory: &std::path::Path) -> Result<usize> {
    Journal::recover(directory)
}
pub use journal::Recent;
/// Sessions to offer on Home, newest first: Fleetui's own plus the
/// conversations the provider CLIs list in their resume pickers. External
/// rows launch with `base` settings in the conversation's project.
pub fn recent(limit: usize, base: &crate::contracts::config::JournalConfig) -> Vec<Recent> {
    let own = Journal::directory()
        .map(|directory| journal::recent(&directory, limit))
        .unwrap_or_default();
    merge(
        own,
        history::conversations(&history::Stores::from_env(), limit),
        base,
        limit,
    )
}
fn merge(
    mut rows: Vec<Recent>,
    found: Vec<history::Conversation>,
    base: &crate::contracts::config::JournalConfig,
    limit: usize,
) -> Vec<Recent> {
    for conversation in found {
        match rows
            .iter_mut()
            .find(|row| row.resume_id() == Some(conversation.id.as_str()))
        {
            Some(row) => {
                row.updated = row.updated.max(conversation.updated);
                row.title = row.title.take().or(conversation.title);
            }
            None => rows.push(Recent::external(base, conversation)),
        }
    }
    rows.sort_by(|a, b| b.running.cmp(&a.running).then(b.updated.cmp(&a.updated)));
    rows.truncate(limit);
    rows
}
pub struct Session {
    journal: Journal,
    size: (u16, u16),
    input: Option<SyncSender<Control>>,
    events: Receiver<Event>,
    pending_stop: bool,
    pub diagnostic: String,
    pid: Option<u32>,
}
impl Session {
    /// Allocate the journal identity before hook configuration or process startup.
    pub fn prepare(config: Config, version: String) -> Result<PreparedSession> {
        let directory = Journal::directory()?;
        Ok(PreparedSession {
            journal: Journal::create(&directory, config, version)?,
        })
    }
    pub fn start(prepared: PreparedSession, launch: Launch) -> Result<Self> {
        let mut journal = prepared.journal;
        let size = (launch.rows, launch.cols);
        let launch = Control::Start(launch);
        let spawn = Command::new(std::env::current_exe()?)
            .arg("--internal-supervisor")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawn {
            Ok(child) => child,
            Err(error) => {
                journal.record.state = State::Failed;
                journal.record.updated = now();
                journal.record.diagnostic = Some(format!("supervisor spawn: {error}"));
                journal.save()?;
                return Err(error.into());
            }
        };
        let mut stdin = child.stdin.take().ok_or("supervisor stdin unavailable")?;
        let stdout = child.stdout.take().ok_or("supervisor stdout unavailable")?;
        let stderr = child.stderr.take().ok_or("supervisor stderr unavailable")?;
        let (input, commands) = mpsc::sync_channel::<Control>(32);
        let (event_sender, events) = mpsc::sync_channel(64);
        std::thread::spawn(move || {
            for message in std::iter::once(launch).chain(commands) {
                let Ok(mut bytes) = serde_json::to_vec(&message) else {
                    break;
                };
                bytes.push(b'\n');
                if stdin.write_all(&bytes).is_err() {
                    break;
                }
            }
            // EOF on this pipe is also the crash cleanup signal.
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let event = match line {
                    Ok(line) => serde_json::from_str(&line)
                        .unwrap_or_else(|e| Event::Error(format!("supervisor protocol: {e}"))),
                    Err(e) => Event::Error(format!("supervisor I/O: {e}")),
                };
                if event_sender.send(event).is_err() {
                    break;
                }
            }
            let status = child.wait();
            use std::io::Read;
            let mut diagnostic = String::new();
            let _ = stderr.take(8192).read_to_string(&mut diagnostic);
            let _ = event_sender.send(Event::Error(format!(
                "supervisor closed ({status:?}) {diagnostic}"
            )));
        });
        Ok(Self {
            size,
            journal,
            input: Some(input),
            events,
            pending_stop: false,
            diagnostic: String::new(),
            pid: None,
        })
    }
    pub fn state(&self) -> State {
        self.journal.record.state
    }
    fn send(&self, control: Control) -> Result<()> {
        let sender = self.input.as_ref().ok_or("session disconnected")?;
        match sender.try_send(control) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                Err("input queue full; input was not sent, retry after the agent catches up".into())
            }
            Err(TrySendError::Disconnected(_)) => Err("supervisor disconnected".into()),
        }
    }
    pub fn input(&self, bytes: Vec<u8>) -> Result<()> {
        if !self.state().active() || self.state() == State::Stopping {
            return Err("agent is not accepting input".into());
        }
        if bytes.len() > 16 * 1024 {
            return Err("paste exceeds 16 KiB; split it into smaller pastes".into());
        }
        self.send(Control::Input(bytes))
    }
    pub fn stop(&mut self) -> Result<()> {
        if self.state().active() && self.state() != State::Stopping {
            self.journal.record.state = State::Stopping;
            self.journal.record.updated = now();
            self.pending_stop = true;
            self.journal.save()?;
        }
        Ok(())
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        if self.size == (rows.max(1), cols.max(1)) {
            return Ok(());
        }
        if self.state().active() {
            self.send(Control::Resize(rows.max(1), cols.max(1)))?;
        }
        self.size = (rows.max(1), cols.max(1));
        Ok(())
    }
    pub fn tick(&mut self, mut output: impl FnMut(&[u8]) -> Vec<u8>) -> Result<()> {
        if self.pending_stop {
            match self.send(Control::Stop) {
                Ok(()) => self.pending_stop = false,
                Err(_) if self.input.as_ref().is_some() => {}
                Err(e) => return Err(e),
            }
        }
        let start = Instant::now();
        for _ in 0..32 {
            let event = match self.events.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.state().active() {
                        self.finish_interrupted("supervisor connection lost")?;
                    }
                    break;
                }
            };
            match event {
                Event::Started(pid) => {
                    self.pid = Some(pid);
                    if self.state() == State::Starting {
                        self.journal.record.state = State::Running;
                        self.journal.record.updated = now();
                        self.journal.save()?;
                    }
                }
                Event::Output(bytes) => {
                    let replies = output(&bytes);
                    if !replies.is_empty() && self.state() == State::Running {
                        self.input(replies)?;
                    }
                }
                Event::End {
                    code,
                    signal,
                    stopped,
                    error,
                } => {
                    self.pending_stop = false;
                    self.journal.record.state = State::finish(
                        stopped,
                        error.is_some(),
                        code == Some(0) && signal.is_none(),
                    );
                    self.journal.record.exit_code = code;
                    self.journal.record.signal = signal;
                    self.journal.record.diagnostic = error.clone();
                    self.journal.record.updated = now();
                    self.diagnostic = error.unwrap_or_else(|| {
                        "CLI ended; implementation success requires your review".into()
                    });
                    self.journal.save()?;
                    self.input.take();
                }
                Event::Error(error) => {
                    if self.state().active() {
                        self.finish_interrupted(&error)?;
                    }
                }
            }
            if start.elapsed().as_millis() >= 5 {
                break;
            }
        }
        Ok(())
    }
    fn finish_interrupted(&mut self, error: &str) -> Result<()> {
        self.pending_stop = false;
        self.journal.record.state = if self.pid.is_none() {
            State::Failed
        } else {
            State::Interrupted
        };
        self.journal.record.updated = now();
        self.journal.record.diagnostic = Some(error.into());
        self.diagnostic = error.into();
        self.input.take();
        self.journal.save()
    }
    pub fn identity(&self) -> &str {
        &self.journal.record.id
    }
    pub fn resume(&self) -> Option<&str> {
        self.journal.record.config.resume.as_deref()
    }
    /// Persist the provider conversation ID once it is known.
    pub fn record_conversation(&mut self, id: &str) -> Result<()> {
        self.journal.set_conversation(id)
    }
    pub fn provider(&self) -> Provider {
        self.journal
            .record
            .config
            .provider
            .expect("immutable session has provider")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_merges_provider_history_once_per_conversation_newest_first() {
        use crate::contracts::provider::Provider;
        let base = Recent::sample("base", "/work/base", true, false).config;
        let own = Recent::sample("a", "/work/a", true, false);
        let own_updated = own.updated;
        let found = |id: &str, provider, updated, title: &str| history::Conversation {
            provider,
            id: id.into(),
            cwd: "/work/other".into(),
            updated,
            title: Some(title.into()),
        };
        let rows = merge(
            vec![own],
            vec![
                found(
                    "conversation-a",
                    Provider::Claude,
                    own_updated + 60,
                    "Known",
                ),
                found("outside", Provider::Codex, own_updated + 30, "From the CLI"),
                found("older", Provider::Codex, 1, "Too old"),
            ],
            &base,
            2,
        );
        let summary: Vec<_> = rows
            .iter()
            .map(|r| (r.resume_id(), r.title.as_deref(), r.external))
            .collect();
        assert_eq!(
            summary,
            [
                (Some("conversation-a"), Some("Known"), false),
                (Some("outside"), Some("From the CLI"), true),
            ]
        );
        assert_eq!(rows[0].updated, own_updated + 60);
        assert_eq!(rows[1].config.provider, Some(Provider::Codex));
        assert_eq!(rows[1].config.cwd, std::path::PathBuf::from("/work/other"));
        assert_eq!(rows[1].config.model, None);
    }
    #[test]
    fn lifecycle_distinguishes_stop_exit_failure() {
        assert!(State::Starting.active());
        assert!(State::Stopping.active());
        assert_eq!(State::finish(false, false, true), State::Exited);
        assert_eq!(State::finish(false, false, false), State::Failed);
        assert_eq!(State::finish(true, false, false), State::Cancelled);
        assert_eq!(State::finish(true, true, false), State::Failed);
        assert!(!State::Interrupted.active());
    }
}
