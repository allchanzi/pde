//! Bruno CLI execution adapter.
//!
//! The CLI remains an optional runtime dependency. `rtui --runner auto` uses it for
//! saved classic Bruno requests and keeps the native runner as a safe fallback for
//! in-memory edits, prompt variables, and synthetic OpenAPI requests.

use std::collections::HashMap;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::BrunoSandbox;
use crate::bruno::{Environment, process_env_name};
use crate::http::{Response, SendResult};
use crate::security::{redact_header_value, redact_values};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

const MINIMUM_RECOMMENDED_MAJOR: u64 = 3;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Options {
    pub executable: PathBuf,
    pub sandbox: BrunoSandbox,
    pub global_env: Option<String>,
    pub workspace_path: Option<PathBuf>,
    pub secrets_env_file: Option<PathBuf>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Client {
    options: Options,
    version: String,
    major: Option<u64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RunSpec {
    pub collection_root: PathBuf,
    pub request_path: PathBuf,
    pub environment: Option<Environment>,
    pub overrides: HashMap<String, String>,
    pub process_env: HashMap<String, String>,
}

impl Client {
    /// Resolve and probe the configured CLI executable.
    pub fn detect(options: Options) -> Result<Self> {
        validate_options(&options)?;
        let output = Command::new(&options.executable)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("running {} --version", options.executable.display()))?;

        if !output.status.success() {
            bail!(
                "{} --version failed: {}",
                options.executable.display(),
                output_message(&output)
            );
        }

        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let version = if version.is_empty() {
            String::from_utf8_lossy(&output.stderr).trim().to_string()
        } else {
            version
        };
        if version.is_empty() {
            bail!("{} returned an empty version", options.executable.display());
        }

        let major = parse_major(&version);
        if options.secrets_env_file.is_some() && matches!(major, Some(0..=3)) {
            bail!(
                "Bruno CLI {version} does not support --secrets-env-file; version 4.0.0+ is required"
            );
        }

        Ok(Self {
            major,
            options,
            version,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn compatibility_warning(&self) -> Option<String> {
        match self.major {
            Some(major) if major < MINIMUM_RECOMMENDED_MAJOR => Some(format!(
                "Bruno CLI {} detected; version {MINIMUM_RECOMMENDED_MAJOR}+ is recommended",
                self.version
            )),
            None => Some(format!(
                "Could not parse Bruno CLI version {:?}; execution will still be attempted",
                self.version
            )),
            _ => None,
        }
    }

    /// Execute one saved Bruno request and map the JSON reporter output to rtui's
    /// response model. Reporter output is intentionally parsed tolerantly because
    /// Bruno has changed the top-level report envelope between major versions.
    pub fn execute(&self, spec: RunSpec) -> SendResult {
        let known_secrets = known_secret_values(&spec);
        self.execute_inner(spec, &known_secrets)
            .map_err(|error| redact_values(&format!("{error:#}"), &known_secrets))
    }

    fn execute_inner(&self, spec: RunSpec, known_secrets: &[String]) -> Result<Response> {
        let relative_request = spec
            .request_path
            .strip_prefix(&spec.collection_root)
            .with_context(|| {
                format!(
                    "request {} is outside collection {}",
                    spec.request_path.display(),
                    spec.collection_root.display()
                )
            })?;

        let reporter = PrivateTempFile::new("report", "json")?;

        let normal_overrides = spec
            .overrides
            .iter()
            .filter(|(name, _)| process_env_name(name).is_none())
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect::<HashMap<_, _>>();
        let env_override = (!normal_overrides.is_empty())
            .then(|| temporary_environment(spec.environment.as_ref(), &normal_overrides))
            .transpose()?;

        let mut command = Command::new(&self.options.executable);
        command
            .current_dir(&spec.collection_root)
            .arg("run")
            .arg(relative_request)
            .arg("--sandbox")
            .arg(self.options.sandbox.as_str())
            .arg("--reporter-json")
            .arg(reporter.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(env_file) = &env_override {
            command.arg("--env-file").arg(env_file.path());
        } else if let Some(environment) = &spec.environment {
            command.arg("--env").arg(&environment.name);
        }

        if let Some(global_env) = &self.options.global_env {
            command.arg("--global-env").arg(global_env);
        }
        if let Some(workspace_path) = &self.options.workspace_path {
            command.arg("--workspace-path").arg(workspace_path);
        }
        if let Some(secrets_env_file) = &self.options.secrets_env_file {
            command.arg("--secrets-env-file").arg(secrets_env_file);
        }

        // Collection `.env` values are inherited without placing them in argv. Bruno
        // also loads the collection file itself; explicitly inheriting them makes the
        // behavior deterministic when the user's shell already defines the same key.
        for (name, value) in &spec.process_env {
            if valid_process_env_name(name) {
                command.env(name, value);
            }
        }
        for (name, value) in &spec.overrides {
            if let Some(process_name) = process_env_name(name)
                && valid_process_env_name(process_name)
            {
                command.env(process_name, value);
            }
        }

        let output = command
            .output()
            .with_context(|| format!("running {}", self.options.executable.display()))?;
        let report = fs::read_to_string(reporter.path()).with_context(|| {
            format!(
                "Bruno CLI did not produce a readable JSON report ({}): {}",
                output.status,
                output_message(&output)
            )
        })?;
        let value: Value = serde_json::from_str(&report).with_context(|| {
            format!(
                "parsing Bruno JSON report; CLI output: {}",
                output_message(&output)
            )
        })?;

        let mut response = parse_report(&value).with_context(|| {
            let exit = if output.status.success() {
                String::new()
            } else {
                format!(" (CLI exited with {})", output.status)
            };
            format!("reading Bruno response{exit}: {}", output_message(&output))
        })?;
        response.body = redact_values(&response.body, known_secrets);
        for (name, value) in &mut response.headers {
            *value = redact_values(value, known_secrets);
            *value = redact_header_value(name, value);
        }
        Ok(response)
    }
}

fn validate_options(options: &Options) -> Result<()> {
    if options.global_env.is_some() && options.workspace_path.is_none() {
        // Bruno can auto-detect a workspace, so this is deliberately allowed.
    }
    if let Some(path) = &options.workspace_path
        && !path.exists()
    {
        bail!("Bruno workspace path does not exist: {}", path.display());
    }
    if let Some(path) = &options.secrets_env_file
        && !path.is_file()
    {
        bail!(
            "Bruno secrets credential file does not exist: {}",
            path.display()
        );
    }
    Ok(())
}

fn temporary_environment(
    environment: Option<&Environment>,
    overrides: &HashMap<String, String>,
) -> Result<PrivateTempFile> {
    let body = if let Some(environment) = environment {
        let raw = fs::read_to_string(&environment.path).with_context(|| {
            format!(
                "reading Bruno environment {} before applying session overrides",
                environment.path.display()
            )
        })?;
        merge_environment_overrides(&raw, overrides)?
    } else {
        render_override_environment(overrides)?
    };

    let mut file = PrivateTempFile::new("env", "bru")?;
    file.write_all(body.as_bytes())
        .context("writing temporary Bruno environment")?;
    Ok(file)
}

/// Keep all unknown Bruno environment blocks (notably v4 `externalSecrets`) intact
/// and append session values to the existing `vars` block so they take precedence.
fn merge_environment_overrides(raw: &str, overrides: &HashMap<String, String>) -> Result<String> {
    let entries = render_override_entries(overrides)?;
    let mut offset = 0;
    let mut in_vars = false;

    for line in raw.split_inclusive('\n') {
        let trimmed = line.trim();
        if !in_vars && trimmed == "vars {" {
            in_vars = true;
        } else if in_vars && trimmed == "}" {
            let mut merged = String::with_capacity(raw.len() + entries.len());
            merged.push_str(&raw[..offset]);
            merged.push_str(&entries);
            merged.push_str(&raw[offset..]);
            return Ok(merged);
        }
        offset += line.len();
    }

    let mut merged = render_override_environment(overrides)?;
    merged.push('\n');
    merged.push_str(raw);
    Ok(merged)
}

fn render_override_environment(overrides: &HashMap<String, String>) -> Result<String> {
    Ok(format!(
        "vars {{\n{}}}\n",
        render_override_entries(overrides)?
    ))
}

fn render_override_entries(overrides: &HashMap<String, String>) -> Result<String> {
    let mut keys = overrides.keys().cloned().collect::<Vec<_>>();
    keys.sort_by_key(|key| key.to_lowercase());

    let mut body = String::new();
    for key in keys {
        validate_bru_key(&key)?;
        let value = overrides.get(&key).expect("key collected from overrides");
        if value.contains(['\n', '\r']) {
            bail!("Bruno CLI override {key:?} contains a newline");
        }
        body.push_str("  ");
        body.push_str(&key);
        body.push_str(": ");
        body.push_str(value);
        body.push('\n');
    }
    Ok(body)
}

pub(crate) struct PrivateTempFile {
    path: PathBuf,
    file: fs::File,
}

impl PrivateTempFile {
    pub(crate) fn new(kind: &str, extension: &str) -> Result<Self> {
        for _ in 0..100 {
            let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rtui-{kind}-{}-{sequence}.{extension}",
                std::process::id()
            ));
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => return Ok(Self { path, file }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("creating private temporary {kind} file"));
                }
            }
        }
        bail!("could not allocate a unique private temporary {kind} file")
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Write for PrivateTempFile {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.file.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Drop for PrivateTempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn validate_bru_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, ':' | '{' | '}'))
    {
        bail!("variable name {key:?} cannot be written to a temporary Bruno environment");
    }
    Ok(())
}

fn valid_process_env_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0'])
}

fn known_secret_values(spec: &RunSpec) -> Vec<String> {
    let mut values = spec.process_env.values().cloned().collect::<Vec<_>>();
    for (name, value) in &spec.overrides {
        if process_env_name(name).is_some()
            || spec
                .environment
                .as_ref()
                .map(|environment| environment.is_secret(name))
                .unwrap_or(false)
        {
            values.push(value.clone());
        }
    }
    values.sort();
    values.dedup();
    values
}

fn parse_major(version: &str) -> Option<u64> {
    version
        .trim()
        .trim_start_matches(|character: char| !character.is_ascii_digit())
        .split('.')
        .next()?
        .parse()
        .ok()
}

fn output_message(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() {
        "no CLI output".to_string()
    } else {
        stdout
    }
}

fn parse_report(report: &Value) -> Result<Response> {
    let result = find_result(report).ok_or_else(|| anyhow!("report contains no request result"))?;
    if let Some(error) = result.get("error").filter(|value| !value.is_null())
        && result.get("response").is_none()
    {
        bail!("{}", value_to_message(error));
    }

    let response = result
        .get("response")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("request result contains no response"))?;
    let status = number(response.get("status"))
        .and_then(|status| u16::try_from(status).ok())
        .ok_or_else(|| anyhow!("response contains no valid HTTP status"))?;
    let status_text = string(response.get("statusText")).unwrap_or_default();
    let time_ms = number(response.get("responseTime"))
        .or_else(|| number(response.get("duration")))
        .or_else(|| number(result.get("runtime")).map(|seconds| seconds.saturating_mul(1000)))
        .unwrap_or(0) as u128;
    let headers = parse_headers(response.get("headers"));
    let content_type = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.clone());
    let raw_body = response
        .get("data")
        .or_else(|| response.get("body"))
        .cloned()
        .unwrap_or(Value::Null);
    let body = render_body(&raw_body);
    let size = response
        .get("size")
        .and_then(parse_size)
        .unwrap_or(body.len());

    Ok(Response {
        status,
        status_text,
        time_ms,
        size,
        headers,
        body,
        content_type,
    })
}

fn find_result(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    match value {
        Value::Array(items) => items.iter().find_map(find_result),
        Value::Object(object) => {
            if object.contains_key("request")
                && (object.contains_key("response") || object.contains_key("error"))
            {
                return Some(object);
            }
            for key in ["results", "iterations", "runs"] {
                if let Some(found) = object.get(key).and_then(find_result) {
                    return Some(found);
                }
            }
            object.values().find_map(find_result)
        }
        _ => None,
    }
}

fn parse_headers(value: Option<&Value>) -> Vec<(String, String)> {
    match value {
        Some(Value::Object(headers)) => headers
            .iter()
            .map(|(name, value)| (name.clone(), header_value(value)))
            .collect(),
        Some(Value::Array(headers)) => headers
            .iter()
            .filter_map(|header| {
                let header = header.as_object()?;
                let name = string(header.get("name").or_else(|| header.get("key")))?;
                let value = header_value(header.get("value")?);
                Some((name, value))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn header_value(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Array(values) => values
            .iter()
            .map(value_to_message)
            .collect::<Vec<_>>()
            .join(", "),
        other => value_to_message(other),
    }
}

fn render_body(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn parse_size(value: &Value) -> Option<usize> {
    number(Some(value))
        .and_then(|size| usize::try_from(size).ok())
        .or_else(|| {
            value
                .as_object()?
                .get("total")
                .or_else(|| value.as_object()?.get("body"))
                .and_then(|value| number(Some(value)))
                .and_then(|size| usize::try_from(size).ok())
        })
}

fn number(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value
        .as_u64()
        .or_else(|| value.as_f64().map(|number| number.max(0.0) as u64))
        .or_else(|| value.as_str()?.parse().ok())
}

fn string(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(str::to_string)
}

fn value_to_message(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_report_envelope() {
        let report = serde_json::json!([{
            "iterationIndex": 0,
            "results": [{
                "request": {"method": "GET", "url": "https://example.com"},
                "response": {
                    "status": 200,
                    "statusText": "OK",
                    "headers": {"content-type": "application/json", "x-id": "1"},
                    "data": {"hello": "world"},
                    "responseTime": 42,
                    "size": {"body": 18, "total": 100}
                },
                "error": null
            }]
        }]);

        let response = parse_report(&report).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.time_ms, 42);
        assert_eq!(response.size, 100);
        assert_eq!(response.content_type.as_deref(), Some("application/json"));
        assert!(response.body.contains("\"hello\": \"world\""));
    }

    #[test]
    fn parses_array_headers_and_string_body() {
        let report = serde_json::json!({
            "iterations": [{
                "results": [{
                    "request": {},
                    "response": {
                        "status": "201",
                        "headers": [{"name": "Content-Type", "value": "text/plain"}],
                        "body": "created"
                    }
                }]
            }]
        });

        let response = parse_report(&report).unwrap();
        assert_eq!(response.status, 201);
        assert_eq!(response.body, "created");
        assert_eq!(
            response.headers[0],
            ("Content-Type".into(), "text/plain".into())
        );
    }

    #[test]
    fn reports_execution_error_without_response() {
        let report = serde_json::json!([{
            "results": [{"request": {}, "error": "connection refused"}]
        }]);
        assert!(
            parse_report(&report)
                .unwrap_err()
                .to_string()
                .contains("connection refused")
        );
    }

    #[test]
    fn parses_semver_with_prefix() {
        assert_eq!(parse_major("4.0.0"), Some(4));
        assert_eq!(parse_major("bru v3.5.3"), Some(3));
        assert_eq!(parse_major("unknown"), None);
    }

    #[test]
    fn session_overrides_preserve_external_secret_configuration() {
        let raw = r#"vars {
  baseUrl: https://old.example.com
}

externalSecrets {
  enabled: true
}
"#;
        let merged = merge_environment_overrides(
            raw,
            &HashMap::from([("baseUrl".into(), "https://new.example.com".into())]),
        )
        .unwrap();

        assert!(merged.contains("externalSecrets {\n  enabled: true\n}"));
        let old = merged.find("baseUrl: https://old.example.com").unwrap();
        let new = merged.find("baseUrl: https://new.example.com").unwrap();
        assert!(new > old, "the last Bruno variable assignment must win");
    }

    #[cfg(unix)]
    #[test]
    fn executes_cli_and_reads_json_report() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "rtui-bruno-cli-test-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("bruno.json"), r#"{"name":"test"}"#).unwrap();
        fs::write(root.join("request.bru"), "meta { name: Test }").unwrap();

        let script = root.join("fake-bru");
        fs::write(
            &script,
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "4.0.0"
  exit 0
fi
report=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--reporter-json" ]; then
    shift
    report="$1"
  fi
  shift
done
printf '%s' '[{"results":[{"request":{},"response":{"status":204,"statusText":"No Content","headers":{},"data":"","responseTime":7}}]}]' > "$report"
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

        let client = Client::detect(Options {
            executable: script,
            sandbox: BrunoSandbox::Safe,
            global_env: None,
            workspace_path: None,
            secrets_env_file: None,
        })
        .unwrap();
        let response = client
            .execute(RunSpec {
                collection_root: root.clone(),
                request_path: root.join("request.bru"),
                environment: None,
                overrides: HashMap::new(),
                process_env: HashMap::new(),
            })
            .unwrap();

        fs::remove_dir_all(root).unwrap();
        assert_eq!(response.status, 204);
        assert_eq!(response.time_ms, 7);
    }
}
