//! Loopback proxy for one job: records the body of every API request the
//! client CLI sends (its system prompt, tool definitions and messages, exactly
//! as the model receives them), then forwards the request unchanged and
//! streams the answer back. Headers, and with them credentials, are never
//! recorded. It listens on 127.0.0.1 only and stops when dropped.
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// File next to a job's schema that keeps the captured request bodies.
pub const REQUESTS: &str = "requests.jsonl";
/// Beyond this the requests are still forwarded but no longer recorded.
const MAX_LOG: u64 = 32 * 1024 * 1024;
const MAX_BODY: usize = 64 * 1024 * 1024;
const MAX_HEADERS: usize = 64 * 1024;
/// Hop-by-hop or recomputed headers that are not passed on.
const DROPPED: [&str; 6] = [
    "host",
    "content-length",
    "connection",
    "transfer-encoding",
    "accept-encoding",
    "keep-alive",
];

pub struct Capture {
    /// What the client is pointed at instead of the API.
    pub url: String,
    stop: Arc<AtomicBool>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
impl Capture {
    /// Forward to `upstream` (scheme and host, no trailing slash) and record into `log`.
    pub fn start(upstream: String, log: PathBuf) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let client = reqwest::blocking::Client::builder()
            .timeout(None::<Duration>)
            .build()
            .map_err(std::io::Error::other)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let upstream: Arc<str> = upstream.trim_end_matches('/').into();
        let log: Arc<Path> = log.into();
        std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (client, upstream, log) =
                            (client.clone(), Arc::clone(&upstream), Arc::clone(&log));
                        std::thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            serve(stream, &client, &upstream, &log);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { url, stop })
    }
}

/// One request per connection; the answer closes it.
fn serve(stream: TcpStream, client: &reqwest::blocking::Client, upstream: &str, log: &Path) {
    let Ok(mut output) = stream.try_clone() else {
        return;
    };
    let result = read_request(stream).and_then(|(method, path, headers, body)| {
        // Codex tries a websocket first and falls back to plain HTTP when refused.
        if headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("upgrade"))
        {
            return Err("protocol upgrades are not forwarded".into());
        }
        if method == "POST" {
            record(log, &path, &body);
        }
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let mut forward = client.request(method, format!("{upstream}{path}"));
        for (name, value) in &headers {
            if !DROPPED.contains(&name.to_ascii_lowercase().as_str()) {
                forward = forward.header(name, value);
            }
        }
        forward.body(body).send().map_err(|e| e.to_string())
    });
    let _ = match result {
        Ok(mut response) => {
            let status = response.status();
            let mut head = format!(
                "HTTP/1.1 {} {}\r\n",
                status.as_u16(),
                status.canonical_reason().unwrap_or("")
            );
            for (name, value) in response.headers() {
                if !DROPPED.contains(&name.as_str()) {
                    head.push_str(&format!(
                        "{name}: {}\r\n",
                        String::from_utf8_lossy(value.as_bytes())
                    ));
                }
            }
            head.push_str("connection: close\r\n\r\n");
            output
                .write_all(head.as_bytes())
                .and_then(|()| std::io::copy(&mut response, &mut output).map(|_| ()))
        }
        Err(error) => {
            let text = format!("FleetUI request capture: {error}");
            output.write_all(
                format!(
                    "HTTP/1.1 502 Bad Gateway\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                )
                .as_bytes(),
            )
        }
    };
}

type Request = (String, String, Vec<(String, String)>, Vec<u8>);

fn read_request(stream: TcpStream) -> Result<Request, String> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Err("malformed request line".into());
    };
    let (method, path) = (method.to_owned(), path.to_owned());
    if !path.starts_with('/') {
        return Err("only origin-form request targets are forwarded".into());
    }
    let mut headers = Vec::new();
    let mut size = 0;
    loop {
        line.clear();
        size += reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if size > MAX_HEADERS {
            return Err("request headers too large".into());
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    let header = |wanted: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(wanted))
            .map(|(_, v)| v.as_str())
    };
    // shortcut: chunked request bodies are refused; the CLIs send content-length today, decode chunks if one ever stops.
    if header("transfer-encoding").is_some() {
        return Err("chunked request bodies are not supported".into());
    }
    let length: usize = header("content-length")
        .map_or(Ok(0), str::parse)
        .map_err(|_| "bad content-length")?;
    if length > MAX_BODY {
        return Err("request body too large".into());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok((method, path, headers, body))
}

fn record(log: &Path, path: &str, body: &[u8]) {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        return;
    };
    if std::fs::metadata(log).is_ok_and(|m| m.len() > MAX_LOG) {
        return;
    }
    let line = serde_json::json!({ "path": path, "body": body }).to_string();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log)
    {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// Readable summary of a job's captured requests: model, tools and the full
/// system prompt, repeated only when it changes between requests.
pub fn summary(log: &Path, limit: u64) -> Vec<String> {
    let mut bytes = Vec::new();
    let Ok(file) = std::fs::File::open(log) else {
        return Vec::new();
    };
    if file.take(limit).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut previous = None;
    for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let body = &entry["body"];
        // Anthropic Messages: `system`, `tools`, `messages`. OpenAI Responses
        // (Codex): `instructions`, developer items and tools inside `input`.
        let input = body["input"].as_array().map_or(&[][..], Vec::as_slice);
        let mut tools = Vec::new();
        tool_names(&body["tools"], &mut tools);
        for item in input.iter().filter(|i| i["type"] == "additional_tools") {
            tool_names(&item["tools"], &mut tools);
        }
        let mut system: Vec<&str> = match &body["system"] {
            Value::String(text) => vec![text.as_str()],
            Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect(),
            _ => Vec::new(),
        };
        system.extend(body["instructions"].as_str());
        for item in input.iter().filter(|i| i["role"] == "developer") {
            let content = item["content"].as_array().into_iter().flatten();
            system.extend(content.filter_map(|c| c["text"].as_str()));
        }
        let messages = body["messages"].as_array().map_or(input.len(), Vec::len);
        out.push(format!(
            "Request {} · {} · {messages} message(s) · {} tool(s) · {}",
            index + 1,
            body["model"].as_str().unwrap_or("?"),
            tools.len(),
            entry["path"].as_str().unwrap_or("")
        ));
        let current: (Vec<String>, Vec<String>) = (
            system.into_iter().map(str::to_owned).collect(),
            tools.into_iter().map(str::to_owned).collect(),
        );
        if previous.as_ref() == Some(&current) {
            out.push("  Same system prompt and tools as before.".into());
            continue;
        }
        let (system, tools) = &current;
        out.push(format!(
            "  Tools: {}",
            if tools.is_empty() {
                "none".into()
            } else {
                tools.join(", ")
            }
        ));
        out.push("  System prompt:".into());
        for text in system {
            out.extend(text.lines().map(|l| format!("    {l}")));
        }
        previous = Some(current);
    }
    out
}

/// Tool names, with a namespace's tools listed in its place.
fn tool_names<'a>(tools: &'a Value, out: &mut Vec<&'a str>) {
    for tool in tools.as_array().into_iter().flatten() {
        if tool["tools"].is_array() {
            tool_names(&tool["tools"], out);
        } else if let Some(name) = tool["name"].as_str().or(tool["type"].as_str()) {
            out.push(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-shot upstream that answers every request with `pong` and echoes the path.
    fn upstream() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let request = read_request(stream.try_clone().unwrap()).unwrap();
                let body = format!(
                    "pong {} {}",
                    request.1,
                    request.2.iter().any(|(n, _)| n == "x-api-key")
                );
                let mut stream = stream;
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        url
    }

    /// Live: `cargo test -p agents-core live_claude -- --ignored` (spends a tiny haiku call).
    #[test]
    #[ignore]
    fn live_claude_runs_through_the_capture() {
        let dir = std::env::temp_dir().join(format!(
            "fleetui-live-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::create_dir(&dir).unwrap();
        let log = dir.join(REQUESTS);
        let capture = Capture::start("https://api.anthropic.com".into(), log.clone()).unwrap();
        let mut child = std::process::Command::new("claude")
            .args([
                "--print",
                "--model",
                "haiku",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--tools=Read",
            ])
            .env("ANTHROPIC_BASE_URL", &capture.url)
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Reply with OK.")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("OK"));
        let summary = summary(&log, 8 << 20);
        assert!(
            summary
                .iter()
                .any(|l| l.starts_with("  Tools:") && l.contains("Read")),
            "{summary:#?}"
        );
        assert!(
            summary.iter().any(|l| l == "  System prompt:"),
            "{summary:#?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn responses_requests_show_instructions_and_nested_tools() {
        let dir = std::env::temp_dir().join(format!(
            "fleetui-responses-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::create_dir(&dir).unwrap();
        let log = dir.join(REQUESTS);
        let body = serde_json::json!({"model":"gpt","input":[
            {"type":"additional_tools","role":"developer","tools":[
                {"type":"namespace","name":"functions","tools":[{"type":"custom","name":"exec"}]},
                {"type":"web_search"}]},
            {"type":"message","role":"developer","content":[{"type":"input_text","text":"You are Codex."}]},
            {"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}]});
        record(&log, "/responses", body.to_string().as_bytes());
        assert_eq!(
            summary(&log, 1 << 20),
            [
                "Request 1 · gpt · 3 message(s) · 2 tool(s) · /responses",
                "  Tools: exec, web_search",
                "  System prompt:",
                "    You are Codex.",
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn upgrades_are_refused_so_the_client_falls_back_to_http() {
        let log = std::env::temp_dir().join("fleetui-upgrade-unused.jsonl");
        let capture = Capture::start(upstream(), log).unwrap();
        let mut stream = TcpStream::connect(capture.url.trim_start_matches("http://")).unwrap();
        stream
            .write_all(b"GET /responses HTTP/1.1\r\nhost: x\r\nupgrade: websocket\r\nconnection: Upgrade\r\n\r\n")
            .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
    }

    /// Live: `cargo test -p agents-core live_codex -- --ignored` (spends one small Codex turn).
    #[test]
    #[ignore]
    fn live_codex_runs_through_the_capture() {
        use crate::clients::JobClient;
        let dir = std::env::temp_dir().join(format!(
            "fleetui-live-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::create_dir(&dir).unwrap();
        let log = dir.join(REQUESTS);
        let codex = crate::clients::codex::Codex;
        let capture = Capture::start(codex.upstream(None).unwrap(), log.clone()).unwrap();
        let mut command = std::process::Command::new("codex");
        let mut args: Vec<String> = [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--ephemeral",
            "--sandbox",
            "read-only",
            "-",
        ]
        .map(String::from)
        .into();
        codex.route(&capture.url, &mut command, &mut args);
        let mut child = command
            .args(&args)
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Reply with OK.")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("\"OK\""));
        let summary = summary(&log, 8 << 20);
        assert!(
            summary
                .iter()
                .any(|l| l.starts_with("  Tools:") && l != "  Tools: none"),
            "{summary:#?}"
        );
        assert!(
            summary.iter().any(|l| l.starts_with("    You are Codex")),
            "{summary:#?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn requests_are_recorded_without_headers_and_forwarded() {
        let dir = std::env::temp_dir().join(format!(
            "fleetui-capture-{}",
            crate::contracts::new_id().unwrap()
        ));
        std::fs::create_dir(&dir).unwrap();
        let log = dir.join(REQUESTS);
        let capture = Capture::start(upstream(), log.clone()).unwrap();
        let body = r#"{"model":"m","system":[{"type":"text","text":"You are X.\nBe brief."}],"tools":[{"name":"Read"}],"messages":[{"role":"user","content":"hi"}]}"#;
        for _ in 0..2 {
            let mut stream = TcpStream::connect(capture.url.trim_start_matches("http://")).unwrap();
            stream
                .write_all(
                    format!(
                        "POST /v1/messages?beta=true HTTP/1.1\r\nhost: x\r\nx-api-key: secret\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
            assert!(
                answer.ends_with("pong /v1/messages?beta=true true"),
                "{answer}"
            );
        }
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("secret"));
        assert_eq!(
            summary(&log, 1 << 20),
            [
                "Request 1 · m · 1 message(s) · 1 tool(s) · /v1/messages?beta=true",
                "  Tools: Read",
                "  System prompt:",
                "    You are X.",
                "    Be brief.",
                "Request 2 · m · 1 message(s) · 1 tool(s) · /v1/messages?beta=true",
                "  Same system prompt and tools as before.",
            ]
        );
        drop(capture);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
