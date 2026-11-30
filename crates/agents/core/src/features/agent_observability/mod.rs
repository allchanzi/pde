//! Best-effort hooks plus bounded public Codex transcript messages; no screen scraping.
use crate::Result;
use crate::contracts::{
    attention::{AgentState, Rollup},
    config::LaunchParameters as Config,
    mcp, new_id, now, *,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
            net::UnixDatagram,
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
};

mod agent_record;
#[allow(unused_imports)]
#[path = "mcp.rs"]
mod capture_mcp;
mod communication;
mod discovery;

const HISTORY: usize = 256;
const ENTRIES: usize = 512;

impl HookEvent {
    fn from_provider(value: &Value) -> Option<Self> {
        let event = value.get("hook_event_name")?.as_str()?;
        if !matches!(
            event,
            "McpMessage"
                | "SessionStart"
                | "SessionEnd"
                | "PreToolUse"
                | "PostToolUse"
                | "PostToolUseFailure"
                | "SubagentStart"
                | "SubagentStop"
                | "PreCompact"
                | "PostCompact"
                | "InstructionsLoaded"
                | "UserPromptSubmit"
                | "PermissionRequest"
                | "PermissionDenied"
                | "Notification"
                | "Stop"
                | "StopFailure"
                | "Interrupt"
        ) {
            return None;
        }
        let tool = value.get("tool_name").and_then(Value::as_str).unwrap_or("");
        let skill = if tool == "Skill" {
            value
                .pointer("/tool_input/skill")
                .and_then(Value::as_str)
                .unwrap_or("")
        } else {
            ""
        };
        let decoded_response = value
            .get("tool_response")
            .and_then(Value::as_str)
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let agent_tool = tool.strip_prefix("collaboration").unwrap_or(tool);
        let target = if matches!(
            agent_tool,
            "Agent"
                | "Task"
                | "spawn_agent"
                | "send_input"
                | "wait_agent"
                | "send_message"
                | "followup_task"
        ) {
            [
                "/tool_response/agent_id",
                "/tool_response/agentId",
                "/tool_response/spawned_agent_id",
                "/tool_input/agent_id",
                "/tool_input/id",
                "/tool_input/target",
            ]
            .iter()
            .find_map(|path| value.pointer(path).and_then(Value::as_str))
            .or_else(|| {
                value
                    .pointer("/tool_response/task_name")
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                decoded_response
                    .as_ref()
                    .and_then(|response| {
                        response
                            .get("agent_id")
                            .or_else(|| response.get("task_name"))
                    })
                    .and_then(Value::as_str)
            })
            .unwrap_or("")
        } else {
            ""
        };
        Some(Self {
            mcp: None,
            parent_agent: clean(
                value
                    .get("parent_agent_id")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
            target_agent: clean(target),
            input: communication::payload(value.get("tool_input")),
            output: communication::payload(
                value.get("tool_response").or_else(|| value.get("error")),
            ),
            // Only the enumerated type is kept; the free-text message is never read.
            notice: if event == "Notification" {
                clean(
                    value
                        .get("notification_type")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                )
            } else {
                String::new()
            },
            session: clean(value.get("session_id")?.as_str()?),
            event: event.into(),
            tool: clean(tool),
            skill: clean(skill),
            agent: clean(
                value
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .unwrap_or("main"),
            ),
            agent_type: clean(
                value
                    .get("agent_type")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
            call: clean(
                value
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
        })
    }
}
/// The same trimming as the hook sender uses, so `tick` can verify events.
use crate::contracts::clean;

/// Hook mode always succeeds and emits no provider-visible output or decisions.
pub fn hook() {
    capture(false);
}
pub fn mcp_hook() {
    capture(true);
}
fn capture(wire: bool) {
    let result = (|| -> Result<()> {
        let path = std::env::var_os("FLEETUI_OBSERVE_SOCKET").ok_or("no observer")?;
        let mut data = Vec::new();
        std::io::stdin()
            .take(1024 * 1024 + 1)
            .read_to_end(&mut data)?;
        if data.len() > 1024 * 1024 {
            return Ok(());
        }
        let value: Value = serde_json::from_slice(&data)?;
        let event = if wire {
            let Some(frame) = mcp::Frame::from_capture(&value) else {
                return Ok(());
            };
            let Some(mut event) = HookEvent::from_provider(
                &json!({"session_id":value.get("session_id"), "hook_event_name":"McpMessage", "agent_id":value.get("agent_id").and_then(Value::as_str).unwrap_or("main")}),
            ) else {
                return Ok(());
            };
            event.mcp = Some(frame);
            event
        } else {
            let Some(event) = HookEvent::from_provider(&value) else {
                return Ok(());
            };
            if event.event == "McpMessage" {
                return Ok(());
            }
            event
        };
        let socket = UnixDatagram::unbound()?;
        socket.set_nonblocking(true)?;
        socket.send_to(&serde_json::to_vec(&event)?, Path::new(&path))?;
        Ok(())
    })();
    let _ = result;
}

struct Listener {
    directory: PathBuf,
    socket: UnixDatagram,
    expected: Option<String>,
}
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.directory.join("events.sock"));
        let _ = fs::remove_dir(&self.directory);
    }
}
impl Listener {
    fn new(expected: Option<String>) -> Result<Self> {
        // Unix socket paths are capped at 104 bytes on macOS, whose per-user TMPDIR is long.
        let base = Some(std::env::temp_dir())
            .filter(|p| p.as_os_str().len() <= 32)
            .unwrap_or_else(|| "/tmp".into());
        let directory = base.join(format!("fleetui-observe-{}", new_id()?));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let result = (|| -> Result<UnixDatagram> {
            let socket = UnixDatagram::bind(directory.join("events.sock"))?;
            fs::set_permissions(
                directory.join("events.sock"),
                fs::Permissions::from_mode(0o600),
            )?;
            socket.set_nonblocking(true)?;
            // Authenticate datagrams as originating from this Unix user. macOS has no
            // per-datagram credentials; there the 0700 directory and 0600 socket gate senders.
            #[cfg(target_os = "linux")]
            {
                let enabled: libc::c_int = 1;
                if unsafe {
                    libc::setsockopt(
                        socket.as_raw_fd(),
                        libc::SOL_SOCKET,
                        libc::SO_PASSCRED,
                        (&enabled as *const libc::c_int).cast(),
                        std::mem::size_of_val(&enabled) as _,
                    )
                } < 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
            }
            Ok(socket)
        })();
        match result {
            Ok(socket) => Ok(Self {
                directory,
                socket,
                expected,
            }),
            Err(error) => {
                let _ = fs::remove_dir_all(&directory);
                Err(error)
            }
        }
    }
    fn receive(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
        // SAFETY: iovec, aligned control storage and msghdr remain valid during recvmsg.
        let mut iov = libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        };
        let mut ancillary = [0usize; 16];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ancillary.as_mut_ptr().cast();
        msg.msg_controllen = std::mem::size_of_val(&ancillary) as _;
        let n = unsafe { libc::recvmsg(self.socket.as_raw_fd(), &mut msg, 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
            return Err(std::io::Error::other("truncated observer event"));
        }
        #[cfg(target_os = "linux")]
        Self::check_credentials(&msg)?;
        Ok(n as usize)
    }
    #[cfg(target_os = "linux")]
    fn check_credentials(msg: &libc::msghdr) -> std::io::Result<()> {
        let header = unsafe { libc::CMSG_FIRSTHDR(msg) };
        if header.is_null()
            || unsafe {
                (*header).cmsg_level != libc::SOL_SOCKET
                    || (*header).cmsg_type != libc::SCM_CREDENTIALS
                    || (*header).cmsg_len
                        < libc::CMSG_LEN(std::mem::size_of::<libc::ucred>() as _) as usize
            }
        {
            return Err(std::io::Error::other("missing observer credentials"));
        }
        let credentials =
            unsafe { std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<libc::ucred>()) };
        if credentials.uid != unsafe { libc::geteuid() } {
            return Err(std::io::Error::other("foreign observer user"));
        }
        Ok(())
    }
}

pub struct Observation {
    snapshot: Snapshot,
    agent_loader: Option<Receiver<(Vec<AgentRecord>, agent_record::Cache)>>,
    /// Transcript read positions; lent to the loader thread while it runs.
    agent_cache: agent_record::Cache,
    agent_refresh: std::time::Instant,
    log_file: Option<fs::File>,
    log_root: Option<PathBuf>,
    listener: Option<Listener>,
    inventory: Receiver<Inventory>,
    cancel: Arc<AtomicBool>,
    alerts: Vec<Rollup>,
    last_rollup: AgentState,
}
impl Drop for Observation {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl Observation {
    pub fn prepare_launch(
        &mut self,
        expected: Option<String>,
    ) -> crate::contracts::transport::LaunchAdditions {
        let prepared = (|| -> Result<_> {
            self.enable(expected)?;
            let mut args = Vec::new();
            self.configure(&mut args)?;
            Ok(crate::contracts::transport::LaunchAdditions {
                args,
                socket: self.socket_path(),
            })
        })();
        match prepared {
            Ok(additions) => additions,
            Err(error) => {
                self.listener = None;
                self.snapshot.hooks_enabled = false;
                self.snapshot.notes.push(format!(
                    "Live observation unavailable: {error}; inventory remains available."
                ));
                Default::default()
            }
        }
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn new(config: &Config, version: &str, log_root: Option<PathBuf>) -> Self {
        let (sender, inventory) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let snapshot = config.clone();
        let mapping_inventory = discovery::mapping_inventory(&config.cwd);
        let initial = mapping_inventory.clone();
        std::thread::spawn(move || {
            let result = discovery::discover(&snapshot, &flag, mapping_inventory);
            let _ = sender.send(result);
        });
        Self {
            snapshot: Snapshot {
                entries: initial.entries,
                activity: VecDeque::new(),
                communications: VecDeque::new(),
                timeline: VecDeque::new(),
                mcp_messages: VecDeque::new(),
                agent_records: Vec::new(),
                log_path: None,
                notes: initial.notes,
                connected: false,
                clipped: 0,
                inventory_pending: true,
                mappings: initial.mappings,
                provider: config.provider.unwrap_or_default(),
                version: version.into(),
                hooks_enabled: false,
                attention: Default::default(),
            },
            agent_loader: None,
            agent_cache: Default::default(),
            agent_refresh: std::time::Instant::now(),
            log_file: None,
            log_root,
            listener: None,
            inventory,
            cancel,
            alerts: Vec::new(),
            last_rollup: AgentState::Unknown,
        }
    }
    fn enable(&mut self, expected: Option<String>) -> Result<()> {
        self.listener = Some(Listener::new(expected)?);
        self.snapshot.hooks_enabled = true;
        if let Some(root) = &self.log_root {
            let path = root.join(format!("events-{}.jsonl", new_id()?));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    self.log_file = Some(file);
                    self.snapshot.log_path = Some(path);
                }
                Err(error) => self
                    .snapshot
                    .notes
                    .push(format!("Event log unavailable: {error}")),
            }
        }
        Ok(())
    }
    pub fn conversation_id(&self) -> Option<String> {
        self.listener
            .as_ref()
            .and_then(|listener| listener.expected.clone())
    }
    fn socket_path(&self) -> Option<PathBuf> {
        self.listener
            .as_ref()
            .map(|l| l.directory.join("events.sock"))
    }
    fn configure(&self, args: &mut Vec<String>) -> Result<()> {
        if self.listener.is_none() {
            return Ok(());
        }
        let executable = std::env::current_exe()?;
        let command = format!(
            "{} --internal-observe-hook",
            shell_quote(&executable.to_string_lossy())
        );
        let common = [
            "SessionStart",
            "SessionEnd",
            "PreToolUse",
            "PostToolUse",
            "SubagentStart",
            "SubagentStop",
            "PreCompact",
            "PostCompact",
        ];
        let client = self.snapshot.provider.client();
        let events: Vec<&str> = common
            .into_iter()
            // Attention: these only report state; the hook never prints a decision.
            .chain(["UserPromptSubmit", "PermissionRequest", "Stop"])
            .chain(client.extra_hook_events().iter().copied())
            .collect();
        args.extend(client.hook_args(&events, &command)?);
        Ok(())
    }
    fn append_log(&mut self, record: &impl Serialize) {
        if let Some(file) = self.log_file.as_mut() {
            let result = serde_json::to_vec(record)
                .map_err(std::io::Error::other)
                .and_then(|mut bytes| {
                    bytes.push(b'\n');
                    file.write_all(&bytes)
                });
            if let Err(error) = result {
                self.snapshot
                    .notes
                    .push(format!("Event logging stopped: {error}"));
                self.log_file = None;
            }
        }
    }
    pub fn tick(&mut self) {
        if let Some(receiver) = &self.agent_loader
            && let Ok((records, cache)) = receiver.try_recv()
        {
            self.agent_cache = cache;
            for record in &records {
                if !self.snapshot.agent_records.contains(record) {
                    self.append_log(
                        &json!({"source":"codex_transcript", "time":now(), "agent_record":record}),
                    );
                }
            }
            self.snapshot.agent_records = records;
            self.agent_loader = None;
        }
        if self.snapshot.provider.client().reads_agent_transcripts()
            && self.agent_loader.is_none()
            && self.snapshot.connected
            && self.agent_refresh.elapsed().as_secs() >= 2
        {
            let mut ids: Vec<_> = self
                .snapshot
                .timeline
                .iter()
                .map(|record| record.event.agent.clone())
                .collect();
            if let Some(id) = self
                .listener
                .as_ref()
                .and_then(|listener| listener.expected.clone())
            {
                ids.push(id);
            }
            ids.sort();
            ids.dedup();
            let (sender, receiver) = mpsc::sync_channel(1);
            let mut cache = std::mem::take(&mut self.agent_cache);
            std::thread::spawn(move || {
                let records = agent_record::load(ids, &mut cache);
                let _ = sender.send((records, cache));
            });
            self.agent_loader = Some(receiver);
            self.agent_refresh = std::time::Instant::now();
        }
        if let Ok(inventory) = self.inventory.try_recv() {
            for entry in inventory.entries {
                self.upsert(entry);
            }
            for note in inventory.notes.into_iter().take(16) {
                if !self.snapshot.notes.contains(&note) && self.snapshot.notes.len() < 32 {
                    self.snapshot.notes.push(note);
                }
            }
            self.snapshot.mappings = inventory.mappings;
            self.snapshot.inventory_pending = false;
        }
        for _ in 0..16 {
            let Some(listener) = self.listener.as_ref() else {
                break;
            };
            let mut bytes = [0u8; 32768];
            let n = match listener.receive(&mut bytes) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.snapshot.clipped += 1;
                    continue;
                }
            };
            let Ok(event) = serde_json::from_slice::<HookEvent>(&bytes[..n]) else {
                self.snapshot.clipped += 1;
                continue;
            };
            if [
                &event.session,
                &event.event,
                &event.tool,
                &event.skill,
                &event.agent,
                &event.agent_type,
                &event.call,
                &event.parent_agent,
                &event.target_agent,
                &event.notice,
            ]
            .iter()
            .any(|field| clean(field) != **field)
                || event.input.chars().count() > 2100
                || event
                    .input
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
                || event.output.chars().count() > 2100
                || event
                    .output
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
                || HookEvent::from_provider(
                    &json!({"session_id":event.session,"hook_event_name":event.event}),
                )
                .is_none()
            {
                self.snapshot.clipped += 1;
                continue;
            }
            if (event.event == "McpMessage") != event.mcp.is_some()
                || event.mcp.as_ref().is_some_and(|frame| !frame.valid())
            {
                self.snapshot.clipped += 1;
                continue;
            }
            if let Some(expected) = &listener.expected
                && event.session != *expected
            {
                self.snapshot.clipped += 1;
                continue;
            }
            if event.session.is_empty() {
                self.snapshot.clipped += 1;
                continue;
            }
            if let Some(listener) = self.listener.as_mut()
                && listener.expected.is_none()
            {
                listener.expected = Some(event.session.clone());
            }
            self.apply(event);
        }
    }
    fn upsert(&mut self, entry: Entry) {
        if let Some(previous) = self.snapshot.entries.iter_mut().find(|e| {
            e.category == entry.category && e.name == entry.name && e.agent == entry.agent
        }) {
            if (entry.evidence != Evidence::Configured || previous.evidence == Evidence::Configured)
                && !(entry.evidence == Evidence::Attempted
                    && matches!(previous.evidence, Evidence::Observed | Evidence::Failed))
            {
                *previous = entry;
            }
        } else if self.snapshot.entries.len() < ENTRIES {
            self.snapshot.entries.push(entry);
        } else {
            self.snapshot.clipped += 1;
            if matches!(
                entry.evidence,
                Evidence::Observed | Evidence::Attempted | Evidence::Failed
            ) && let Some(index) = self
                .snapshot
                .entries
                .iter()
                .position(|e| matches!(e.evidence, Evidence::Configured | Evidence::Unknown))
            {
                self.snapshot.entries.remove(index);
                self.snapshot.entries.push(entry);
            }
        }
    }
    /// Rollup changes into a state that wants the user, oldest first.
    pub fn take_alerts(&mut self) -> Vec<Rollup> {
        std::mem::take(&mut self.alerts)
    }
    /// The user is looking at the agent: unseen results become idle.
    pub fn mark_seen(&mut self) {
        if self.snapshot.attention.mark_seen() {
            self.last_rollup = self.snapshot.attention.rollup().state;
        }
    }
    fn apply(&mut self, event: HookEvent) {
        self.snapshot.connected = true;
        self.snapshot.attention.apply(&event, now());
        let rollup = self.snapshot.attention.rollup();
        if rollup.state != self.last_rollup
            && matches!(rollup.state, AgentState::Blocked | AgentState::Done)
            && self.alerts.len() < 8
        {
            self.alerts.push(rollup.clone());
        }
        self.last_rollup = rollup.state;
        let record = TimelineEvent {
            sequence: self
                .snapshot
                .timeline
                .back()
                .map_or(1, |record| record.sequence + 1),
            time: now(),
            provider: self.snapshot.provider.program().into(),
            event: event.clone(),
        };
        self.append_log(&record);
        if let Some(frame) = &event.mcp {
            if self.snapshot.mcp_messages.len() == HISTORY {
                self.snapshot.mcp_messages.pop_front();
                self.snapshot.clipped += 1;
            }
            self.snapshot.mcp_messages.push_back(mcp::Message {
                time: record.time,
                sequence: record.sequence,
                agent: event.agent.clone(),
                frame: frame.clone(),
            });
        }
        if self.snapshot.timeline.len() == HISTORY {
            self.snapshot.timeline.pop_front();
        }
        self.snapshot.timeline.push_back(record);
        if !event.tool.is_empty()
            && matches!(
                event.event.as_str(),
                "PreToolUse" | "PostToolUse" | "PostToolUseFailure"
            )
        {
            if let Some(call) = self
                .snapshot
                .communications
                .iter_mut()
                .rev()
                .find(|call| call.matches(&event))
            {
                call.update(&event);
            } else {
                let mut categories = vec![Category::Activity];
                if mcp::hook_mapping(&event.tool, &event.input).is_some() {
                    categories.push(Category::Mcp);
                }
                if !event.skill.is_empty() {
                    categories.push(Category::Skills);
                }
                if matches!(
                    event.tool.as_str(),
                    "Agent"
                        | "Task"
                        | "spawn_agent"
                        | "send_input"
                        | "wait_agent"
                        | "send_message"
                        | "followup_task"
                ) {
                    categories.push(Category::Agents);
                }
                for mapping in self
                    .snapshot
                    .mappings
                    .iter()
                    .filter(|m| m.tool == event.tool)
                {
                    categories.push(if mapping.kind == "rag" {
                        Category::Knowledge
                    } else {
                        Category::Agents
                    });
                }
                let mut call = Communication::new(&event, categories);
                call.update(&event);
                if self.snapshot.communications.len() == HISTORY {
                    self.snapshot.communications.pop_front();
                    self.snapshot.clipped += 1;
                }
                self.snapshot.communications.push_back(call);
            }
        }
        let evidence = match event.event.as_str() {
            "PreToolUse" => Evidence::Attempted,
            "PostToolUseFailure" => Evidence::Failed,
            _ => Evidence::Observed,
        };
        let detail = match event.event.as_str() {
            "PreToolUse" => "Requested; execution not confirmed",
            "PostToolUse" => "Completion hook observed; communication preview available",
            "PostToolUseFailure" => "Failure hook observed",
            "SubagentStart" => "Native subagent started; not proof of A2A protocol",
            "SubagentStop" => "Native subagent stopped",
            "PreCompact" | "PostCompact" => "Context changed; current skill residency is unknown",
            "InstructionsLoaded" => "Instruction load observed; not a skill activation event",
            _ => "Provider lifecycle event observed",
        };
        let entry = Entry {
            category: Category::Activity,
            name: if event.tool.is_empty() {
                event.event.clone()
            } else {
                format!("{} · {}", event.event, event.tool)
            },
            evidence,
            detail: format!("{detail}; call={}", event.call),
            source: format!("{} hook {}", self.snapshot.provider.program(), event.event),
            time: now(),
            agent: event.agent.clone(),
        };
        if self.snapshot.activity.len() == HISTORY {
            self.snapshot.activity.pop_front();
            self.snapshot.clipped += 1;
        }
        self.snapshot.activity.push_back(entry.clone());
        if event.tool.starts_with("mcp__") {
            self.upsert(Entry {
                category: Category::Mcp,
                name: event.tool.clone(),
                ..entry.clone()
            });
        }
        if !event.skill.is_empty() {
            self.upsert(Entry {
                category: Category::Skills,
                name: event.skill.clone(),
                detail: format!("{detail}; current context residency unknown"),
                ..entry.clone()
            });
        }
        if event.event.starts_with("Subagent") {
            self.upsert(Entry {
                category: Category::Agents,
                name: format!("{} ({})", event.agent, event.agent_type),
                ..entry.clone()
            });
        }
        // Only explicit mappings classify remote tools as retrieval or A2A.
        let mappings = self
            .snapshot
            .mappings
            .iter()
            .filter(|m| m.tool == event.tool)
            .cloned()
            .collect::<Vec<_>>();
        for mapping in mappings {
            self.upsert(Entry {
                category: if mapping.kind == "rag" {
                    Category::Knowledge
                } else {
                    Category::Agents
                },
                name: mapping.name,
                detail: format!(
                    "{detail}; explicitly mapped {} tool {}",
                    mapping.kind, event.tool
                ),
                ..entry.clone()
            });
        }
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::Provider;
    pub fn observer() -> Observation {
        let (_sender, inventory) = mpsc::sync_channel(1);
        Observation {
            snapshot: Snapshot {
                entries: Vec::new(),
                activity: VecDeque::new(),
                communications: VecDeque::new(),
                timeline: VecDeque::new(),
                mcp_messages: VecDeque::new(),
                agent_records: Vec::new(),
                log_path: None,
                notes: Vec::new(),
                connected: false,
                clipped: 0,
                inventory_pending: false,
                mappings: Vec::new(),
                provider: Provider::Codex,
                version: "codex-cli 0.165.0".into(),
                hooks_enabled: false,
                attention: Default::default(),
            },
            agent_loader: None,
            agent_cache: Default::default(),
            agent_refresh: std::time::Instant::now(),
            log_file: None,
            log_root: None,
            listener: None,
            inventory,
            cancel: Arc::new(AtomicBool::new(false)),
            alerts: Vec::new(),
            last_rollup: AgentState::Unknown,
        }
    }
    pub fn event(name: &str, tool: &str) -> HookEvent {
        HookEvent::from_provider(&json!({"session_id":"session-a","hook_event_name":name,"tool_name":tool,"tool_use_id":"call-1","tool_input":{"skill":"rust-review","secret":"secret-arguments"},"tool_response":{"secret":"secret-results"}})).unwrap()
    }
    #[test]
    fn hooks_redact_structured_secrets_and_cannot_emit_decisions() {
        let bytes = serde_json::to_string(&event("PostToolUse", "Skill")).unwrap();
        assert!(bytes.contains("rust-review"));
        for secret in [
            "secret-arguments",
            "secret-results",
            "tool_input",
            "tool_response",
            "decision",
            "permission_mode",
        ] {
            assert!(!bytes.contains(secret));
        }
        assert!(
            HookEvent::from_provider(&json!({"session_id":"a","hook_event_name":"Unrecognized"}))
                .is_none()
        );
    }
    #[test]
    fn attention_alerts_fire_once_per_transition_and_never_keep_message_text() {
        let mut observer = observer();
        let notice = HookEvent::from_provider(&json!({"session_id":"session-a","hook_event_name":"Notification","notification_type":"permission_prompt","message":"secret-message"})).unwrap();
        assert_eq!(notice.notice, "permission_prompt");
        assert!(
            !serde_json::to_string(&notice)
                .unwrap()
                .contains("secret-message")
        );
        let prompt = HookEvent::from_provider(&json!({"session_id":"session-a","hook_event_name":"UserPromptSubmit","prompt":"secret-prompt"})).unwrap();
        assert!(
            !serde_json::to_string(&prompt)
                .unwrap()
                .contains("secret-prompt")
        );
        observer.apply(prompt);
        observer.apply(event("PermissionRequest", "Bash"));
        observer.apply(notice);
        let alerts = observer.take_alerts();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].state, AgentState::Blocked);
        observer.apply(event("PostToolUse", "Bash"));
        observer.apply(event("Stop", ""));
        assert_eq!(observer.take_alerts()[0].state, AgentState::Done);
        observer.mark_seen();
        assert_eq!(observer.snapshot.attention.rollup().state, AgentState::Idle);
        assert!(observer.take_alerts().is_empty());
    }
    #[test]
    fn communications_pair_calls_keep_errors_and_do_not_merge_missing_ids() {
        let mut observer = observer();
        let make = |event: &str, call: &str, agent: &str| {
            HookEvent::from_provider(&json!({"session_id":"session-a","hook_event_name":event,"tool_name":"Bash","tool_use_id":call,"agent_id":agent,"tool_input":{"command":"curl https://example.test"},"tool_response":{"stdout":"HTTP 200","token":"hidden"}})).unwrap()
        };
        observer.apply(make("PreToolUse", "1", "main"));
        assert_eq!(observer.snapshot.communications[0].status, "ongoing");
        observer.apply(make("PostToolUse", "1", "main"));
        assert_eq!(observer.snapshot.communications.len(), 1);
        assert_eq!(observer.snapshot.communications[0].status, "completed");
        assert!(observer.snapshot.communications[0].input.contains("curl"));
        assert!(
            observer.snapshot.communications[0]
                .output
                .contains("HTTP 200")
        );
        assert!(
            !observer.snapshot.communications[0]
                .output
                .contains("hidden")
        );
        observer.apply(make("PostToolUseFailure", "1", "child"));
        assert_eq!(observer.snapshot.communications[1].status, "error");
        observer.apply(make("PreToolUse", "", "main"));
        observer.apply(make("PostToolUse", "", "main"));
        assert_eq!(observer.snapshot.communications.len(), 4);
        assert_eq!(observer.snapshot.timeline.len(), 5);
    }

    #[test]
    fn entity_graph_groups_agents_and_servers_and_uses_only_explicit_edges() {
        let mut observer = observer();
        let call = |source: &str, target: &str, id: &str| {
            HookEvent::from_provider(&json!({"session_id":"session-a","hook_event_name":"PostToolUse","tool_name":"spawn_agent","agent_id":source,"tool_use_id":id,"tool_input":{"prompt":"Review the code"},"tool_response":{"agent_id":target,"result":"review complete"}})).unwrap()
        };
        observer.apply(call("main", "child", "1"));
        observer.apply(call("child", "grandchild", "2"));
        observer.apply(call("grandchild", "main", "3"));
        let mut orphan = event("SubagentStart", "");
        orphan.agent = "orphan".into();
        observer.apply(orphan);
        let entities = observer.snapshot.entities(Category::Agents);
        assert_eq!(entities.len(), 4);
        let main = entities
            .iter()
            .find(|entity| entity.key == "agent:main")
            .unwrap();
        assert_eq!(main.children, ["agent:child"]);
        assert!(!main.children.contains(&"agent:orphan".into()));
        let child = entities
            .iter()
            .find(|entity| entity.key == "agent:child")
            .unwrap();
        assert_eq!(child.children, ["agent:grandchild"]);
        assert_eq!(child.calls.len(), 2); // incoming request and outgoing delegation
        observer.snapshot.agent_records = vec![
            AgentRecord {
                id: "root-id".into(),
                name: "main".into(),
                ..AgentRecord::default()
            },
            AgentRecord {
                id: "child".into(),
                name: "/root/reviewer".into(),
                parent: "root-id".into(),
                assignment: "Exact task".into(),
                ..AgentRecord::default()
            },
        ];
        let native = HookEvent::from_provider(&json!({"session_id":"session-a","hook_event_name":"PostToolUse","tool_name":"collaborationspawn_agent","agent_id":"main","tool_use_id":"4","tool_input":{"message":"task"},"tool_response":"{\"task_name\":\"/root/reviewer\"}"})).unwrap();
        observer.apply(native);
        let enriched = observer.snapshot.entities(Category::Agents);
        assert_eq!(enriched.len(), 4);
        let child = enriched
            .iter()
            .find(|entity| entity.key == "agent:child")
            .unwrap();
        assert_eq!(child.name, "/root/reviewer");
        assert_eq!(child.assignment, "Exact task");
        assert_eq!(child.calls.len(), 3);
        observer.apply(event("PostToolUse", "mcp__docs__search"));
        observer.apply(event("PostToolUse", "mcp__docs__read"));
        let servers = observer.snapshot.entities(Category::Mcp);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "docs");
        assert_eq!(servers[0].calls.len(), 2);
    }

    #[test]
    fn short_collaboration_target_and_native_uuid_share_one_agent_history() {
        let mut observer = observer();
        observer.snapshot.agent_records = vec![
            AgentRecord {
                id: "root-id".into(),
                name: "main".into(),
                ..AgentRecord::default()
            },
            AgentRecord {
                id: "child-id".into(),
                name: "/root/mcp_connection_test".into(),
                parent: "root-id".into(),
                ..AgentRecord::default()
            },
        ];
        let make = |tool: &str, agent: &str, target: &str, id: &str| {
            HookEvent::from_provider(&json!({"session_id":"s","hook_event_name":"PostToolUse","tool_name":tool,"agent_id":agent,"tool_use_id":id,"tool_input":{"target":target},"tool_response":{"task_name":target}})).unwrap()
        };
        observer.apply(make(
            "collaborationspawn_agent",
            "main",
            "/root/mcp_connection_test",
            "spawn",
        ));
        observer.apply(make(
            "collaborationsend_message",
            "main",
            "mcp_connection_test",
            "send",
        ));
        observer.apply(make(
            "mcp__codex_worktrees__list_worktrees",
            "child-id",
            "",
            "child-mcp",
        ));
        observer.apply(make(
            "mcp__codex_worktrees__list_worktrees",
            "main",
            "",
            "main-mcp",
        ));
        let entities = observer.snapshot.entities(Category::Agents);
        assert_eq!(entities.len(), 2);
        let child = entities
            .iter()
            .find(|entity| entity.key == "agent:child-id")
            .unwrap();
        assert_eq!(child.name, "/root/mcp_connection_test");
        assert_eq!(child.calls.len(), 3);
        let main = entities
            .iter()
            .find(|entity| entity.key == "agent:main")
            .unwrap();
        assert_eq!(main.children, ["agent:child-id"]);
        assert_eq!(
            observer.snapshot.canonical_agent("mcp_connection_test"),
            "child-id"
        );
        assert_eq!(
            observer
                .snapshot
                .canonical_agent("/root/mcp_connection_test"),
            "child-id"
        );
        assert_eq!(observer.snapshot.canonical_agent("child-id"), "child-id");
    }

    #[test]
    fn ambiguous_short_agent_names_are_not_merged() {
        let mut observer = observer();
        observer.snapshot.agent_records = vec![
            AgentRecord {
                id: "a".into(),
                name: "/root/review".into(),
                ..AgentRecord::default()
            },
            AgentRecord {
                id: "b".into(),
                name: "/root/nested/review".into(),
                ..AgentRecord::default()
            },
        ];
        assert_eq!(observer.snapshot.canonical_agent("review"), "review");
        assert_eq!(observer.snapshot.canonical_agent("/root/review"), "a");
        assert_eq!(
            observer.snapshot.canonical_agent("/root/nested/review"),
            "b"
        );
        assert_eq!(observer.snapshot.canonical_agent("unknown"), "unknown");
    }

    #[test]
    fn event_log_is_private_jsonl_and_contains_sanitized_payloads() {
        use std::os::unix::fs::MetadataExt;
        let root = std::env::temp_dir().join(format!("fleetui-event-log-{}", new_id().unwrap()));
        fs::create_dir(&root).unwrap();
        let mut observer = observer();
        observer.log_root = Some(root.clone());
        observer.enable(Some("session-a".into())).unwrap();
        observer.apply(event("PostToolUse", "Skill"));
        let path = observer.snapshot.log_path.as_ref().unwrap();
        assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o600);
        let log = fs::read_to_string(path).unwrap();
        let record: Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(record["event"]["event"], "PostToolUse");
        assert!(log.contains("rust-review"));
        assert!(!log.contains("secret-results"));
        drop(observer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn usage_requires_events_and_rag_or_a2a_requires_explicit_mapping() {
        let mut observer = observer();
        observer.apply(event("PreToolUse", "mcp__docs__search"));
        assert_eq!(
            observer.snapshot.rows(Category::Mcp)[0].evidence,
            Evidence::Attempted
        );
        assert!(observer.snapshot.rows(Category::Knowledge).is_empty());
        observer.snapshot.mappings.push(Mapping {
            resource_type: String::new(),
            name: "Docs".into(),
            tool: "mcp__docs__search".into(),
            kind: "rag".into(),
        });
        observer.apply(event("PostToolUse", "mcp__docs__search"));
        assert_eq!(
            observer.snapshot.rows(Category::Knowledge)[0].evidence,
            Evidence::Observed
        );
        observer.apply(event("PostToolUse", "Skill"));
        assert!(
            observer.snapshot.rows(Category::Skills)[0]
                .detail
                .contains("residency unknown")
        );
        observer.apply(event("PostCompact", ""));
        assert!(
            observer.snapshot.rows(Category::Skills)[0]
                .detail
                .contains("residency unknown")
        );
        let mut child = event("SubagentStart", "");
        child.agent = "child-1".into();
        observer.apply(child);
        assert!(
            observer.snapshot.rows(Category::Agents)[0]
                .detail
                .contains("not proof of A2A")
        );
        observer.apply(event("PreToolUse", "mcp__docs__search"));
        assert_eq!(
            observer.snapshot.rows(Category::Mcp)[0].evidence,
            Evidence::Observed
        );
        observer.apply(event("PostToolUseFailure", "mcp__docs__search"));
        assert_eq!(
            observer.snapshot.rows(Category::Mcp)[0].evidence,
            Evidence::Failed
        );
    }
    #[test]
    fn datagrams_are_bound_to_session_and_private_listener_is_removed() {
        let mut observer = observer();
        observer.enable(Some("session-a".into())).unwrap();
        let path = observer.socket_path().unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let socket = UnixDatagram::unbound().unwrap();
        let mut foreign = event("SessionStart", "");
        foreign.session = "different-session".into();
        socket
            .send_to(&serde_json::to_vec(&foreign).unwrap(), &path)
            .unwrap();
        observer.tick();
        assert!(!observer.snapshot.connected);
        assert_eq!(observer.snapshot.clipped, 1);
        socket
            .send_to(
                &serde_json::to_vec(&event("SessionStart", "")).unwrap(),
                &path,
            )
            .unwrap();
        observer.tick();
        assert!(observer.snapshot.connected);
        drop(observer);
        assert!(!path.parent().unwrap().exists());
    }
    #[test]
    fn collector_routes_wire_messages_to_mcp_and_calling_agent_without_fake_tool_calls() {
        let mut observer = observer();
        observer.enable(Some("session-a".into())).unwrap();
        let path = observer.socket_path().unwrap();
        let mut wire = event("SessionStart", "");
        wire.event = "McpMessage".into();
        wire.input.clear();
        wire.output.clear();
        wire.mcp = mcp::Frame::from_capture(
            &json!({"server":"docs","channel":"p1","direction":"client_to_server","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search"}}}),
        );
        let socket = UnixDatagram::unbound().unwrap();
        socket
            .send_to(&serde_json::to_vec(&wire).unwrap(), path)
            .unwrap();
        observer.tick();
        assert_eq!(observer.snapshot.mcp_messages.len(), 1);
        assert!(observer.snapshot.communications.is_empty());
        let servers = observer.snapshot.entities(Category::Mcp);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "docs");
        assert_eq!(servers[0].mcp_messages, [0]);
        assert_eq!(
            observer.snapshot.entities(Category::Agents)[0].mcp_messages,
            [0]
        );
        assert!(
            observer.snapshot.timeline[0]
                .summary()
                .contains("tools/call")
        );
    }

    #[test]
    fn bounded_history_and_unknown_versions_do_not_claim_complete_coverage() {
        let mut catalog = observer();
        for n in 0..ENTRIES {
            catalog.upsert(Entry {
                category: Category::Skills,
                name: format!("skill-{n}"),
                evidence: Evidence::Configured,
                detail: "Local file only".into(),
                source: "fixture".into(),
                time: now(),
                agent: "main".into(),
            });
        }
        catalog.apply(event("PostToolUse", "mcp__actual__call"));
        assert_eq!(catalog.snapshot.entries.len(), ENTRIES);
        assert_eq!(
            catalog.snapshot.rows(Category::Mcp)[0].evidence,
            Evidence::Observed
        );
        let mut observer = observer();
        for n in 0..700 {
            observer.apply(event("PostToolUse", &format!("mcp__test__tool{n}")));
        }
        assert_eq!(observer.snapshot.activity.len(), HISTORY);
        assert_eq!(observer.snapshot.entries.len(), ENTRIES);
        assert!(observer.snapshot.clipped > 0);
        // Hooks are injected whatever the CLI version is.
        observer.snapshot.version = "codex-cli 9.9.9".into();
        observer.enable(None).unwrap();
        let mut args = Vec::new();
        observer.configure(&mut args).unwrap();
        assert!(args.iter().any(|a| a.starts_with("hooks.PostToolUse=")));
    }
    #[test]
    fn provider_hook_arguments_are_literal_and_never_bypass_policy() {
        let mut observer = observer();
        observer.enable(None).unwrap();
        let mut args = Vec::new();
        observer.configure(&mut args).unwrap();
        assert!(args.iter().any(|a| a.starts_with("hooks.PostToolUse=")));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("bypass") || a.contains("features.hooks"))
        );
        observer.snapshot.provider = Provider::Claude;
        args.clear();
        observer.configure(&mut args).unwrap();
        assert_eq!(args[0], "--settings");
        let settings: Value = serde_json::from_str(&args[1]).unwrap();
        assert!(settings.pointer("/hooks/SubagentStart").is_some());
        assert!(settings.get("disableAllHooks").is_none());
    }
}
