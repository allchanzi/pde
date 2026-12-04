mod history;
mod jobs;
mod journal;
mod supervisor;
mod tasks;
use crate::contracts::transport::{Control, Event, Launch, PROTOCOL};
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
    os::unix::{fs::OpenOptionsExt, net::UnixStream, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    time::{Duration, Instant},
};
pub use supervisor::{run as run_supervisor, run_detached as run_detached_supervisor};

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
pub use journal::{Listed, Recent, list, socket};
/// Sessions to offer on Home, newest first: Factory's own plus the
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
    /// Shared with the writer thread so `Drop` can send `Stop` without interleaving.
    stream: Arc<Mutex<UnixStream>>,
    size: (u16, u16),
    input: Option<SyncSender<Control>>,
    events: Receiver<Event>,
    pending_stop: bool,
    pub diagnostic: String,
    pid: Option<u32>,
    /// The PTY size, which the most recently active client decides.
    pty: (u16, u16),
    /// Clients attached to the supervisor, this one included.
    clients: usize,
    /// Hook datagrams the supervisor relayed, for observation.
    observed: Vec<Vec<u8>>,
    /// Leaving keeps the agent running instead of stopping it.
    detached: bool,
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
        let stream = match spawn_supervisor(&journal) {
            Ok(stream) => stream,
            Err(error) => {
                journal.record.state = State::Failed;
                journal.record.updated = now();
                journal.record.diagnostic = Some(format!("supervisor spawn: {error}"));
                journal.save()?;
                return Err(error);
            }
        };
        let opening = vec![
            Control::Hello { protocol: PROTOCOL },
            Control::Start(launch),
        ];
        let (input, events, stream) = connect(stream, opening, journal.path())?;
        Ok(Self {
            size,
            journal,
            stream,
            input: Some(input),
            events,
            pending_stop: false,
            diagnostic: String::new(),
            pid: None,
            pty: size,
            clients: 1,
            observed: Vec::new(),
            detached: false,
        })
    }
    /// Attach to a session that a supervisor runs, started by this or another Factory.
    pub fn attach(id: &str) -> Result<Self> {
        let journal = Journal::open(&Journal::directory()?, id)?;
        let mut stream = UnixStream::connect(journal.path().with_extension("sock"))
            .map_err(|e| format!("the session is no longer running ({e})"))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut hello = serde_json::to_vec(&Control::Hello { protocol: PROTOCOL })?;
        hello.push(b'\n');
        stream.write_all(&hello)?;
        // Read the Welcome byte by byte: a buffered reader would swallow what follows.
        let mut line = Vec::new();
        let mut byte = [0u8];
        while std::io::Read::read(&mut stream, &mut byte)? == 1 && byte[0] != b'\n' {
            line.push(byte[0]);
        }
        let Event::Welcome {
            protocol,
            version,
            pid,
        } = serde_json::from_slice(&line)?
        else {
            return Err("the session did not answer".into());
        };
        if protocol != PROTOCOL {
            return Err(format!(
                "this session runs under factory {version}, which this Factory cannot attach to"
            )
            .into());
        }
        stream.set_read_timeout(None)?;
        let (input, events, stream) = connect(stream, Vec::new(), journal.path())?;
        Ok(Self {
            // Unknown until the first resize, which therefore always reaches the supervisor.
            size: (0, 0),
            journal,
            stream,
            input: Some(input),
            events,
            pending_stop: false,
            diagnostic: String::new(),
            pid,
            pty: (24, 80),
            clients: 1,
            observed: Vec::new(),
            detached: false,
        })
    }
    /// Leave the session running and close this connection.
    pub fn detach(mut self) {
        self.detached = true;
        let stream = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    /// The PTY size; a client draws the screen at this size, cropped or padded.
    pub fn pty_size(&self) -> (u16, u16) {
        self.pty
    }
    /// Hook datagrams received since the last call.
    pub fn take_observed(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.observed)
    }
    pub fn clients(&self) -> usize {
        self.clients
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
                Event::Welcome { protocol, .. } if protocol != PROTOCOL => {
                    let error =
                        format!("supervisor speaks protocol {protocol}, this Factory {PROTOCOL}");
                    self.finish_interrupted(&error)?;
                }
                Event::Welcome { .. } => {}
                Event::Size(rows, cols) => self.pty = (rows, cols),
                Event::Clients(count) => self.clients = count,
                Event::Observed(datagram) => self.observed.push(datagram),
                Event::Started(pid) => {
                    self.pid = Some(pid);
                    if self.state() == State::Starting {
                        self.journal.record.state = State::Running;
                        self.journal.record.updated = now();
                        self.journal.save()?;
                    }
                }
                // The supervisor answers terminal queries; the client's parser only draws.
                Event::Output(bytes) => {
                    output(&bytes);
                }
                Event::Snapshot { rows, cols, screen } => {
                    self.pty = (rows, cols);
                    output(&screen);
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

type Connection = (SyncSender<Control>, Receiver<Event>, Arc<Mutex<UnixStream>>);
/// Threads that write `opening` and then queued controls, and read events.
fn connect(stream: UnixStream, opening: Vec<Control>, journal: &Path) -> Result<Connection> {
    let reader = stream.try_clone()?;
    let stream = Arc::new(Mutex::new(stream));
    let writer = Arc::clone(&stream);
    let (input, commands) = mpsc::sync_channel::<Control>(32);
    let (event_sender, events) = mpsc::sync_channel(64);
    std::thread::spawn(move || {
        for message in opening.into_iter().chain(commands) {
            if write_control(&writer, &message).is_err() {
                break;
            }
        }
    });
    let log = journal.with_extension("log");
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            let event = match line {
                Ok(line) => serde_json::from_str(&line)
                    .unwrap_or_else(|e| Event::Error(format!("supervisor protocol: {e}"))),
                Err(e) => Event::Error(format!("supervisor I/O: {e}")),
            };
            if event_sender.send(event).is_err() {
                return;
            }
        }
        let _ = event_sender.send(Event::Error(format!(
            "supervisor closed; see {}",
            log.display()
        )));
    });
    Ok((input, events, stream))
}
fn write_control(stream: &Mutex<UnixStream>, message: &Control) -> Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    let mut stream = stream.lock().unwrap_or_else(|e| e.into_inner());
    stream.write_all(&bytes)?;
    Ok(())
}

/// Start a supervisor that outlives this process and connect to it. It holds
/// the journal lock through the inherited descriptor and listens next to the journal.
fn spawn_supervisor(journal: &Journal) -> Result<UnixStream> {
    let socket = journal.path().with_extension("sock");
    // sockaddr_un holds about 100 bytes of path on Linux and macOS.
    if socket.as_os_str().len() > 100 {
        return Err("the state directory path is too long for a session socket".into());
    }
    let log = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(journal.path().with_extension("log"))?;
    let lock = journal
        .lock_fd()
        .ok_or("only the session's creator starts its supervisor")?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--internal-supervisor")
        .arg("--socket")
        .arg(&socket)
        .arg("--journal")
        .arg(journal.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            // Its own session: no terminal hangup reaches it when the TUI's terminal closes.
            if libc::setsid() < 0 || libc::fcntl(lock, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or("supervisor stdout unavailable")?;
    let (ready, waiting) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = ready.send(line);
    });
    // Reap it whenever it ends; it may outlive this process.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let line = waiting
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "supervisor did not start in time")?;
    if line.trim() != "ready" {
        return Err(format!(
            "supervisor did not start; see {}",
            journal.path().with_extension("log").display()
        )
        .into());
    }
    Ok(UnixStream::connect(&socket)?)
}

impl Drop for Session {
    /// Leaving a running session stops it, as it did when the TUI owned the pipes.
    fn drop(&mut self) {
        if self.state().active() && !self.detached {
            let _ = write_control(&self.stream, &Control::Stop);
        }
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
