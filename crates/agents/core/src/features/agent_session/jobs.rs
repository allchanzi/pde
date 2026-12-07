//! Owner of noninteractive pipe jobs (author/reviewer). Each job runs in its
//! own process group; I/O is drained off the UI thread with bounded buffers.
use super::tasks;
use crate::clients::{JobClient, JobStream};
use crate::contracts::workflow::{JobEvent, JobOutcome, JobRequest, JobRole, TaskRequest};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

const STDERR_TAIL: usize = 4096;
const MAX_LINE: usize = 1024 * 1024;
const MAX_MESSAGE: usize = 512 * 1024;

struct Handle {
    cancel: Arc<AtomicBool>,
    group: Arc<Mutex<Option<i32>>>,
}

/// Runtime owner of every author/reviewer child. Dropping it kills them all.
pub struct Jobs {
    sender: Sender<JobEvent>,
    events: Receiver<JobEvent>,
    active: HashMap<String, Handle>,
    /// Replaces the user's client home in tests.
    source_home: Option<std::path::PathBuf>,
}
impl Default for Jobs {
    fn default() -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            sender,
            events,
            active: HashMap::new(),
            source_home: None,
        }
    }
}
impl Jobs {
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_source_home(home: std::path::PathBuf) -> Self {
        let mut jobs = Self::default();
        jobs.source_home = Some(home);
        jobs
    }
    pub fn active(&self) -> usize {
        self.active.len()
    }
    /// Start a job thread. Spawn errors arrive later as a `Failed` event so the
    /// caller has a single completion path.
    pub fn start(&mut self, request: JobRequest) {
        let cancel = Arc::new(AtomicBool::new(false));
        let group = Arc::new(Mutex::new(None));
        self.active.insert(
            request.id.clone(),
            Handle {
                cancel: Arc::clone(&cancel),
                group: Arc::clone(&group),
            },
        );
        let sender = self.sender.clone();
        let source = self.source_home.clone();
        std::thread::spawn(move || {
            let id = request.id.clone();
            let home = request.isolated_home.clone();
            let outcome = run(request, source, &cancel, &group, &sender);
            // The isolated home holds only this job's provider state; drop it.
            if let Some(home) = home {
                let _ = std::fs::remove_dir_all(home);
            }
            let _ = sender.send(JobEvent::Finished { id, outcome });
        });
    }
    /// Start one step of an implementation task, cancelled like any other job.
    pub fn start_task(&mut self, request: TaskRequest) {
        let cancel = Arc::new(AtomicBool::new(false));
        let group = Arc::new(Mutex::new(None));
        self.active.insert(
            request.id.clone(),
            Handle {
                cancel: Arc::clone(&cancel),
                group: Arc::clone(&group),
            },
        );
        let sender = self.sender.clone();
        let source = self.source_home.clone();
        std::thread::spawn(move || {
            let outcome = tasks::run(
                &request,
                &tasks::Context {
                    source,
                    cancel: &cancel,
                    group: &group,
                    sender: &sender,
                },
            );
            let _ = sender.send(JobEvent::TaskFinished {
                id: request.id,
                outcome,
            });
        });
    }
    /// Cancel only this job; other jobs and the interactive PTY are untouched.
    pub fn cancel(&self, id: &str) {
        if let Some(handle) = self.active.get(id) {
            handle.cancel.store(true, Ordering::SeqCst);
            signal_group(&handle.group, libc::SIGTERM);
        }
    }
    pub fn poll(&mut self) -> Vec<JobEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let JobEvent::Finished { id, .. } | JobEvent::TaskFinished { id, .. } = &event {
                self.active.remove(id);
            }
            events.push(event);
        }
        events
    }
    /// Cancel everything and wait up to `grace` for the job threads to reap.
    pub fn shutdown(&mut self, grace: Duration) -> Vec<JobEvent> {
        for id in self.active.keys().cloned().collect::<Vec<_>>() {
            self.cancel(&id);
        }
        let deadline = Instant::now() + grace;
        let mut events = Vec::new();
        while !self.active.is_empty() && Instant::now() < deadline {
            events.extend(self.poll());
            std::thread::sleep(Duration::from_millis(10));
        }
        for handle in self.active.values() {
            signal_group(&handle.group, libc::SIGKILL);
        }
        events
    }
}
impl Drop for Jobs {
    fn drop(&mut self) {
        for handle in self.active.values() {
            handle.cancel.store(true, Ordering::SeqCst);
            signal_group(&handle.group, libc::SIGKILL);
        }
    }
}

pub fn signal_group(group: &Mutex<Option<i32>>, signal: i32) {
    if let Some(pgid) = *group.lock().unwrap_or_else(|e| e.into_inner()) {
        // SAFETY: the group was created for this job's child (process_group(0)).
        unsafe { libc::kill(-pgid, signal) };
    }
}

/// A thread, session or job ID (8-4-4-4-12 hex): an identifier to look up, not a secret.
fn uuid(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Remove likely credentials and control characters from text shown or stored.
pub fn redact(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    // `Bearer <token>` and `Authorization: <scheme> <token>`: the label hides
    // the words after it too, whatever their length.
    let mut hide_next = 0;
    cleaned
        .split_inclusive(char::is_whitespace)
        .map(|word| {
            let bare = word.trim();
            if bare.is_empty() {
                return word.to_owned();
            }
            let lower = bare.to_ascii_lowercase();
            let label = if lower.starts_with("authorization") {
                2
            } else if lower == "bearer" || lower == "basic" {
                1
            } else {
                0
            };
            let hidden = hide_next > 0;
            hide_next = if hidden { hide_next - 1 } else { 0 }.max(label);
            let secret = hidden
                || label > 0
                || bare.starts_with("sk-")
                || lower.starts_with("bearer")
                || lower.contains("token=")
                || lower.contains("api_key")
                || lower.contains("apikey")
                || lower.contains("authorization")
                || (bare.len() >= 32
                    && !uuid(bare)
                    && bare
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)));
            if secret {
                format!("[redacted]{}", &word[word.trim_end().len()..])
            } else {
                word.to_owned()
            }
        })
        .collect()
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let start = text
        .char_indices()
        .rev()
        .nth(400)
        .map(|(index, _)| index)
        .unwrap_or(0);
    redact(&text[start..])
}

fn compatible(program: &std::path::Path, client: &dyn JobClient) -> Result<(), String> {
    let output = Command::new(program)
        .args(client.help_args())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!(
                "Provider CLI `{}` was not found. Install it or check PATH.",
                program.display()
            ),
            std::io::ErrorKind::PermissionDenied => format!(
                "Provider CLI `{}` is not executable (permission denied).",
                program.display()
            ),
            _ => format!("Could not run `{}`: {error}", program.display()),
        })?;
    let help = String::from_utf8_lossy(&output.stdout);
    let missing: Vec<_> = client
        .required_flags()
        .iter()
        .filter(|flag| !help.contains(*flag))
        .collect();
    if !output.status.success() || !missing.is_empty() {
        return Err(format!(
            "Unsupported provider CLI: `{}` lacks {missing:?}. Update it; Factory does not fall back to unsafe flags.",
            program.display()
        ));
    }
    Ok(())
}

pub fn run(
    request: JobRequest,
    source: Option<std::path::PathBuf>,
    cancel: &AtomicBool,
    group: &Mutex<Option<i32>>,
    sender: &Sender<JobEvent>,
) -> JobOutcome {
    let client = request.provider.client().jobs();
    if let Err(error) = compatible(&request.program, client) {
        return JobOutcome::Failed(error);
    }
    if cancel.load(Ordering::SeqCst) {
        return JobOutcome::Cancelled;
    }
    let args = match client.args(&request) {
        Ok(args) => args,
        Err(error) => return JobOutcome::Failed(error),
    };
    let mut command = Command::new(&request.program);
    if let Some(home) = &request.isolated_home {
        let source = source.or_else(|| request.provider.client().home());
        match client.isolate(home, source) {
            Ok(environment) => command.envs(environment),
            Err(error) => return JobOutcome::Failed(error),
        };
    }
    // Lives until this job's process is gone, below.
    let _capture = match client.capture() {
        Some((variable, default)) => {
            let upstream = std::env::var(variable)
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| default.into());
            let log = request
                .schema
                .with_file_name(crate::clients::capture::REQUESTS);
            match crate::clients::capture::Capture::start(upstream, log) {
                Ok(capture) => {
                    command.env(variable, &capture.url);
                    Some(capture)
                }
                Err(error) => {
                    return JobOutcome::Failed(format!(
                        "Cannot start the request capture: {error}"
                    ));
                }
            }
        }
        None => None,
    };
    if request.role == JobRole::Implementer {
        // The only writable place besides the worktree.
        let temporary = request.schema.with_file_name("tmp");
        if let Err(error) = std::fs::create_dir_all(&temporary) {
            return JobOutcome::Failed(format!("Cannot create {}: {error}", temporary.display()));
        }
        command.env("TMPDIR", temporary);
    }
    let spawned = command
        .args(&args)
        .current_dir(&request.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return JobOutcome::Failed(format!("Could not start the provider: {error}")),
    };
    *group.lock().unwrap_or_else(|e| e.into_inner()) = i32::try_from(child.id()).ok();
    let _ = sender.send(JobEvent::Started {
        id: request.id.clone(),
        args,
    });
    let stdin = child.stdin.take();
    let prompt = request.prompt.into_bytes();
    std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&prompt);
        }
    });
    let overflow = Arc::new(AtomicBool::new(false));
    let stdout = child.stdout.take();
    let limit = request.max_output;
    let reader_overflow = Arc::clone(&overflow);
    // The raw stream, kept for the live transcript; bounded by `limit` like the parser.
    let mut events = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(request.schema.with_file_name(crate::clients::EVENTS))
        .ok();
    let reader = std::thread::spawn(move || {
        let mut parser = JobStream::default();
        let Some(mut stdout) = stdout else {
            return parser;
        };
        let mut total = 0usize;
        let mut buffer = [0u8; 8192];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    total += n;
                    if total > limit {
                        reader_overflow.store(true, Ordering::SeqCst);
                        break;
                    }
                    if let Some(file) = events.as_mut() {
                        let _ = file.write_all(&buffer[..n]);
                    }
                    parser.feed(client, &buffer[..n], MAX_LINE);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        parser.finish(client);
        parser
    });
    let stderr = child.stderr.take();
    let drain = std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut line = Vec::new();
        let mut attempts = Vec::new();
        if let Some(mut stderr) = stderr {
            let mut buffer = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                for byte in &buffer[..n] {
                    if *byte == b'\n' {
                        attempts.extend(client.log_tool_attempts(&String::from_utf8_lossy(&line)));
                        attempts.truncate(20);
                        line.clear();
                    } else if line.len() < 4096 {
                        line.push(*byte);
                    }
                }
                kept.extend_from_slice(&buffer[..n]);
                if kept.len() > STDERR_TAIL {
                    kept.drain(..kept.len() - STDERR_TAIL);
                }
            }
        }
        attempts.extend(client.log_tool_attempts(&String::from_utf8_lossy(&line)));
        (kept, attempts)
    });
    let started = Instant::now();
    let mut terminated: Option<Instant> = None;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        let stopping = cancel.load(Ordering::SeqCst) || overflow.load(Ordering::SeqCst);
        if !timed_out && started.elapsed() > request.timeout {
            timed_out = true;
        }
        if (stopping || timed_out) && terminated.is_none() {
            terminated = Some(Instant::now());
            signal_group(group, libc::SIGTERM);
        }
        if terminated.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            signal_group(group, libc::SIGKILL);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Descendants that outlived the provider still belong to this job.
    signal_group(group, libc::SIGKILL);
    *group.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let parser = reader.join().unwrap_or_default();
    let (stderr, attempts) = drain.join().unwrap_or_default();
    if cancel.load(Ordering::SeqCst) {
        return JobOutcome::Cancelled;
    }
    if timed_out {
        return JobOutcome::Failed(format!(
            "Timed out after {} s; the job was stopped.",
            request.timeout.as_secs()
        ));
    }
    if overflow.load(Ordering::SeqCst) || parser.oversized {
        return JobOutcome::Failed(format!(
            "Provider output exceeded the {} KiB limit; the job was stopped.",
            limit / 1024
        ));
    }
    let Some(status) = status else {
        return JobOutcome::Failed("Could not observe the provider's exit status.".into());
    };
    if !status.success() {
        let detail = parser
            .error
            .clone()
            .map(|e| redact(&e))
            .unwrap_or_else(|| tail(&stderr));
        let auth = detail.to_ascii_lowercase();
        let hint = if auth.contains("login") || auth.contains("auth") || auth.contains("401") {
            format!(
                " Sign in with `{}` in a terminal, then retry.",
                client.login()
            )
        } else {
            String::new()
        };
        return JobOutcome::Failed(format!("Provider exited with {status}: {detail}{hint}"));
    }
    if let Some(error) = parser.error {
        return JobOutcome::Failed(format!("Provider reported an error: {}", redact(&error)));
    }
    match (parser.completed, parser.message) {
        (true, Some(message)) if message.len() <= MAX_MESSAGE => JobOutcome::Completed {
            message,
            thread: parser.thread,
            tools: parser
                .tools
                .into_iter()
                .chain(attempts)
                .map(|t| redact(&t))
                .collect(),
        },
        (true, Some(_)) => JobOutcome::Failed("The final response exceeded 512 KiB.".into()),
        _ => JobOutcome::Failed(
            "The provider exited without a complete final response; the result is not counted."
                .into(),
        ),
    }
}

#[cfg(any(test, feature = "test-support"))]
/// A fake `codex` that answers `exec --help` and replays `body` for jobs.
pub fn fake_provider(directory: &std::path::Path, body: &str) -> std::path::PathBuf {
    use std::{fs, os::unix::fs::PermissionsExt};
    let path = directory.join("fake-codex");
    let script = format!(
        "#!/bin/sh\nif [ \"$2\" = \"--help\" ]; then echo '--json --output-schema --sandbox --ephemeral --skip-git-repo-check --disable'; exit 0; fi\n{body}\n"
    );
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::Provider;
    #[test]
    fn redact_hides_credentials_but_keeps_ids_and_layout() {
        let text = "auth sk-proj-abc123 failed\nAuthorization: Bearer eyJhbGciOi\n\
url?token=s3cr3t ghp_0123456789abcdefghijABCDEFGHIJ012345 \
thread 3f1c2d4e-5a6b-4c7d-8e9f-0a1b2c3d4e5f not found\u{1b}[2J";
        let out = redact(text);
        for secret in ["sk-proj-abc123", "eyJhbGciOi", "s3cr3t", "ghp_0123456789"] {
            assert!(!out.contains(secret), "{secret} leaked: {out}");
        }
        assert!(
            out.contains("3f1c2d4e-5a6b-4c7d-8e9f-0a1b2c3d4e5f"),
            "{out}"
        );
        assert!(out.contains("failed\n"), "line breaks kept: {out}");
        assert!(!out.contains('\u{1b}'), "control characters removed: {out}");
    }
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    fn request(program: PathBuf, directory: &std::path::Path) -> JobRequest {
        JobRequest {
            id: "job-1".into(),
            role: JobRole::Reviewer,
            provider: Provider::Codex,
            program,
            cwd: directory.into(),
            prompt: "prompt".into(),
            schema: directory.join("schema.json"),
            model: None,
            effort: None,
            timeout: Duration::from_secs(10),
            max_output: 64 * 1024,
            isolated_home: None,
        }
    }
    fn finish(jobs: &mut Jobs) -> JobOutcome {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            for event in jobs.poll() {
                if let JobEvent::Finished { outcome, .. } = event {
                    return outcome;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("job did not finish");
    }
    fn temp() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "fleetui-jobs-{}",
            crate::contracts::new_id().unwrap()
        ));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn success_requires_clean_exit_completed_turn_and_final_message() {
        let _serial = crate::contracts::process_test_lock();
        let directory = temp();
        let ok = fake_provider(
            &directory,
            "cat > \"$PWD/stdin.txt\"\necho '{\"type\":\"thread.started\",\"thread_id\":\"t\"}'\necho '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"done\"}}' >&1\necho noise >&2\necho '{\"type\":\"turn.completed\"}'",
        );
        let mut jobs = Jobs::default();
        jobs.start(request(ok, &directory));
        assert_eq!(
            finish(&mut jobs),
            JobOutcome::Completed {
                message: "done".into(),
                thread: Some("t".into()),
                tools: Vec::new(),
            }
        );
        assert_eq!(
            fs::read_to_string(directory.join("stdin.txt")).unwrap(),
            "prompt"
        );
        // The stream is kept for the live transcript.
        assert_eq!(
            crate::clients::transcript(
                Provider::Codex.client().jobs(),
                &directory.join(crate::clients::EVENTS),
                1024,
                false
            ),
            ["● thread t", "▸ done", "■ turn completed"]
        );
        // Exit 0 without a final message is a failure.
        let missing = fake_provider(&directory, "echo '{\"type\":\"turn.completed\"}'");
        jobs.start(request(missing, &directory));
        assert!(matches!(finish(&mut jobs), JobOutcome::Failed(_)));
        // A final message with a nonzero exit is a failure.
        let crash = fake_provider(
            &directory,
            "echo '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"x\"}}'\necho '{\"type\":\"turn.completed\"}'\necho 'auth failed token=abc' >&2\nexit 3",
        );
        jobs.start(request(crash, &directory));
        match finish(&mut jobs) {
            JobOutcome::Failed(message) => {
                assert!(message.contains("exit status: 3"), "{message}");
                assert!(!message.contains("abc"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancel_timeout_oversize_and_unsupported_cli_are_reported() {
        let _serial = crate::contracts::process_test_lock();
        let directory = temp();
        let slow = fake_provider(&directory, "sleep 30 & wait");
        let mut jobs = Jobs::default();
        jobs.start(request(slow.clone(), &directory));
        let started = Instant::now();
        while jobs.poll().is_empty() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        jobs.cancel("job-1");
        assert_eq!(finish(&mut jobs), JobOutcome::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(jobs.active(), 0);

        let mut timed = request(slow, &directory);
        timed.timeout = Duration::from_millis(200);
        jobs.start(timed);
        assert!(matches!(finish(&mut jobs), JobOutcome::Failed(m) if m.contains("Timed out")));

        let loud = fake_provider(&directory, "yes '{\"type\":\"x\"}'");
        jobs.start(request(loud, &directory));
        assert!(matches!(finish(&mut jobs), JobOutcome::Failed(m) if m.contains("limit")));

        let old = directory.join("old-codex");
        fs::write(&old, "#!/bin/sh\necho 'usage: codex exec'\n").unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o700)).unwrap();
        jobs.start(request(old, &directory));
        assert!(matches!(finish(&mut jobs), JobOutcome::Failed(m) if m.contains("Unsupported")));

        jobs.start(request(directory.join("missing"), &directory));
        assert!(matches!(finish(&mut jobs), JobOutcome::Failed(m) if m.contains("not found")));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn isolated_home_links_only_the_login_and_is_removed_after_the_job() {
        let _serial = crate::contracts::process_test_lock();
        let directory = temp();
        let source = directory.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("auth.json"), "{}").unwrap();
        fs::write(source.join("AGENTS.md"), "global").unwrap();
        fs::write(
            source.join("config.toml"),
            "model = \"m\"\n[mcp_servers.x]\n",
        )
        .unwrap();
        let program = fake_provider(
            &directory,
            "echo \"$CODEX_HOME|$(readlink \"$CODEX_HOME/auth.json\")|$(ls -A \"$CODEX_HOME\" | tr '\\n' ,)|$(cat \"$CODEX_HOME/config.toml\")\" > \"$PWD/seen\"\necho '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"x\"}}'\necho '{\"type\":\"turn.completed\"}'",
        );
        let mut jobs = Jobs::with_source_home(source.clone());
        let mut isolated = request(program.clone(), &directory);
        let home = directory.join("job/codex-home");
        isolated.isolated_home = Some(home.clone());
        jobs.start(isolated);
        assert!(matches!(finish(&mut jobs), JobOutcome::Completed { .. }));
        let seen = fs::read_to_string(directory.join("seen")).unwrap();
        let parts: Vec<&str> = seen.trim().split('|').collect();
        assert_eq!(parts[0], home.to_string_lossy());
        assert_eq!(parts[1], source.join("auth.json").to_string_lossy());
        assert_eq!(parts[2], "auth.json,config.toml,");
        assert_eq!(parts[3], "model = \"m\"");
        assert!(!home.exists(), "removed after the job");
        // Without a login there is an explicit error, not a guessed success.
        fs::remove_file(source.join("auth.json")).unwrap();
        let mut isolated = request(program, &directory);
        isolated.isolated_home = Some(home);
        jobs.start(isolated);
        assert!(matches!(finish(&mut jobs), JobOutcome::Failed(m) if m.contains("codex login")));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shutdown_kills_every_owned_job() {
        let _serial = crate::contracts::process_test_lock();
        let directory = temp();
        let slow = fake_provider(&directory, "echo $$ >> \"$PWD/pids\"\nsleep 30");
        let mut jobs = Jobs::default();
        for id in ["a", "b"] {
            let mut r = request(slow.clone(), &directory);
            r.id = id.into();
            jobs.start(r);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while fs::read_to_string(directory.join("pids"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
            < 2
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let events = jobs.shutdown(Duration::from_secs(5));
        assert_eq!(jobs.active(), 0);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e,
                    JobEvent::Finished {
                        outcome: JobOutcome::Cancelled,
                        ..
                    }
                ))
                .count(),
            2
        );
        for pid in fs::read_to_string(directory.join("pids")).unwrap().lines() {
            let pid: i32 = pid.trim().parse().unwrap();
            // SAFETY: signal 0 only checks for existence.
            assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "{pid} still running");
        }
        fs::remove_dir_all(directory).unwrap();
    }
}
