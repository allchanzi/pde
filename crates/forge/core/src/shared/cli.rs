//! Runs gh, glab and git with separate arguments and turns their failures into
//! states the interface can explain. Login stays in the official CLIs.
use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use super::action::OpHandle;
use super::identity::Provider;

const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum CliError {
    /// The named program is not installed.
    Missing(String),
    /// The host needs `gh auth login` / `glab auth login`.
    Auth(String),
    Permission(String),
    RateLimit(String),
    NotFound(String),
    Offline(String),
    Unsupported(String),
    /// A command did not finish in time; for a write the outcome is unknown.
    Timeout(String),
    Other(String),
}

impl CliError {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Missing(_) => "CLI not installed",
            Self::Auth(_) => "Authentication required",
            Self::Permission(_) => "Permission denied",
            Self::RateLimit(_) => "Rate limited",
            Self::NotFound(_) => "Not found",
            Self::Offline(_) => "Offline or timed out",
            Self::Unsupported(_) => "Unsupported by installed CLI",
            Self::Timeout(_) => "Timed out",
            Self::Other(_) => "Error",
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            Self::Missing(s)
            | Self::Auth(s)
            | Self::Permission(s)
            | Self::RateLimit(s)
            | Self::NotFound(s)
            | Self::Offline(s)
            | Self::Unsupported(s)
            | Self::Timeout(s)
            | Self::Other(s) => s,
        }
    }

    /// What the user can do next, shown under the error.
    pub fn recovery(&self) -> &'static str {
        match self {
            Self::Missing(_) => "Install the CLI; the other provider keeps working.",
            Self::Auth(_) => "Space Space → Authenticate, or run the CLI login yourself.",
            Self::Permission(_) => "Ask for access, or open the page on the web.",
            Self::RateLimit(_) => "Wait for the limit to reset, then press r.",
            Self::NotFound(_) => "Check the target, or open it on the web.",
            Self::Offline(_) => "Local data stays; press r when the host is reachable.",
            Self::Unsupported(_) => "Open the page on the web instead.",
            Self::Timeout(_) => "Check the remote state before trying again.",
            Self::Other(_) => "Press r to retry, or open the page on the web.",
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.title(), self.detail())
    }
}

impl std::error::Error for CliError {}

fn command(program: &str, args: &[&str], cwd: Option<&Path>) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "cat")
        .env("GLAB_PAGER", "cat")
        .env("PAGER", "cat")
        .env("GLAB_CHECK_UPDATE", "false")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
}

fn spawn_error(program: &str, error: std::io::Error) -> CliError {
    match error.kind() {
        std::io::ErrorKind::NotFound => CliError::Missing(format!("{program} is not installed")),
        _ => CliError::Other(format!("{program}: {error}")),
    }
}

/// Runs a program to completion with a timeout; returns raw stdout.
fn exec(program: &str, args: &[&str], host: &str, cwd: Option<&Path>) -> Result<Vec<u8>, CliError> {
    let mut child = command(program, args, cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| spawn_error(program, error))?;

    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CliError::Timeout(format!(
                    "{program} did not answer within {} s",
                    TIMEOUT.as_secs()
                )));
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(CliError::Other(format!("{program}: {error}"))),
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    if status.success() {
        Ok(stdout)
    } else {
        Err(classify(
            program,
            host,
            &stderr,
            &String::from_utf8_lossy(&stdout),
        ))
    }
}

/// Runs a program and returns its stdout. `host` names the target in auth errors.
pub fn run(program: &str, args: &[&str], host: &str) -> Result<String, CliError> {
    run_in(program, args, host, None)
}

/// Like [`run`], in `cwd` (checkout, clone, a neutral temp directory).
pub fn run_in(
    program: &str,
    args: &[&str],
    host: &str,
    cwd: Option<&Path>,
) -> Result<String, CliError> {
    exec(program, args, host, cwd).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Runs a long local command (clone, pull, download) with its output going to
/// `op`. The process can be stopped with [`OpHandle::cancel`]; there is no timeout.
pub fn stream(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    op: &OpHandle,
) -> Result<String, CliError> {
    op.log(&format!("$ {program} {}", args.join(" ")));
    let mut child = command(program, args, cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| spawn_error(program, error))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    op.set_child(Some(child));
    let pump = |reader: Box<dyn Read + Send>, op: OpHandle| {
        thread::spawn(move || {
            let mut all = String::new();
            // Progress lines end with \r; treat them as lines too.
            let mut reader = BufReader::new(reader);
            let mut buf = Vec::new();
            while reader
                .read_until(b'\n', &mut buf)
                .map(|n| n > 0)
                .unwrap_or(false)
            {
                let text = String::from_utf8_lossy(&buf).into_owned();
                for part in text.split('\r').filter(|p| !p.trim().is_empty()) {
                    let clean = super::text::sanitize(part);
                    op.log(clean.trim_end());
                    all.push_str(clean.trim_end());
                    all.push('\n');
                }
                buf.clear();
            }
            all
        })
    };
    let out = pump(Box::new(stdout), op.clone());
    let err = pump(Box::new(stderr), op.clone());
    let status = loop {
        let state = op.with_child(|child| child.try_wait());
        match state {
            Some(Ok(Some(status))) => break Some(status),
            Some(Ok(None)) => thread::sleep(Duration::from_millis(50)),
            Some(Err(error)) => return Err(CliError::Other(format!("{program}: {error}"))),
            None => break None,
        }
    };
    let _ = op.take_child();
    let output = format!(
        "{}{}",
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default()
    );
    match status {
        Some(status) if status.success() => Ok(output),
        _ if op.is_cancelled() => Err(CliError::Other("cancelled".into())),
        _ => Err(classify(program, "", &output, "")),
    }
}

/// Raw bytes of an API GET (artifact archives).
pub fn api_bytes(provider: Provider, host: &str, path: &str) -> Result<Vec<u8>, CliError> {
    match provider {
        Provider::GitHub => exec("gh", &["api", "--hostname", host, path], host, None),
        Provider::GitLab => exec("glab", &["api", "--hostname", host, path], host, None),
    }
}

/// `POST`/`PUT`/`PATCH`/`DELETE` with a JSON body. The body goes through a
/// private temporary file, never through the command line.
pub fn api_write(
    provider: Provider,
    host: &str,
    method: &str,
    path: &str,
    body: &Value,
) -> Result<Value, CliError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = private_temp_dir().map_err(|e| CliError::Other(format!("temporary file: {e}")))?;
    let file = dir.join(format!(
        "body-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    write_private(&file, body.to_string().as_bytes())
        .map_err(|e| CliError::Other(format!("temporary file: {e}")))?;
    let file_arg = file.display().to_string();
    let result = match provider {
        Provider::GitHub => run(
            "gh",
            &[
                "api",
                "--hostname",
                host,
                "--method",
                method,
                path,
                "-H",
                "Accept: application/vnd.github+json",
                "-H",
                "Content-Type: application/json",
                "--input",
                &file_arg,
            ],
            host,
        ),
        Provider::GitLab => run(
            "glab",
            &[
                "api",
                "--hostname",
                host,
                "--method",
                method,
                path,
                "--input",
                &file_arg,
            ],
            host,
        ),
    };
    let _ = std::fs::remove_file(&file);
    let text = result?;
    if text.trim().is_empty() {
        Ok(Value::Null)
    } else {
        parse_json(&text)
    }
}

pub fn api_delete(provider: Provider, host: &str, path: &str) -> Result<(), CliError> {
    match provider {
        Provider::GitHub => run(
            "gh",
            &["api", "--hostname", host, "--method", "DELETE", path],
            host,
        ),
        Provider::GitLab => run(
            "glab",
            &["api", "--hostname", host, "--method", "DELETE", path],
            host,
        ),
    }
    .map(|_| ())
}

/// A per-user temporary directory readable only by its owner.
pub fn private_temp_dir() -> std::io::Result<std::path::PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    let dir = base.join(format!("gtui-{user}"));
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

/// A directory for commands that must not touch any local checkout.
pub fn neutral_dir() -> std::path::PathBuf {
    private_temp_dir().unwrap_or_else(|_| std::env::temp_dir())
}

/// Maps CLI error output to a state. Tokens never appear in these messages
/// because gtui never asks the CLI to print them.
pub fn classify(program: &str, host: &str, stderr: &str, stdout: &str) -> CliError {
    let text = format!("{stderr}\n{stdout}");
    let lower = text.to_lowercase();
    let first = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("command failed")
        .chars()
        .take(160)
        .collect::<String>();
    let has = |needle: &str| lower.contains(needle);
    if has("rate limit") || has("http 429") {
        CliError::RateLimit(format!("{host}: {first}"))
    } else if has("http 401")
        || has("auth login")
        || has("not logged")
        || has("authentication required")
        || has("bad credentials")
        || has("401 unauthorized")
    {
        CliError::Auth(host.to_owned())
    } else if has("http 403")
        || has("403 forbidden")
        || has("resource not accessible")
        || has("permission")
    {
        CliError::Permission(format!("{host}: {first}"))
    } else if has("http 404") || has("404 not found") || has("could not resolve to a") {
        CliError::NotFound(first)
    } else if has("unknown flag") || has("unknown command") || has("unknown json field") {
        CliError::Unsupported(format!("{program}: {first}"))
    } else if has("dial tcp")
        || has("could not resolve host")
        || has("no such host")
        || has("timeout")
        || has("connection refused")
        || has("network is unreachable")
    {
        CliError::Offline(format!("{host}: {first}"))
    } else {
        CliError::Other(first)
    }
}

/// `gh api` / `glab api` GET of `path` on `host`, returning the raw body.
pub fn api_text(provider: Provider, host: &str, path: &str) -> Result<String, CliError> {
    match provider {
        Provider::GitHub => run("gh", &["api", "--hostname", host, path], host),
        Provider::GitLab => run("glab", &["api", "--hostname", host, path], host),
    }
}

pub fn api_json(provider: Provider, host: &str, path: &str) -> Result<Value, CliError> {
    parse_json(&api_text(provider, host, path)?)
}

/// `path?key=value&…` with encoded values; empty values are left out.
pub fn with_query(path: &str, params: &[(&str, String)]) -> String {
    let query: Vec<String> = params
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}={}", super::identity::encode(value)))
        .collect();
    if query.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

pub fn parse_json(text: &str) -> Result<Value, CliError> {
    serde_json::from_str(text)
        .map_err(|error| CliError::Other(format!("unexpected CLI output: {error}")))
}

/// The JSON array in `value`, or an error naming what was expected.
pub fn array(value: Value) -> Result<Vec<Value>, CliError> {
    match value {
        Value::Array(items) => Ok(items),
        other => Err(CliError::Other(format!(
            "expected a list, got {}",
            other.to_string().chars().take(80).collect::<String>()
        ))),
    }
}

/// Field accessors that treat a missing or null value as absent.
pub fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn opt(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

pub fn path<'a>(value: &'a Value, keys: &[&str]) -> &'a Value {
    keys.iter()
        .fold(value, |v, key| v.get(*key).unwrap_or(&Value::Null))
}

pub fn ps<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    path(value, keys).as_str().unwrap_or("")
}

pub fn num(value: &Value, key: &str) -> Option<u64> {
    value
        .get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
}

pub fn boolean(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_failures() {
        assert_eq!(
            classify("gh", "github.com", "gh: Not Found (HTTP 404)", "{}"),
            CliError::NotFound("gh: Not Found (HTTP 404)".into())
        );
        assert!(matches!(
            classify("gh", "github.com", "HTTP 401: Bad credentials", ""),
            CliError::Auth(host) if host == "github.com"
        ));
        assert!(matches!(
            classify("glab", "gitlab.com", "glab: 403 Forbidden", ""),
            CliError::Permission(_)
        ));
        assert!(matches!(
            classify("gh", "github.com", "API rate limit exceeded (HTTP 403)", ""),
            CliError::RateLimit(_)
        ));
    }

    #[test]
    fn builds_queries() {
        assert_eq!(
            with_query(
                "projects",
                &[
                    ("search", "a b".into()),
                    ("x", String::new()),
                    ("page", "2".into())
                ]
            ),
            "projects?search=a%20b&page=2"
        );
    }

    #[test]
    fn missing_program_is_explicit() {
        assert!(matches!(
            run("gtui-definitely-missing-cli", &[], "x"),
            Err(CliError::Missing(_))
        ));
    }
}
