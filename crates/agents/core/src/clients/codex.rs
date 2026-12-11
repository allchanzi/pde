//! OpenAI Codex CLI.
use super::{Client, Conversation, McpServer, Provider};
use crate::{Result, contracts::config::LaunchParameters};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub struct Codex;

impl Client for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn name(&self) -> &'static str {
        "Codex"
    }
    fn short_name(&self) -> &'static str {
        "Codex"
    }
    fn settings_note(&self) -> Option<&'static str> {
        Some("Codex runs Bash and MCP inside its sandbox: they follow File edits and Network.")
    }
    fn argv(&self, launch: &LaunchParameters, _id: &str) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["--no-daemon".into()];
        let allowed: Vec<_> = super::custom(launch, "allow").collect();
        match launch.setting("mode") {
            "auto" => args.push("--approve-for-me".into()),
            "custom" => {
                let sandbox = if allowed.contains(&"files") {
                    "workspace-write"
                } else {
                    "read-only"
                };
                // Escalation prompts only when something is set to ask.
                let approval = if super::custom(launch, "ask").next().is_some() {
                    "on-request"
                } else {
                    "never"
                };
                args.extend([
                    "--sandbox".into(),
                    sandbox.into(),
                    "--ask-for-approval".into(),
                    approval.into(),
                ]);
                if allowed.contains(&"network") {
                    args.extend([
                        "--search".into(),
                        "-c".into(),
                        "sandbox_workspace_write.network_access=true".into(),
                    ]);
                }
            }
            _ => args.extend([
                "--sandbox".into(),
                "read-only".into(),
                "--ask-for-approval".into(),
                "on-request".into(),
            ]),
        }
        for folder in &launch.folders {
            args.extend(["--add-dir".into(), folder.into()]);
        }
        if let Some(model) = &launch.model {
            args.extend(["--model".into(), model.into()]);
        }
        if let Some(resume) = &launch.resume {
            args.extend(["resume".into(), resume.into()]);
        }
        if let Some(prompt) = &launch.prompt {
            args.extend(["--".into(), prompt.into()]);
        }
        args
    }
    fn extra_hook_events(&self) -> &'static [&'static str] {
        &["Interrupt"]
    }
    fn hook_args(&self, events: &[&str], command: &str) -> Result<Vec<String>> {
        let command = serde_json::to_string(command)?;
        // CLI override values are TOML, not JSON. Keep strings serialized/escaped.
        Ok(events
            .iter()
            .flat_map(|event| {
                [
                    "-c".to_owned(),
                    format!(
                        "hooks.{event}=[{{hooks=[{{type=\"command\",command={command},timeout=2}}]}}]"
                    ),
                ]
            })
            .collect())
    }
    fn waiting_for_hooks(&self) -> &'static str {
        "UNKNOWN: waiting for hooks; review /hooks in Codex"
    }
    fn reads_agent_transcripts(&self) -> bool {
        true
    }
    fn home(&self) -> Option<PathBuf> {
        super::env_dir("CODEX_HOME").or_else(|| super::home_dir(".codex"))
    }
    fn skill_roots(&self, cwd: &Path) -> Vec<PathBuf> {
        let mut roots: Vec<_> = self.home().map(|h| h.join("skills")).into_iter().collect();
        roots.extend(super::home_dir(".agents/skills"));
        roots.extend(cwd.ancestors().take(32).map(|a| a.join(".agents/skills")));
        roots
    }
    fn mcp_servers(&self, cwd: &Path, cancel: &AtomicBool) -> (Vec<McpServer>, Vec<String>) {
        let value = match mcp_list(cwd, cancel) {
            Ok(value) => value,
            Err(error) => return (Vec::new(), vec![error]),
        };
        let Some(servers) = value.as_array() else {
            return (
                Vec::new(),
                vec!["Codex MCP inventory returned an unsupported JSON shape.".into()],
            );
        };
        let servers = servers
            .iter()
            .take(256)
            .filter_map(|server| {
                let name = server.get("name").and_then(Value::as_str)?;
                let enabled = server
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "unknown".into());
                Some(McpServer {
                    name: name.into(),
                    source: "codex mcp list --json".into(),
                    detail: format!(
                        "Configured server; enabled={enabled}; session connection and usage unknown"
                    ),
                })
            })
            .collect();
        (servers, Vec::new())
    }
    fn jobs(&self) -> &'static dyn super::JobClient {
        &Codex
    }
    fn conversations(&self, home: &Path, limit: usize) -> Vec<Conversation> {
        let names = names(&home.join("session_index.jsonl"));
        super::newest(
            super::transcripts(&home.join("sessions"), 3),
            limit,
            |path| conversation(path, &names),
        )
    }
}

/// `session_index.jsonl`: the newest name of each thread.
fn names(path: &Path) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for line in super::lines(path).into_iter().flatten() {
        if let Ok(value) = serde_json::from_str::<Value>(&line)
            && let (Some(id), Some(name)) = (value["id"].as_str(), value["thread_name"].as_str())
            && let Some(name) = super::title(name)
        {
            names.insert(id.to_owned(), name);
        }
    }
    names
}

fn conversation(path: &Path, names: &HashMap<String, String>) -> Option<Conversation> {
    let mut lines = super::lines(path)?;
    let meta: Value = serde_json::from_str(&lines.next()?).ok()?;
    let meta = &meta["payload"];
    // Sub-agent threads carry an object source; `exec` runs are not interactive.
    match &meta["source"] {
        Value::Null => {}
        Value::String(source) if source != "exec" => {}
        _ => return None,
    }
    let id = meta["id"].as_str()?.to_owned();
    let cwd = PathBuf::from(meta["cwd"].as_str()?);
    let title = match names.get(&id) {
        Some(name) => Some(name.clone()),
        None => {
            let first = lines.find_map(|line| {
                if !line.contains("\"role\":\"user\"") {
                    return None;
                }
                let value: Value = serde_json::from_str(&line).ok()?;
                value["payload"]["content"]
                    .as_array()?
                    .iter()
                    .find_map(|part| super::prompt(part["text"].as_str()?))
            });
            Some(first?)
        }
    };
    Some(Conversation {
        provider: Provider::Codex,
        id,
        cwd,
        updated: 0,
        title,
    })
}

fn mcp_list(cwd: &Path, cancel: &AtomicBool) -> std::result::Result<Value, String> {
    const LIMIT: usize = super::JSON_LIMIT;
    let mut command = Command::new("codex");
    command
        .args(["mcp", "list", "--json"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // The inventory command reads configuration only; it never starts a conversation.
    // SAFETY: pre_exec calls only async-signal-safe Linux syscalls before exec.
    let parent = std::process::id() as libc::pid_t;
    unsafe {
        command.pre_exec(move || {
            // macOS has no parent-death signal; there the cancel loop below kills the child.
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|_| "Codex MCP inventory unavailable: CLI could not start".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or("Codex inventory stdout unavailable")?;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take(LIMIT as u64 + 1).read_to_end(&mut bytes);
        let _ = sender.send(result.map(|_| bytes));
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err("Codex MCP inventory unavailable: CLI failed (check CLI configuration/access)".into());
                }
                let bytes = receiver
                    .recv_timeout(Duration::from_secs(1))
                    .map_err(|_| "Codex MCP inventory output timed out")?
                    .map_err(|_| "Codex MCP inventory output failed")?;
                if bytes.len() > LIMIT {
                    return Err("Codex MCP inventory exceeds size limit".into());
                }
                return serde_json::from_slice(&bytes)
                    .map_err(|_| "Codex MCP inventory returned invalid JSON".into());
            }
            Ok(None)
                if start.elapsed() < Duration::from_secs(5) && !cancel.load(Ordering::Relaxed) =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Codex MCP inventory cancelled or timed out".into());
            }
        }
    }
}
