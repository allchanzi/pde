//! Anthropic Claude Code CLI.
use super::{Client, Conversation, McpServer, Provider};
use crate::{Result, contracts::config::LaunchParameters};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

pub struct Claude;

/// Claude tools behind each custom-mode capability.
fn tools(capability: &str, cwd: &Path) -> Vec<String> {
    match capability {
        "files" => vec!["Edit".into(), "Write".into(), "NotebookEdit".into()],
        "bash" => vec!["Bash".into()],
        "network" => vec!["WebFetch".into(), "WebSearch".into()],
        // shortcut: only servers declared in Claude's JSON configs; plugin and
        // claude.ai servers still ask. Upgrade if Claude gets an all-MCP rule.
        "mcp" => Claude
            .mcp_servers(cwd, &AtomicBool::new(false))
            .0
            .into_iter()
            .map(|s| format!("mcp__{}", s.name))
            .collect(),
        _ => Vec::new(),
    }
}

impl Client for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn name(&self) -> &'static str {
        "Claude Code"
    }
    fn short_name(&self) -> &'static str {
        "Claude"
    }
    fn settings_note(&self) -> Option<&'static str> {
        Some("Claude does not sandbox its tools; MCP allow covers servers in its JSON configs.")
    }
    fn argv(&self, launch: &LaunchParameters, id: &str) -> Vec<OsString> {
        let mode = if launch.setting("mode") == "auto" {
            "auto"
        } else {
            "manual"
        };
        let mut args: Vec<OsString> = vec!["--permission-mode".into(), mode.into()];
        for folder in &launch.folders {
            args.extend(["--add-dir".into(), folder.into()]);
        }
        let list = |policy| -> Vec<String> {
            super::custom(launch, policy)
                .flat_map(|c| tools(c, &launch.cwd))
                .collect()
        };
        let allowed = list("allow");
        if !allowed.is_empty() {
            args.extend(["--allowedTools".into(), allowed.join(",").into()]);
        }
        let denied = list("deny");
        if !denied.is_empty() {
            args.extend(["--disallowedTools".into(), denied.join(",").into()]);
        }
        // Denied MCP also loads no server, including plugin and claude.ai ones.
        if super::custom(launch, "deny").any(|c| c == "mcp") {
            args.push("--strict-mcp-config".into());
        }
        if let Some(model) = &launch.model {
            args.extend(["--model".into(), model.into()]);
        }
        match &launch.resume {
            Some(resume) => args.extend(["--resume".into(), resume.into()]),
            None => args.extend(["--session-id".into(), id.into()]),
        }
        if let Some(prompt) = &launch.prompt {
            args.extend(["--".into(), prompt.into()]);
        }
        args
    }
    fn session_id_is_conversation(&self) -> bool {
        true
    }
    fn before_resume(&self, conversation: &str) -> Result<()> {
        release_background(conversation)
    }
    fn extra_hook_events(&self) -> &'static [&'static str] {
        &[
            "PostToolUseFailure",
            "InstructionsLoaded",
            "Notification",
            "PermissionDenied",
            "StopFailure",
        ]
    }
    fn hook_args(&self, events: &[&str], command: &str) -> Result<Vec<String>> {
        let hooks: serde_json::Map<String, Value> = events
            .iter()
            .map(|event| {
                (
                    (*event).to_owned(),
                    json!([{"hooks":[{"type":"command","command":command,"timeout":2}]}]),
                )
            })
            .collect();
        Ok(vec![
            "--settings".into(),
            json!({ "hooks": hooks }).to_string(),
        ])
    }
    fn waiting_for_hooks(&self) -> &'static str {
        "UNKNOWN: waiting for hooks; policy/trust may disable hooks"
    }
    fn home(&self) -> Option<PathBuf> {
        super::env_dir("CLAUDE_CONFIG_DIR").or_else(|| super::home_dir(".claude"))
    }
    fn skill_roots(&self, cwd: &Path) -> Vec<PathBuf> {
        let mut roots: Vec<_> = self.home().map(|h| h.join("skills")).into_iter().collect();
        roots.extend(cwd.ancestors().take(32).map(|a| a.join(".claude/skills")));
        roots
    }
    fn mcp_servers(&self, cwd: &Path, _cancel: &AtomicBool) -> (Vec<McpServer>, Vec<String>) {
        // Documented configuration only; do not health-check/spawn extra MCP clients.
        let mut configs = vec![cwd.join(".mcp.json")];
        configs.extend(super::home_dir(".claude.json"));
        configs.extend(self.home().map(|home| home.join(".mcp.json")));
        let (mut servers, mut notes) = (Vec::new(), Vec::new());
        for path in configs {
            if !path.exists() {
                continue;
            }
            let Some(value) = super::json_file(&path) else {
                notes.push(format!(
                    "Unreadable or invalid MCP configuration: {}",
                    path.display()
                ));
                continue;
            };
            let project = value
                .get("projects")
                .and_then(|p| p.get(cwd.to_string_lossy().as_ref()))
                .and_then(|p| p.get("mcpServers"));
            for found in [value.get("mcpServers"), project].into_iter().flatten() {
                if let Some(found) = found.as_object() {
                    servers.extend(found.keys().take(256).map(|name| {
                        McpServer {
                        name: name.clone(),
                        source: path.display().to_string(),
                        detail:
                            "Declared server; approval, connection and effective enablement unknown"
                                .into(),
                    }
                    }));
                }
            }
        }
        (servers, notes)
    }
    fn jobs(&self) -> &'static dyn super::JobClient {
        &Claude
    }
    fn conversations(&self, home: &Path, limit: usize) -> Vec<Conversation> {
        super::newest(
            super::transcripts(&home.join("projects"), 1),
            limit,
            conversation,
        )
    }
}

fn conversation(path: &Path) -> Option<Conversation> {
    let id = path.file_stem()?.to_string_lossy().into_owned();
    let (mut cwd, mut custom, mut ai, mut first) = (None, None, None, None);
    for line in super::lines(path)? {
        let tagged = |kind: &str| line.contains(&format!("\"type\":\"{kind}\""));
        if tagged("custom-title") || tagged("ai-title") {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(text) = value["customTitle"].as_str() {
                custom = super::title(text);
            }
            if let Some(text) = value["aiTitle"].as_str() {
                ai = super::title(text);
            }
        } else if (cwd.is_none() || first.is_none()) && line.contains("\"cwd\"") {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if cwd.is_none() {
                if value["entrypoint"]
                    .as_str()
                    .is_some_and(|e| e.starts_with("sdk"))
                {
                    return None;
                }
                cwd = value["cwd"].as_str().map(PathBuf::from);
            }
            if first.is_none()
                && value["type"] == "user"
                && value["isMeta"] != true
                && value["isSidechain"] != true
            {
                first = match &value["message"]["content"] {
                    Value::String(text) => super::prompt(text),
                    Value::Array(parts) => parts
                        .iter()
                        .filter(|p| p["type"] == "text")
                        .find_map(|p| super::prompt(p["text"].as_str()?)),
                    _ => None,
                };
            }
        }
    }
    // A transcript without a typed prompt is an opened-and-closed session.
    first.as_ref()?;
    Some(Conversation {
        provider: Provider::Claude,
        id,
        cwd: cwd?,
        updated: 0,
        title: custom.or(ai).or(first),
    })
}

/// Claude refuses `--resume` while a background session (`claude --bg`) still
/// holds the conversation. Stop an idle holder so the resume opens it here; a
/// busy one keeps working and the user is told how to reach it instead.
fn release_background(conversation: &str) -> Result<()> {
    use std::process::{Command, Stdio};
    let Ok(out) = Command::new("claude")
        .args(["agents", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Ok(());
    };
    match background_holder(&out.stdout, conversation) {
        Some((id, true)) => Err(format!(
            "Conversation is busy in background session {id}; wait or run `claude attach {id}`."
        )
        .into()),
        Some((id, false)) => {
            Command::new("claude")
                .args(["stop", &id])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            Ok(())
        }
        None => Ok(()),
    }
}

/// Short id and busy flag of the background session holding `conversation`.
fn background_holder(json: &[u8], conversation: &str) -> Option<(String, bool)> {
    let sessions: Vec<Value> = serde_json::from_slice(json).ok()?;
    sessions.iter().find_map(|s| {
        let held = s["kind"] == "background"
            && (s["sessionId"] == conversation || s["id"] == conversation);
        held.then(|| Some((s["id"].as_str()?.to_owned(), s["status"] == "busy")))?
    })
}

#[cfg(test)]
mod background_tests {
    use super::background_holder;

    #[test]
    fn finds_the_background_holder_and_whether_it_is_busy() {
        let json = br#"[
            {"id":"aa","kind":"background","sessionId":"aa-1","status":"idle"},
            {"kind":"interactive","sessionId":"bb-1","status":"busy"},
            {"id":"cc","kind":"background","sessionId":"cc-1","status":"busy"}
        ]"#;
        assert_eq!(background_holder(json, "aa-1"), Some(("aa".into(), false)));
        assert_eq!(background_holder(json, "cc"), Some(("cc".into(), true)));
        assert_eq!(background_holder(json, "bb-1"), None);
        assert_eq!(background_holder(b"not json", "aa-1"), None);
    }
}
