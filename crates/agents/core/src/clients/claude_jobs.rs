//! Claude Code adapter for noninteractive `claude --print` jobs.
//!
//! Verified live with Claude Code 2.1.332: `--json-schema` answers through a
//! `StructuredOutput` tool call and the `result` event carries the validated
//! `structured_output`. With the reviewer arguments the `init` event lists that
//! tool only, and no MCP servers, skills or slash commands.
use super::{
    claude::Claude,
    jobs::{JobClient, JobStream, clip},
};
use crate::contracts::workflow::{JobRequest, JobRole};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Claude Code reads its API address from this variable.
const BASE_URL: &str = "ANTHROPIC_BASE_URL";

/// Not pre-approved with `--allowedTools`: that would also allow reading
/// outside the working directory. Verified live: without it such reads, and an
/// implementer's writes outside its worktree or to `.git`, are denied.
const AUTHOR_TOOLS: &str = "--tools=Read,Glob,Grep";
/// No shell: Claude Code does not sandbox it, and Factory runs the verification.
const IMPLEMENTER_TOOLS: &str = "--tools=Read,Glob,Grep,Edit,Write";

impl JobClient for Claude {
    fn help_args(&self) -> &'static [&'static str] {
        &["--help"]
    }
    fn required_flags(&self) -> &'static [&'static str] {
        &[
            "--json-schema",
            "--no-session-persistence",
            "--output-format",
            "--safe-mode",
            "--strict-mcp-config",
            "--tools",
        ]
    }
    fn login(&self) -> &'static str {
        "claude auth login"
    }
    fn review_context(&self) -> &'static str {
        "Fresh `claude --print --no-session-persistence` process per check; no resume. --safe-mode \
         (documented to skip CLAUDE.md, skills, plugins, hooks and MCP servers), strict empty MCP \
         configuration, no slash commands, no built-in tools, permissions dontAsk. Your Claude home is \
         used for the login only; administrator-managed policy still applies. cwd is the frozen snapshot. \
         Any tool use other than the structured answer voids the check. Input: frozen document, frozen \
         evidence and rubric only."
    }
    fn args(&self, request: &JobRequest) -> Result<Vec<String>, String> {
        let schema = std::fs::read_to_string(&request.schema)
            .map_err(|e| format!("Cannot read {}: {e}", request.schema.display()))?;
        let mut args: Vec<String> = [
            "--print",
            "--output-format",
            "stream-json",
            "--verbose",
            "--strict-mcp-config",
            "--permission-mode",
            match request.role {
                JobRole::Author | JobRole::Reviewer => "dontAsk",
                JobRole::Implementer => "acceptEdits",
            },
        ]
        .map(String::from)
        .into();
        match request.role {
            JobRole::Author => args.push(AUTHOR_TOOLS.into()),
            JobRole::Implementer => args.push(IMPLEMENTER_TOOLS.into()),
            // Authors and implementers keep their conversation so it can be
            // opened as a chat afterwards; a reviewer leaves nothing behind.
            JobRole::Reviewer => args.extend([
                "--tools=".into(),
                "--safe-mode".into(),
                "--disable-slash-commands".into(),
                "--no-session-persistence".into(),
            ]),
        }
        for (flag, value) in [("--model", &request.model), ("--effort", &request.effort)] {
            if let Some(value) = value {
                args.extend([flag.into(), value.clone()]);
            }
        }
        args.extend(["--json-schema".into(), schema]);
        Ok(args)
    }
    /// The login may live in the system keychain, so the Claude home stays in
    /// place and `--safe-mode` keeps its customizations out.
    fn isolate(
        &self,
        _home: &Path,
        _source: Option<PathBuf>,
    ) -> Result<Vec<(&'static str, OsString)>, String> {
        Ok(Vec::new())
    }
    fn event(&self, value: &Value, stream: &mut JobStream) {
        match value["type"].as_str() {
            Some("assistant") => {
                for block in value["message"]["content"].as_array().into_iter().flatten() {
                    let name = block["name"].as_str().unwrap_or("unknown tool");
                    if block["type"] == "tool_use" && name != "StructuredOutput" {
                        let input = &block["input"];
                        let detail = ["command", "file_path", "pattern", "path", "query"]
                            .iter()
                            .find_map(|key| input[*key].as_str())
                            .unwrap_or("");
                        stream.tool(block["id"].as_str().unwrap_or(""), name, detail);
                    }
                }
            }
            Some("result") => {
                stream.thread = value["session_id"].as_str().map(str::to_owned);
                if value["subtype"] == "success" && value["is_error"] == false {
                    stream.completed = true;
                    let answer = &value["structured_output"];
                    stream.message = answer.is_object().then(|| answer.to_string());
                } else {
                    let error = value["result"]
                        .as_str()
                        .or(value["errors"][0].as_str())
                        .or(value["subtype"].as_str());
                    stream.error = Some(error.unwrap_or("provider error").to_owned());
                }
            }
            _ => {}
        }
    }
    /// Verified live with Claude Code 2.1.337 and a subscription login: it
    /// honours `ANTHROPIC_BASE_URL` and sends `/v1/messages` with a content-length body.
    fn limits(&self, args: &[String]) -> Vec<String> {
        let has = |flag: &str| args.iter().any(|a| a == flag);
        let mut out = Vec::new();
        if let Some(tools) = args.iter().find_map(|a| a.strip_prefix("--tools=")) {
            out.push(if tools.is_empty() {
                "Tools: none".to_owned()
            } else {
                format!("Tools: {} (no shell)", tools.replace(',', ", "))
            });
        }
        if let Some(mode) = args
            .windows(2)
            .find(|w| w[0] == "--permission-mode")
            .map(|w| w[1].as_str())
        {
            out.push(format!(
                "Permission mode: {mode}{}",
                match mode {
                    "dontAsk" => " (anything not allowed is refused, nothing is asked)",
                    "acceptEdits" => " (file edits in its directory are accepted)",
                    _ => "",
                }
            ));
        }
        if has("--strict-mcp-config") {
            out.push("MCP servers: none (strict configuration)".into());
        }
        if has("--safe-mode") {
            out.push("Safe mode: no CLAUDE.md, skills, plugins or hooks".into());
        }
        if has("--disable-slash-commands") {
            out.push("Slash commands: off".into());
        }
        out.push(if has("--no-session-persistence") {
            "Conversation: not kept".into()
        } else {
            "Conversation: kept, [o] opens it as a chat".into()
        });
        out
    }
    fn conversation(&self, value: &Value) -> Option<String> {
        (value["type"] == "system" && value["subtype"] == "init")
            .then(|| value["session_id"].as_str().map(str::to_owned))?
    }
    fn upstream(&self, _home: Option<&Path>) -> Option<String> {
        Some(
            std::env::var(BASE_URL)
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "https://api.anthropic.com".into()),
        )
    }
    fn route(&self, url: &str, command: &mut std::process::Command, _args: &mut Vec<String>) {
        command.env(BASE_URL, url);
    }
    fn transcript(&self, value: &Value, full: bool) -> Vec<String> {
        let max = |n: usize| if full { usize::MAX } else { n };
        let blocks = || value["message"]["content"].as_array().into_iter().flatten();
        match value["type"].as_str() {
            Some("system") if value["subtype"] == "init" => vec![format!(
                "● session {} · {}",
                value["session_id"].as_str().unwrap_or("-"),
                value["model"].as_str().unwrap_or("default model")
            )],
            Some("assistant") => blocks()
                .flat_map(|block| match block["type"].as_str() {
                    Some("text") => block["text"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| format!("▸ {}", clip(l, max(400))))
                        .collect(),
                    Some("tool_use") => vec![format!(
                        "⚙ {} {}",
                        block["name"].as_str().unwrap_or("tool"),
                        clip(&block["input"].to_string(), max(200))
                    )],
                    _ => Vec::new(),
                })
                .collect(),
            Some("user") => blocks()
                .filter(|block| block["type"] == "tool_result")
                .map(|block| {
                    let content = &block["content"];
                    let text = content.as_str().map(str::to_owned).unwrap_or_else(|| {
                        content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|c| c["text"].as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    });
                    let mark = if block["is_error"] == true {
                        "✗"
                    } else {
                        "↳"
                    };
                    format!("  {mark} {}", clip(text.trim(), max(200)))
                })
                .collect(),
            Some("result") => vec![format!(
                "■ {} · {} turn(s) · {:.1}s",
                if value["is_error"] == true {
                    "failed"
                } else {
                    "finished"
                },
                value["num_turns"].as_u64().unwrap_or(0),
                value["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0
            )],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{clients::Provider, contracts::workflow::JobRequest};

    fn args(role: JobRole) -> Vec<String> {
        let schema = std::env::temp_dir().join(format!(
            "fleetui-schema-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::write(&schema, "{}").unwrap();
        let mut request = JobRequest::sample(Provider::Claude, role);
        request.schema = schema.clone();
        request.model = Some("haiku".into());
        request.effort = Some("low".into());
        let args = Claude.args(&request).unwrap();
        std::fs::remove_file(schema).unwrap();
        assert!(Claude.args(&request).is_err(), "missing schema is an error");
        args
    }

    #[test]
    fn limits_read_back_what_each_role_may_do() {
        let reviewer = Claude.limits(&args(JobRole::Reviewer));
        for line in [
            "Tools: none",
            "MCP servers: none (strict configuration)",
            "Safe mode: no CLAUDE.md, skills, plugins or hooks",
            "Conversation: not kept",
        ] {
            assert!(reviewer.iter().any(|l| l == line), "{line}: {reviewer:?}");
        }
        let implementer = Claude.limits(&args(JobRole::Implementer));
        assert!(
            implementer.contains(&"Tools: Read, Glob, Grep, Edit, Write (no shell)".to_owned())
        );
        assert!(
            implementer
                .iter()
                .any(|l| l.starts_with("Permission mode: acceptEdits"))
        );
        assert!(implementer.contains(&"Conversation: kept, [o] opens it as a chat".to_owned()));
    }

    #[test]
    fn reviewers_get_no_tools_or_customizations_and_authors_only_read() {
        let reviewer = args(JobRole::Reviewer);
        for flag in ["--safe-mode", "--tools=", "--strict-mcp-config"] {
            assert!(reviewer.iter().any(|a| a == flag), "{flag}");
        }
        assert!(reviewer.windows(2).any(|w| w == ["--model", "haiku"]));
        assert!(reviewer.windows(2).any(|w| w == ["--effort", "low"]));
        let author = args(JobRole::Author);
        assert!(author.iter().any(|a| a == "--tools=Read,Glob,Grep"));
        let implementer = args(JobRole::Implementer);
        assert!(
            implementer
                .windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"])
        );
        assert!(!implementer.iter().any(|a| a.contains("Bash")));
        // Only a reviewer leaves no conversation behind to open as a chat.
        assert!(reviewer.iter().any(|a| a == "--no-session-persistence"));
        for args in [&author, &implementer] {
            assert!(!args.iter().any(|a| a == "--no-session-persistence"));
        }
        for args in [&reviewer, &author] {
            assert!(
                args.windows(2)
                    .any(|w| w == ["--permission-mode", "dontAsk"])
            );
        }
        for args in [reviewer, author, implementer] {
            assert!(!args.iter().any(|a| {
                a.contains("dangerously") || a.contains("allowedTools") || a == "--resume"
            }));
        }
    }

    #[test]
    fn structured_answers_tools_and_errors_are_read_from_the_stream() {
        let mut stream = JobStream::default();
        stream.feed(
            &Claude,
            br#"{"type":"system","subtype":"init"}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Read","input":{"file_path":"a.rs"}}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"2","name":"StructuredOutput","input":{}}]}}
{"type":"result","subtype":"success","is_error":false,"session_id":"s","result":"text","structured_output":{"a":1}}
"#,
            4096,
        );
        assert_eq!(stream.tools, ["Read: a.rs"]);
        assert!(stream.completed);
        assert_eq!(stream.message.as_deref(), Some(r#"{"a":1}"#));
        assert_eq!(stream.thread.as_deref(), Some("s"));
        let mut failed = JobStream::default();
        failed.feed(
            &Claude,
            b"{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":\"quota\"}\n",
            4096,
        );
        assert!(!failed.completed);
        assert_eq!(failed.error.as_deref(), Some("quota"));
    }

    #[test]
    fn transcript_shows_text_tool_calls_and_results() {
        let lines: Vec<String> = [
            r#"{"type":"system","subtype":"init","session_id":"s1","model":"opus"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Reading.\n\nDone"},{"type":"tool_use","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":[{"type":"text","text":"fn a()"}]}]}}"#,
            r#"{"type":"result","is_error":false,"num_turns":2,"duration_ms":1500}"#,
        ]
        .iter()
        .flat_map(|l| Claude.transcript(&serde_json::from_str(l).unwrap(), false))
        .collect();
        assert_eq!(
            lines,
            [
                "● session s1 · opus",
                "▸ Reading.",
                "▸ Done",
                r#"⚙ Read {"file_path":"a.rs"}"#,
                "  ↳ fn a()",
                "■ finished · 2 turn(s) · 1.5s",
            ]
        );
    }

    #[test]
    fn the_last_conversation_of_a_stream_is_found_for_both_clients() {
        let path = std::env::temp_dir().join(format!(
            "fleetui-conversation-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::write(
            &path,
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"first\"}\n\
             {\"type\":\"assistant\",\"message\":{\"content\":[]}}\n\
             {\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"retry\"}\n",
        )
        .unwrap();
        assert_eq!(
            crate::clients::conversation(&Claude, &path).as_deref(),
            Some("retry")
        );
        std::fs::write(
            &path,
            "{\"type\":\"thread.started\",\"thread_id\":\"t1\"}\n",
        )
        .unwrap();
        assert_eq!(
            crate::clients::conversation(&crate::clients::codex::Codex, &path).as_deref(),
            Some("t1")
        );
        assert_eq!(crate::clients::conversation(&Claude, &path), None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn full_transcript_keeps_long_multiline_tool_results() {
        let long = "x".repeat(500);
        let event = serde_json::json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "content": format!("line one\n{long}")}
        ]}});
        let path = std::env::temp_dir().join(format!(
            "fleetui-events-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::write(&path, format!("{event}\n")).unwrap();
        let full = crate::clients::transcript(&Claude, &path, 1 << 20, true);
        assert_eq!(full, ["  ↳ line one".to_owned(), long.clone()]);
        let short = crate::clients::transcript(&Claude, &path, 1 << 20, false);
        assert_eq!(short.len(), 1);
        assert!(short[0].ends_with('…') && short[0].chars().count() < 210);
        std::fs::remove_file(path).unwrap();
    }
}
