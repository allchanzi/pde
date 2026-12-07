//! Codex CLI adapter for noninteractive `codex exec --json` jobs.
//!
//! Verified against `codex exec --help` of codex-cli 0.170.0: `--json` prints
//! JSONL events (`thread.started`, `item.completed` with an `agent_message`
//! item, `turn.completed`, `turn.failed`, `error`), `--output-schema` sets the
//! final response shape and `-` reads the prompt from stdin.
use super::{
    Client,
    codex::Codex,
    jobs::{JobClient, JobStream, clip},
};
use crate::contracts::workflow::{JobRequest, JobRole};
use serde_json::Value;
use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
};

/// Flags `exec --help` must list before Factory starts a job.
const REQUIRED_FLAGS: [&str; 6] = [
    "--json",
    "--output-schema",
    "--sandbox",
    "--ephemeral",
    "--skip-git-repo-check",
    "--disable",
];

/// Reviewer tools turned off. Verified live with codex-cli 0.170.0: shell,
/// code-mode exec and web search become unavailable; a reviewer needs none
/// because the frozen document and evidence are in its prompt.
const REVIEWER_DISABLED: [&str; 20] = [
    "shell_tool",
    "unified_exec",
    "code_mode_host",
    "code_mode_host_grpc",
    "apps",
    "plugins",
    "remote_plugin",
    "browser_use",
    "browser_use_external",
    "in_app_browser",
    "computer_use",
    "image_generation",
    "view_image",
    "skill_search",
    "tool_suggest",
    "multi_agent",
    "multi_agent_v2",
    "hooks",
    "sleep_tool",
    "goals",
];

/// Exec item types that are tool calls (anything the model did besides talk).
const TOOL_ITEMS: [&str; 7] = [
    "command_execution",
    "mcp_tool_call",
    "web_search",
    "file_change",
    "collab_tool_call",
    "dynamic_tool_call",
    "image_view",
];

/// Model settings copied into an isolated home, so a reviewer uses the same
/// model; only top-level scalar keys, nothing else from the user's config.
fn model_settings(config: &str) -> String {
    let mut out = String::new();
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        let key = line.split('=').next().unwrap_or("").trim();
        if matches!(key, "model" | "model_reasoning_effort" | "model_verbosity")
            && line.contains('=')
        {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Narrow `workspace-write` to the worktree and the job's own `TMPDIR`: by
/// default it also covers /tmp and whatever the user's config adds.
const IMPLEMENTER_SANDBOX: [&str; 3] = [
    "sandbox_workspace_write.exclude_slash_tmp=true",
    "sandbox_workspace_write.writable_roots=[]",
    "sandbox_workspace_write.network_access=false",
];

/// Read-only sandbox except for an implementer in its worktree; no bypass flags.
fn args(request: &JobRequest) -> Vec<String> {
    let mut args: Vec<String> = [
        "exec",
        "--json",
        "--skip-git-repo-check",
        "--color",
        "never",
        "--sandbox",
        match request.role {
            JobRole::Author | JobRole::Reviewer => "read-only",
            JobRole::Implementer => "workspace-write",
        },
    ]
    .map(String::from)
    .into();
    args.push("--cd".into());
    args.push(request.cwd.to_string_lossy().into_owned());
    args.push("--output-schema".into());
    args.push(request.schema.to_string_lossy().into_owned());
    if let Some(model) = &request.model {
        args.push("--model".into());
        args.push(model.clone());
    }
    if let Some(effort) = &request.effort {
        args.push("--config".into());
        args.push(format!("model_reasoning_effort=\"{effort}\""));
    }
    if request.role == JobRole::Implementer {
        for setting in IMPLEMENTER_SANDBOX {
            args.extend(["--config".into(), setting.into()]);
        }
    }
    if request.role == JobRole::Reviewer {
        // Authors and implementers keep their thread so it can be opened as a
        // chat afterwards; a reviewer leaves nothing behind.
        args.push("--ephemeral".into());
        // Keep project instruction files (AGENTS.md) out of reviewer context.
        args.push("--config".into());
        args.push("project_doc_max_bytes=0".into());
        args.push("--config".into());
        args.push("web_search=\"disabled\"".into());
        for feature in REVIEWER_DISABLED {
            args.push("--disable".into());
            args.push(feature.into());
        }
    }
    args.push("-".into());
    args
}

/// Build a fresh provider home: a link to the user's login and model settings only.
fn prepare_home(home: &Path, source: Option<&Path>) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    let source = source.ok_or("Cannot find your Codex home (set HOME or CODEX_HOME).")?;
    let auth = source.join("auth.json");
    if !auth.exists() {
        return Err(format!(
            "No Codex login found in {}. Run `codex login`, then retry.",
            source.display()
        ));
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home)
        .map_err(|e| format!("Cannot create the isolated Codex home: {e}"))?;
    let link = home.join("auth.json");
    let _ = std::fs::remove_file(&link);
    // A link, not a copy: the credential stays in one place and is never rewritten here.
    std::os::unix::fs::symlink(&auth, &link)
        .map_err(|e| format!("Cannot link the Codex login: {e}"))?;
    let config = std::fs::File::open(source.join("config.toml"))
        .and_then(|file| {
            let mut text = String::new();
            file.take(256 * 1024)
                .read_to_string(&mut text)
                .map(|_| text)
        })
        .unwrap_or_default();
    std::fs::write(home.join("config.toml"), model_settings(&config))
        .map_err(|e| format!("Cannot write the isolated Codex config: {e}"))
}

impl JobClient for Codex {
    fn help_args(&self) -> &'static [&'static str] {
        &["exec", "--help"]
    }
    fn required_flags(&self) -> &'static [&'static str] {
        &REQUIRED_FLAGS
    }
    fn login(&self) -> &'static str {
        "codex login"
    }
    fn review_context(&self) -> &'static str {
        "Fresh `codex exec --ephemeral` process per check; no resume or fork. \
Own CODEX_HOME per check with only the login linked and the model settings copied: no global AGENTS.md, \
skills, plugins, MCP servers, memories or history. cwd is the frozen snapshot; sandbox read-only; project \
AGENTS.md off. Tools off: shell, code exec, web search, apps, plugins, browser, computer use, images, skills, \
hooks, goals; spawn_agent and apply_patch remain listed but cannot load context or write. Any tool use or \
attempt seen in the stream or log voids the check. Input: frozen document, frozen evidence and rubric only."
    }
    fn args(&self, request: &JobRequest) -> Result<Vec<String>, String> {
        Ok(args(request))
    }
    fn upstream(&self, home: Option<&Path>) -> Option<String> {
        let home = home.map(Path::to_path_buf).or_else(|| Client::home(self))?;
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
        // A user-chosen endpoint is left alone rather than guessed.
        if config.contains("openai_base_url") || config.contains("model_provider") {
            return None;
        }
        let auth = super::json_file(&home.join("auth.json"))?;
        Some(if auth["auth_mode"] == "chatgpt" {
            "https://chatgpt.com/backend-api/codex".into()
        } else {
            "https://api.openai.com/v1".into()
        })
    }
    fn route(&self, url: &str, _command: &mut std::process::Command, args: &mut Vec<String>) {
        // Before the trailing `-` that reads the prompt; uncompressed so the body is readable JSON.
        let at = args.len().saturating_sub(1);
        args.splice(
            at..at,
            [
                "--config".into(),
                format!("openai_base_url=\"{url}\""),
                "--disable".into(),
                "enable_request_compression".into(),
            ],
        );
    }
    fn isolate(
        &self,
        home: &Path,
        source: Option<PathBuf>,
    ) -> Result<Vec<(&'static str, OsString)>, String> {
        prepare_home(home, source.as_deref())?;
        Ok(vec![("CODEX_HOME", home.into())])
    }
    fn event(&self, value: &Value, stream: &mut JobStream) {
        match value.get("type").and_then(Value::as_str) {
            Some("thread.started") => {
                stream.thread = value
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Some(event @ ("item.started" | "item.completed")) => {
                let item = value.get("item");
                let kind = item
                    .and_then(|i| i.get("type").or_else(|| i.get("item_type")))
                    .and_then(Value::as_str);
                if let Some(kind) = kind.filter(|k| TOOL_ITEMS.contains(k))
                    && let Some(item) = item
                {
                    let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                    let detail = ["command", "query", "tool", "server", "path"]
                        .iter()
                        .find_map(|key| item.get(*key).and_then(Value::as_str))
                        .unwrap_or("");
                    stream.tool(id, kind, detail);
                }
                if event != "item.completed" {
                    return;
                }
                if kind == Some("agent_message")
                    && let Some(text) = item.and_then(|i| i.get("text")).and_then(Value::as_str)
                {
                    stream.message = Some(text.to_owned());
                }
            }
            Some("turn.completed") => stream.completed = true,
            Some("turn.failed") => {
                stream.error = Some(
                    value
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("turn failed")
                        .to_owned(),
                );
            }
            Some("error") => {
                stream.error = Some(
                    value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("provider error")
                        .to_owned(),
                );
            }
            _ => {}
        }
    }
    fn log_tool_attempts(&self, log: &str) -> Vec<String> {
        log_tool_attempts(log)
    }
    fn limits(&self, args: &[String]) -> Vec<String> {
        let value = |flag: &'static str| {
            args.windows(2)
                .filter(move |w| w[0] == flag)
                .map(|w| w[1].as_str())
        };
        let configs: Vec<&str> = value("--config").collect();
        let mut out = Vec::new();
        if let Some(sandbox) = value("--sandbox").next() {
            out.push(format!(
                "Sandbox: {sandbox}{}",
                match sandbox {
                    "read-only" => " (reads anywhere, writes nothing)",
                    "workspace-write" => " (writes in its directory)",
                    _ => "",
                }
            ));
        }
        if configs.contains(&"sandbox_workspace_write.network_access=false") {
            out.push("Network: off; no extra writable roots, not even /tmp".into());
        }
        if configs.contains(&"project_doc_max_bytes=0") {
            out.push("AGENTS.md: not loaded".into());
        }
        if configs.iter().any(|c| c.starts_with("web_search=")) {
            out.push("Web search: off".into());
        }
        let disabled: Vec<&str> = value("--disable").collect();
        if !disabled.is_empty() {
            out.push(format!("Disabled: {}", disabled.join(", ")));
        }
        out.push(if args.iter().any(|a| a == "--ephemeral") {
            "Conversation: not kept".into()
        } else {
            "Conversation: kept, [o] opens it as a chat".into()
        });
        out
    }
    fn conversation(&self, value: &Value) -> Option<String> {
        (value.get("type").and_then(Value::as_str) == Some("thread.started")).then(|| {
            value
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })?
    }
    fn transcript(&self, value: &Value, full: bool) -> Vec<String> {
        let max = |n: usize| if full { usize::MAX } else { n };
        let text =
            |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        match value.get("type").and_then(Value::as_str) {
            Some("thread.started") => vec![format!("● thread {}", text(value, "thread_id"))],
            Some("item.completed") => {
                let Some(item) = value.get("item") else {
                    return Vec::new();
                };
                let kind = item
                    .get("type")
                    .or_else(|| item.get("item_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match kind {
                    "agent_message" => text(item, "text")
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| format!("▸ {}", clip(l, max(400))))
                        .collect(),
                    "reasoning" => Vec::new(),
                    "command_execution" => vec![
                        format!("⚙ $ {}", clip(&text(item, "command"), max(200))),
                        format!(
                            "  ↳ exit {} · {}",
                            item.get("exit_code").map_or("-".into(), Value::to_string),
                            clip(text(item, "aggregated_output").trim(), max(200))
                        ),
                    ],
                    other => vec![format!("⚙ {other} {}", clip(&item.to_string(), max(200)))],
                }
            }
            Some("turn.completed") => vec!["■ turn completed".into()],
            Some("turn.failed") => vec![format!(
                "■ failed: {}",
                value
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("turn failed")
            )],
            Some("error") => vec![format!("✗ {}", text(value, "message"))],
            _ => Vec::new(),
        }
    }
}

/// Tool attempts that failed before an exec item was emitted only appear in
/// the provider log, e.g. `codex_core::tools::router: error=...`.
fn log_tool_attempts(log: &str) -> Vec<String> {
    log.lines()
        .filter(|l| l.contains("tools::router"))
        .map(|l| {
            let text = l.split("tools::router:").nth(1).unwrap_or(l).trim();
            format!("attempt: {}", text.chars().take(120).collect::<String>())
        })
        .take(20)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::Provider;

    #[test]
    fn capture_follows_the_login_and_leaves_custom_endpoints_alone() {
        let home = std::env::temp_dir().join(format!(
            "fleetui-codex-home-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::create_dir(&home).unwrap();
        assert_eq!(Codex.upstream(Some(&home)), None, "no login, no capture");
        std::fs::write(home.join("auth.json"), r#"{"auth_mode":"chatgpt"}"#).unwrap();
        assert_eq!(
            Codex.upstream(Some(&home)).as_deref(),
            Some("https://chatgpt.com/backend-api/codex")
        );
        std::fs::write(home.join("auth.json"), r#"{"auth_mode":"apikey"}"#).unwrap();
        assert_eq!(
            Codex.upstream(Some(&home)).as_deref(),
            Some("https://api.openai.com/v1")
        );
        std::fs::write(home.join("config.toml"), "openai_base_url = \"http://x\"\n").unwrap();
        assert_eq!(Codex.upstream(Some(&home)), None);
        std::fs::remove_dir_all(home).unwrap();

        let mut args = args(&JobRequest::sample(Provider::Codex, JobRole::Author));
        Codex.route(
            "http://127.0.0.1:9",
            &mut std::process::Command::new("codex"),
            &mut args,
        );
        assert_eq!(
            args[args.len() - 5..],
            [
                "--config",
                "openai_base_url=\"http://127.0.0.1:9\"",
                "--disable",
                "enable_request_compression",
                "-"
            ]
        );
    }

    #[test]
    fn limits_read_back_the_sandbox_and_what_is_kept() {
        let reviewer = Codex.limits(&args(&JobRequest::sample(
            Provider::Codex,
            JobRole::Reviewer,
        )));
        for line in [
            "Sandbox: read-only (reads anywhere, writes nothing)",
            "AGENTS.md: not loaded",
            "Web search: off",
            "Conversation: not kept",
        ] {
            assert!(reviewer.iter().any(|l| l == line), "{line}: {reviewer:?}");
        }
        assert!(reviewer.iter().any(|l| l.starts_with("Disabled: ")));
        let implementer = Codex.limits(&args(&JobRequest::sample(
            Provider::Codex,
            JobRole::Implementer,
        )));
        assert!(
            implementer
                .iter()
                .any(|l| l.starts_with("Sandbox: workspace-write"))
        );
        assert!(implementer.iter().any(|l| l.starts_with("Network: off")));
        assert!(implementer.contains(&"Conversation: kept, [o] opens it as a chat".to_owned()));
    }

    #[test]
    fn reviewer_arguments_are_literal_read_only_and_exclude_project_docs() {
        let mut request = JobRequest::sample(Provider::Codex, JobRole::Reviewer);
        request.cwd = "/state/snap shot".into();
        request.model = Some("m".into());
        request.effort = Some("low".into());
        let args = args(&request);
        assert!(
            args.windows(2)
                .any(|w| w == ["--config", "model_reasoning_effort=\"low\""])
        );
        assert!(args.windows(2).any(|w| w == ["--sandbox", "read-only"]));
        assert!(args.windows(2).any(|w| w == ["--cd", "/state/snap shot"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--config", "project_doc_max_bytes=0"])
        );
        assert!(!args.iter().any(|a| a.contains("dangerously")));
        assert!(!args.iter().any(|a| a == "resume" || a == "fork"));
        assert_eq!(args.last().map(String::as_str), Some("-"));
        let author = args_for(JobRole::Author);
        assert!(!author.iter().any(|a| a == "project_doc_max_bytes=0"));
    }
    fn args_for(role: JobRole) -> Vec<String> {
        args(&JobRequest::sample(Provider::Codex, role))
    }

    #[test]
    fn tool_items_and_logged_attempts_are_recorded_once() {
        let mut parser = JobStream::default();
        parser.feed(
            &Codex,
            concat!(
                "{\"type\":\"item.started\",\"item\":{\"id\":\"c1\",\"type\":\"command_execution\",\"command\":\"cat x\"}}\n",
                "{\"type\":\"item.completed\",\"item\":{\"id\":\"c1\",\"type\":\"command_execution\",\"command\":\"cat x\"}}\n",
                "{\"type\":\"item.completed\",\"item\":{\"id\":\"w\",\"type\":\"web_search\",\"query\":\"q\"}}\n",
                "{\"type\":\"item.completed\",\"item\":{\"id\":\"r\",\"type\":\"reasoning\",\"text\":\"t\"}}\n",
            )
            .as_bytes(),
            4096,
        );
        assert_eq!(parser.tools, ["command_execution: cat x", "web_search: q"]);
        let attempts = log_tool_attempts(
            "2026 INFO other\n2026 ERROR codex_core::tools::router: error=collab spawn failed\n",
        );
        assert_eq!(attempts, ["attempt: error=collab spawn failed"]);
        assert_eq!(
            model_settings(
                "model = \"m\"\nnotify = [1]\nmodel_reasoning_effort = \"high\"\n[profiles.x]\nmodel = \"other\"\n"
            ),
            "model = \"m\"\nmodel_reasoning_effort = \"high\"\n"
        );
        let args = args_for(JobRole::Reviewer);
        assert!(args.windows(2).any(|w| w == ["--disable", "shell_tool"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--disable", "code_mode_host"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--config", "web_search=\"disabled\""])
        );
        assert!(!args_for(JobRole::Author).iter().any(|a| a == "--disable"));
        for (role, sandbox) in [
            (JobRole::Author, "read-only"),
            (JobRole::Implementer, "workspace-write"),
        ] {
            let args = args_for(role);
            assert!(args.windows(2).any(|w| w == ["--sandbox", sandbox]));
            assert_eq!(
                IMPLEMENTER_SANDBOX
                    .iter()
                    .all(|s| args.iter().any(|a| a == s)),
                role == JobRole::Implementer
            );
        }
    }
    #[test]
    fn fragmented_frames_invalid_lines_and_failures_are_parsed() {
        let stream = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"t-1\"}\n",
            "not json\n",
            "{\"type\":\"turn.started\"}\n",
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"i\",\"type\":\"reasoning\",\"text\":\"x\"}}\n",
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"i2\",\"type\":\"agent_message\",\"text\":\"{\\\"a\\\":1}\"}}\n",
            "{\"type\":\"turn.completed\",\"usage\":{}}"
        );
        let mut parser = JobStream::default();
        for chunk in stream.as_bytes().chunks(7) {
            parser.feed(&Codex, chunk, 4096);
        }
        parser.finish(&Codex);
        assert_eq!(parser.thread.as_deref(), Some("t-1"));
        assert_eq!(parser.message.as_deref(), Some("{\"a\":1}"));
        assert!(parser.completed);
        assert_eq!(parser.invalid, 1);
        let mut failed = JobStream::default();
        failed.feed(
            &Codex,
            b"{\"type\":\"turn.failed\",\"error\":{\"message\":\"quota\"}}\n",
            4096,
        );
        assert_eq!(failed.error.as_deref(), Some("quota"));
        assert!(!failed.completed);
        let mut long = JobStream::default();
        long.feed(&Codex, &[b'x'; 100], 10);
        assert!(long.oversized);
    }
}
