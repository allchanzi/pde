//! One implementation task: its own git worktree, a bounded agent run, the
//! plan's verification commands, a commit, and later the merge the user asked
//! for. Runs off the UI thread and changes the user's checkout only through
//! `git merge --ff-only` of the exact commit that was verified.
use super::jobs::{self, redact};
use crate::contracts::workflow::{
    JobEvent, JobOutcome, TaskGit, TaskOutcome, TaskRequest, TaskRun, TaskStep,
};
use std::{
    collections::VecDeque,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

const GIT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const KEPT_OUTPUT: usize = 256 * 1024;
/// Verification output shown to the agent and stored with the task.
const LOG: usize = 6 * 1024;

/// What a job thread shares with its owner.
pub struct Context<'a> {
    pub source: Option<PathBuf>,
    pub cancel: &'a AtomicBool,
    pub group: &'a Mutex<Option<i32>>,
    pub sender: &'a Sender<JobEvent>,
}

/// Why a step ended early.
enum Stop {
    Cancelled,
    Failed(String, String),
    Kept(String),
}
type Step<T> = Result<T, Stop>;

fn failed<T>(error: impl Into<String>) -> Step<T> {
    Err(Stop::Failed(error.into(), String::new()))
}

struct Output {
    success: bool,
    stdout: String,
    stderr: String,
}

/// Drain a pipe, keeping its tail.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut kept = VecDeque::new();
        let mut buffer = [0u8; 8192];
        if let Some(mut pipe) = pipe {
            while let Ok(n) = pipe.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                kept.extend(&buffer[..n]);
                let excess = kept.len().saturating_sub(KEPT_OUTPUT);
                kept.drain(..excess);
            }
        }
        String::from_utf8_lossy(kept.make_contiguous()).into_owned()
    })
}

impl Context<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    /// Run `command` in its own process group until it exits, times out or the
    /// task is cancelled. Nothing it started outlives it.
    fn run(&self, command: &mut Command, timeout: Duration) -> Step<Output> {
        if self.cancelled() {
            return Err(Stop::Cancelled);
        }
        let name = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| Stop::Failed(format!("Could not run `{name}`: {e}"), String::new()))?;
        *self.group.lock().unwrap_or_else(|e| e.into_inner()) = i32::try_from(child.id()).ok();
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let started = Instant::now();
        let mut stopping: Option<Instant> = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => break None,
            }
            if stopping.is_none() && (self.cancelled() || started.elapsed() > timeout) {
                stopping = Some(Instant::now());
                jobs::signal_group(self.group, libc::SIGTERM);
            }
            if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                jobs::signal_group(self.group, libc::SIGKILL);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        jobs::signal_group(self.group, libc::SIGKILL);
        *self.group.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let stdout = stdout.join().unwrap_or_default();
        let mut stderr = stderr.join().unwrap_or_default();
        if self.cancelled() {
            return Err(Stop::Cancelled);
        }
        if stopping.is_some() {
            stderr.push_str(&format!("\nTimed out after {} s.", timeout.as_secs()));
        }
        Ok(Output {
            success: stopping.is_none() && status.is_some_and(|s| s.success()),
            stdout,
            stderr,
        })
    }
    fn progress(&self, id: &str, text: impl Into<String>) {
        let _ = self.sender.send(JobEvent::Progress {
            id: id.into(),
            text: text.into(),
        });
    }
}

/// `git` for `directory`, unaffected by the variables of a surrounding git hook.
fn git(directory: &Path) -> Command {
    let mut command = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_PREFIX",
    ] {
        command.env_remove(name);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .current_dir(directory);
    command
}

fn last(text: &str, limit: usize) -> String {
    let text = text.trim();
    let mut start = text.len().saturating_sub(limit);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    redact(&text[start..])
}

struct Runner<'a> {
    context: &'a Context<'a>,
    id: &'a str,
    place: &'a TaskGit,
}

impl Runner<'_> {
    fn checked(&self, command: &mut Command) -> Step<String> {
        let shown = command
            .get_args()
            .map(|a| a.to_string_lossy())
            .filter(|a| !a.starts_with("--git-dir") && !a.starts_with("--work-tree"))
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        let output = self.context.run(command, GIT_TIMEOUT)?;
        if output.success {
            return Ok(output.stdout.trim_end_matches('\n').to_owned());
        }
        failed(format!(
            "git {shown} failed: {}",
            last(&format!("{}\n{}", output.stdout, output.stderr), 600)
        ))
    }
    fn project(&self, args: &[&str]) -> Step<String> {
        self.checked(git(&self.place.project).args(args))
    }
    fn passes(&self, command: &mut Command) -> Step<bool> {
        Ok(self.context.run(command, GIT_TIMEOUT)?.success)
    }
    /// The worktree's own git directory, found from the repository. The `.git`
    /// file inside the worktree is not trusted: an agent can write there.
    fn git_dir(&self) -> Step<PathBuf> {
        let common = self.project(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let name = self.place.worktree.file_name().unwrap_or_default();
        let directory = Path::new(&common).join("worktrees").join(name);
        if !directory.join("HEAD").is_file() {
            return failed(format!(
                "{} is not a worktree of this repository. Discard the task and run it again.",
                self.place.worktree.display()
            ));
        }
        Ok(directory)
    }
    fn tree_command(&self, args: &[&str]) -> Step<Command> {
        let mut command = git(&self.place.worktree);
        command
            .arg(format!("--git-dir={}", self.git_dir()?.display()))
            .arg(format!("--work-tree={}", self.place.worktree.display()))
            .args(args);
        Ok(command)
    }
    fn tree(&self, args: &[&str]) -> Step<String> {
        self.checked(&mut self.tree_command(args)?)
    }
    /// The commit the checkout is on, if it is on the branch the plan was made for.
    fn head(&self) -> Step<String> {
        let branch = self.project(&["symbolic-ref", "--short", "HEAD"])?;
        if branch != self.place.target {
            return Err(Stop::Kept(format!(
                "The checkout is on {branch}; this plan belongs to {}. Switch back first.",
                self.place.target
            )));
        }
        self.project(&["rev-parse", "HEAD"])
    }
    /// The project inside the worktree; it may be a subdirectory of the repository.
    fn cwd(&self) -> Step<PathBuf> {
        Ok(self
            .place
            .worktree
            .join(self.project(&["rev-parse", "--show-prefix"])?))
    }
    /// Run the verification commands; `Some(log)` describes the first failure.
    fn verify(&self, commands: &[String], timeout: Duration) -> Step<Option<String>> {
        let cwd = self.cwd()?;
        for (index, command) in commands.iter().enumerate() {
            self.context.progress(
                self.id,
                format!("verifying {}/{}: {command}", index + 1, commands.len()),
            );
            let mut shell = Command::new("sh");
            shell
                .arg("-c")
                .arg(format!("exec 2>&1\n{command}"))
                .current_dir(&cwd);
            for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
                shell.env_remove(name);
            }
            let output = self.context.run(&mut shell, timeout)?;
            if !output.success {
                return Ok(Some(format!(
                    "$ {command}\n{}",
                    last(&format!("{}{}", output.stdout, output.stderr), LOG)
                )));
            }
        }
        // The committed tree must be the tree that passed.
        let changed = self.tree(&["diff", "--name-only"])?;
        Ok((!changed.is_empty()).then(|| {
            format!(
                "The verification commands changed tracked files; keep or prevent it:\n{changed}"
            )
        }))
    }
    /// Remove files verification left behind; the agent's own files are staged.
    fn clean(&self) -> Step<()> {
        self.tree(&["clean", "-fdq"]).map(|_| ())
    }

    fn implement(&self, run: &TaskRun) -> Step<TaskOutcome> {
        let head = self.head()?;
        if !self.place.worktree.exists() {
            self.context.progress(self.id, "creating the worktree");
            let worktree = self.place.worktree.to_string_lossy();
            self.project(&[
                "worktree",
                "add",
                "-q",
                "-b",
                &self.place.branch,
                &worktree,
                &head,
            ])?;
        }
        let mut job = run.job.clone();
        job.cwd = self.cwd()?;
        let prompt = job.prompt.clone();
        let mut feedback = run.feedback.clone();
        let mut log = String::new();
        for attempt in 1..=run.attempts {
            self.context.progress(
                self.id,
                format!("agent working (attempt {attempt}/{})", run.attempts),
            );
            job.prompt = match &feedback {
                Some(log) => format!(
                    "{prompt}\nYour earlier changes are in this worktree. Verification failed; fix the cause:\n\n{log}\n"
                ),
                None => prompt.clone(),
            };
            let outcome = jobs::run(
                job.clone(),
                self.context.source.clone(),
                self.context.cancel,
                self.context.group,
                self.context.sender,
            );
            let message = match outcome {
                JobOutcome::Completed { message, .. } => message,
                JobOutcome::Failed(error) => return Err(Stop::Failed(error, log)),
                JobOutcome::Cancelled => return Err(Stop::Cancelled),
            };
            let answer: serde_json::Value = serde_json::from_str(&message).unwrap_or_default();
            let text = |key: &str| answer[key].as_str().unwrap_or("").trim().to_owned();
            if !text("blocked").is_empty() {
                return failed(format!(
                    "The agent stopped: {}",
                    last(&text("blocked"), 2000)
                ));
            }
            self.tree(&["add", "-A"])?;
            let base = self.tree(&["merge-base", "HEAD", &head])?;
            if self.passes(&mut self.tree_command(&["diff", "--cached", "--quiet", &base])?)? {
                return failed("The agent finished without changing any file.");
            }
            let document = job.cwd.join(&run.document);
            if !self.passes(&mut self.tree_command(&[
                "diff",
                "--cached",
                "--quiet",
                &base,
                "--",
                &document.to_string_lossy(),
            ])?)? {
                return failed(format!("The agent edited the approved {}.", run.document));
            }
            let failure = self.verify(&run.verify, run.verify_timeout)?;
            self.clean()?;
            let Some(failure) = failure else {
                if !self.passes(&mut self.tree_command(&["diff", "--cached", "--quiet"])?)? {
                    self.tree(&["commit", "-q", "-m", &run.commit_message])?;
                }
                return Ok(TaskOutcome::Verified {
                    commit: self.tree(&["rev-parse", "HEAD"])?,
                    summary: Some(last(&text("summary"), 2000)),
                });
            };
            log = failure.clone();
            feedback = Some(failure);
        }
        Err(Stop::Failed(
            format!(
                "Verification still fails after {} attempt(s).",
                run.attempts
            ),
            log,
        ))
    }

    fn integrate(&self, commit: &str, verify: &[String], timeout: Duration) -> Step<TaskOutcome> {
        let head = self.head()?;
        if self.tree(&["rev-parse", "HEAD"])? != commit
            || !self.tree(&["status", "--porcelain"])?.is_empty()
        {
            return Err(Stop::Kept(
                "The worktree changed after it was verified. Run the task again to verify it."
                    .into(),
            ));
        }
        if self.passes(git(&self.place.project).args([
            "merge-base",
            "--is-ancestor",
            &head,
            commit,
        ]))? {
            // Exactly the verified tree; git refuses to overwrite local edits.
            if let Err(stop) = self.project(&["merge", "--ff-only", "-q", commit]) {
                return Err(match stop {
                    Stop::Failed(error, _) => Stop::Kept(error),
                    other => other,
                });
            }
            let worktree = self.place.worktree.to_string_lossy();
            let removed = self
                .project(&["worktree", "remove", &worktree])
                .and_then(|_| self.project(&["branch", "-d", &self.place.branch]));
            return Ok(TaskOutcome::Merged {
                note: match removed {
                    Err(Stop::Failed(error, _)) => Some(error),
                    _ => None,
                },
            });
        }
        self.context
            .progress(self.id, format!("updating from {}", self.place.target));
        if let Err(stop) = self.tree(&["merge", "-q", "--no-edit", &head]) {
            let conflicts = self.tree(&["diff", "--name-only", "--diff-filter=U"])?;
            let _ = self.tree(&["merge", "--abort"]);
            return match stop {
                Stop::Failed(..) if !conflicts.is_empty() => failed(format!(
                    "Conflicts with {}: {}. Discard the task and run it again from the current code.",
                    self.place.target,
                    conflicts.replace('\n', ", ")
                )),
                other => Err(other),
            };
        }
        let failure = self.verify(verify, timeout)?;
        self.clean()?;
        match failure {
            Some(log) => Err(Stop::Failed(
                format!("Verification fails with the current {}.", self.place.target),
                log,
            )),
            None => Ok(TaskOutcome::Verified {
                commit: self.tree(&["rev-parse", "HEAD"])?,
                summary: None,
            }),
        }
    }

    fn discard(&self) -> Step<TaskOutcome> {
        if self.place.worktree.exists() {
            let worktree = self.place.worktree.to_string_lossy();
            self.project(&["worktree", "remove", "--force", &worktree])?;
        }
        let branch = format!("refs/heads/{}", self.place.branch);
        if self
            .passes(git(&self.place.project).args(["show-ref", "--quiet", "--verify", &branch]))?
        {
            self.project(&["branch", "-D", &self.place.branch])?;
        }
        Ok(TaskOutcome::Discarded)
    }
}

pub fn run(request: &TaskRequest, context: &Context<'_>) -> TaskOutcome {
    let runner = Runner {
        context,
        id: &request.id,
        place: &request.place,
    };
    let result = match &request.step {
        TaskStep::Run(run) => runner.implement(run),
        TaskStep::Integrate {
            commit,
            verify,
            verify_timeout,
        } => runner.integrate(commit, verify, *verify_timeout),
        TaskStep::Discard => runner.discard(),
    };
    match result {
        Ok(outcome) => outcome,
        Err(Stop::Cancelled) => TaskOutcome::Cancelled,
        Err(Stop::Failed(error, log)) => TaskOutcome::Failed { error, log },
        Err(Stop::Kept(reason)) => TaskOutcome::Kept(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::super::jobs::{Jobs, fake_provider};
    use super::*;
    use crate::{
        clients::Provider,
        contracts::workflow::{JobRequest, JobRole},
    };
    use std::fs;

    struct Repo {
        root: PathBuf,
        program: PathBuf,
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    impl Repo {
        /// A repository with one commit and an agent that runs `body` in its worktree.
        fn new(body: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "fleetui-task-{}",
                crate::contracts::new_id().unwrap()
            ));
            fs::create_dir_all(root.join("project/docs")).unwrap();
            let root = root.canonicalize().unwrap();
            let answer = r#"[ -n "$msg" ] || msg='"{\"summary\":\"did it\",\"blocked\":\"\"}"'
printf '%s\n' "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":$msg}}"
echo '{"type":"turn.completed"}'"#;
            let program = fake_provider(
                &root,
                &format!("cat >> '{}/prompts'\n{body}\n{answer}", root.display()),
            );
            let repo = Self { root, program };
            fs::write(repo.project().join("docs/plan.md"), "plan\n").unwrap();
            fs::write(repo.project().join("a.txt"), "one\n").unwrap();
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.email", "t@example.invalid"]);
            repo.git(&["config", "user.name", "T"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            repo.git(&["add", "-A"]);
            repo.git(&["commit", "-q", "-m", "init"]);
            repo
        }
        fn project(&self) -> PathBuf {
            self.root.join("project")
        }
        fn git(&self, args: &[&str]) -> String {
            let output = git(&self.project()).args(args).output().unwrap();
            assert!(output.status.success(), "{args:?} {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }
        fn place(&self, name: &str) -> TaskGit {
            TaskGit {
                project: self.project(),
                worktree: self.root.join("worktrees").join(name),
                branch: format!("fleetui/{name}"),
                target: "main".into(),
            }
        }
        fn step(&self, name: &str, step: TaskStep) -> TaskOutcome {
            let mut jobs = Jobs::default();
            jobs.start_task(TaskRequest {
                id: "run".into(),
                place: self.place(name),
                step,
            });
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                for event in jobs.poll() {
                    if let JobEvent::TaskFinished { outcome, .. } = event {
                        return outcome;
                    }
                }
                assert!(Instant::now() < deadline, "task did not finish");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        fn task(&self, verify: &str) -> TaskStep {
            let mut job = JobRequest::sample(Provider::Codex, JobRole::Implementer);
            job.program = self.program.clone();
            job.schema = self.root.join("job/schema.json");
            job.timeout = Duration::from_secs(10);
            job.max_output = 64 * 1024;
            TaskStep::Run(Box::new(TaskRun {
                job,
                document: "docs/plan.md".into(),
                verify: vec![verify.into()],
                verify_timeout: Duration::from_secs(10),
                commit_message: "Do it".into(),
                attempts: 2,
                feedback: None,
            }))
        }
        fn merge(&self, commit: &str, verify: &str) -> TaskStep {
            TaskStep::Integrate {
                commit: commit.into(),
                verify: vec![verify.into()],
                verify_timeout: Duration::from_secs(10),
            }
        }
    }
    fn verified(outcome: TaskOutcome) -> String {
        match outcome {
            TaskOutcome::Verified { commit, .. } => commit,
            other => panic!("{other:?}"),
        }
    }
    fn error(outcome: TaskOutcome) -> String {
        match outcome {
            TaskOutcome::Failed { error, log } => format!("{error}\n{log}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn verified_work_reaches_the_checkout_only_through_an_explicit_merge() {
        let _serial = crate::contracts::process_test_lock();
        let repo = Repo::new("echo new > b.txt");
        fs::write(repo.project().join("a.txt"), "local edit\n").unwrap();
        // Verification leaves an artifact that must not be committed.
        let verify = "test -f b.txt && touch artifact";
        let commit = verified(repo.step("t1", repo.task(verify)));
        assert!(!repo.project().join("b.txt").exists());
        assert_eq!(repo.git(&["rev-list", "--count", "main"]), "1");
        assert_eq!(repo.git(&["diff", "--name-only", "main", &commit]), "b.txt");
        assert_eq!(
            repo.step("t1", repo.merge(&commit, verify)),
            TaskOutcome::Merged { note: None }
        );
        assert_eq!(repo.git(&["rev-parse", "main"]), commit);
        assert_eq!(
            fs::read_to_string(repo.project().join("a.txt")).unwrap(),
            "local edit\n"
        );
        assert!(!repo.place("t1").worktree.exists());
        assert_eq!(repo.git(&["branch", "--list", "fleetui/*"]), "");
    }

    #[test]
    fn failed_verification_is_returned_to_the_agent_and_limited() {
        let _serial = crate::contracts::process_test_lock();
        let repo = Repo::new("if [ -f b.txt ]; then echo good > b.txt; else echo bad > b.txt; fi");
        let check = "cat b.txt; grep -q good b.txt";
        verified(repo.step("t1", repo.task(check)));
        let prompts = fs::read_to_string(repo.root.join("prompts")).unwrap();
        assert!(prompts.contains("Verification failed") && prompts.contains("bad"));
        let message = error(repo.step("t2", repo.task("echo NOPE; exit 1")));
        assert!(message.contains("after 2 attempt(s)") && message.contains("NOPE"));
        // The work stays for inspection until it is discarded.
        assert!(repo.place("t2").worktree.join("b.txt").exists());
        assert_eq!(repo.step("t2", TaskStep::Discard), TaskOutcome::Discarded);
        assert!(!repo.place("t2").worktree.exists());
        assert_eq!(
            repo.git(&["branch", "--list", "fleetui/*", "--format=%(refname:short)"]),
            "fleetui/t1"
        );
    }

    #[test]
    fn a_moved_target_is_verified_again_and_conflicts_never_touch_the_checkout() {
        let _serial = crate::contracts::process_test_lock();
        let repo = Repo::new("echo task > a.txt; echo x > b.txt");
        let verify = "test ! -f broken";
        let commit = verified(repo.step("t1", repo.task(verify)));
        fs::write(repo.project().join("c.txt"), "c\n").unwrap();
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "other"]);
        // First confirmation only updates and verifies; the second one merges.
        let updated = verified(repo.step("t1", repo.merge(&commit, verify)));
        assert_ne!(updated, commit);
        assert!(!repo.project().join("b.txt").exists());
        assert!(matches!(
            repo.step("t1", repo.merge(&commit, verify)),
            TaskOutcome::Kept(_)
        ));
        // Local edits that the merge would overwrite are kept.
        fs::write(repo.project().join("a.txt"), "mine\n").unwrap();
        assert!(matches!(
            repo.step("t1", repo.merge(&updated, verify)),
            TaskOutcome::Kept(_)
        ));
        assert_eq!(
            fs::read_to_string(repo.project().join("a.txt")).unwrap(),
            "mine\n"
        );
        repo.git(&["commit", "-q", "-am", "conflicting"]);
        let before = repo.git(&["rev-parse", "main"]);
        let message = error(repo.step("t1", repo.merge(&updated, verify)));
        assert!(message.contains("Conflicts with main: a.txt"), "{message}");
        assert_eq!(repo.git(&["rev-parse", "main"]), before);
        assert_eq!(repo.git(&["status", "--porcelain"]), "");
        // Another branch is never merged into by accident.
        repo.git(&["checkout", "-q", "-b", "elsewhere"]);
        assert!(matches!(
            repo.step("t1", repo.merge(&updated, verify)),
            TaskOutcome::Kept(m) if m.contains("elsewhere")
        ));
    }

    #[test]
    fn blocked_empty_and_document_edits_fail_and_a_replaced_git_file_is_ignored() {
        let _serial = crate::contracts::process_test_lock();
        let repo = Repo::new("true");
        assert!(error(repo.step("t1", repo.task("true"))).contains("without changing"));
        let repo = Repo::new("echo x >> docs/plan.md");
        assert!(error(repo.step("t1", repo.task("true"))).contains("edited the approved"));
        let repo = Repo::new(r#"msg='"{\"summary\":\"\",\"blocked\":\"plan is wrong\"}"'"#);
        assert!(error(repo.step("t1", repo.task("true"))).contains("plan is wrong"));
        // An agent pointing `.git` elsewhere does not redirect FleetUI's git.
        let repo =
            Repo::new("git init -q ../other; echo 'gitdir: ../other/.git' > .git; echo x > b.txt");
        let commit = verified(repo.step("t1", repo.task("true")));
        assert_eq!(repo.git(&["diff", "--name-only", "main", &commit]), "b.txt");
    }

    #[test]
    fn a_running_task_can_be_cancelled() {
        let _serial = crate::contracts::process_test_lock();
        let repo = Repo::new("echo x > b.txt");
        let mut jobs = Jobs::default();
        jobs.start_task(TaskRequest {
            id: "run".into(),
            place: repo.place("t1"),
            step: repo.task("touch started; sleep 30"),
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        let marker = repo.place("t1").worktree.join("started");
        while !marker.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let events = jobs.shutdown(Duration::from_secs(5));
        assert!(events.iter().any(|e| matches!(
            e,
            JobEvent::TaskFinished {
                outcome: TaskOutcome::Cancelled,
                ..
            }
        )));
        assert_eq!(jobs.active(), 0);
    }
}
