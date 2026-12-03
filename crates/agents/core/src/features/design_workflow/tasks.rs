//! Implementation of the approved plan as separate tasks. A read-only planner
//! proposes them; the user starts, merges or discards each one.
use super::{
    engine::{Effect, Engine, id},
    model::*,
    prompts,
    store::{self, Result},
};
use crate::contracts::{
    now,
    workflow::{
        JobEvent, JobRequest, JobRole, TaskGit, TaskOutcome, TaskRequest, TaskRun, TaskStep,
    },
};
use std::time::Duration;

const PLANNER_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const IMPLEMENTER_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
/// Agent runs per start: the first one and one repair.
const ATTEMPTS: u32 = 2;
const MAX_RUNNING: usize = 3;

impl Engine {
    /// Ask the planner to split the approved revision. Explicit only.
    pub fn plan_tasks(&mut self) -> Result<()> {
        let revision = self.implementable()?.revision;
        self.no_open_worktrees("planning again")?;
        target_branch(self.store.project())?;
        let role = self.load_roles()?.planner;
        let role = self.resolve_role(&role);
        let document = self.revision_text(revision)?;
        let workflow = self.wf()?;
        let done: Vec<&str> = workflow
            .split
            .iter()
            .flat_map(|s| &s.tasks)
            .filter(|t| t.state == TaskState::Merged)
            .map(|t| t.title.as_str())
            .collect();
        let prompt = prompts::planner(&workflow.document, &document, &done);
        let job = id()?;
        let schema = self.write_schema(&job, prompts::planner_schema())?;
        store::atomic_write(
            &schema.with_file_name(crate::clients::PROMPT),
            prompt.as_bytes(),
            0o600,
        )?;
        let request = JobRequest {
            id: job.clone(),
            role: JobRole::Author,
            provider: role.provider(),
            program: self.program(role.provider()),
            cwd: self.store.project().to_path_buf(),
            prompt,
            schema,
            model: role.model.clone(),
            effort: role.effort.clone(),
            timeout: PLANNER_TIMEOUT,
            max_output: MAX_OUTPUT,
            isolated_home: None,
        };
        self.wf_mut()?.author_jobs.push(AuthorJob {
            id: job,
            kind: AuthorKind::Split,
            base_revision: Some(revision),
            feedback: None,
            state: JobState::Queued,
            error: None,
            result: None,
            args: Vec::new(),
            created: now(),
            finished: None,
            role,
            tools: Vec::new(),
        });
        self.save()?;
        self.effects.push(Effect::Start(request));
        Ok(())
    }
    /// Store a planner's answer as the current tasks.
    pub fn save_split(&mut self, message: &str) -> Result<String> {
        let tasks = prompts::parse_split(message)?;
        let target = target_branch(self.store.project())?;
        let approval = self
            .wf()?
            .approvals
            .last()
            .ok_or("There is no approval.")?
            .clone();
        let count = tasks.len();
        let split = Split {
            id: id()?,
            approval: approval.id,
            revision: approval.revision,
            target,
            created: now(),
            tasks,
        };
        self.wf_mut()?.split = Some(split);
        Ok(format!("{count} task(s)"))
    }
    /// Refuse `action` while a task still owns a worktree.
    pub fn no_open_worktrees(&self, action: &str) -> Result<()> {
        let open: Vec<String> = self
            .workflow
            .iter()
            .filter_map(|w| w.split.as_ref())
            .flat_map(|s| &s.tasks)
            .filter(|t| t.worktree)
            .map(|t| t.number.to_string())
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        Err(format!(
            "Merge or discard the open task(s) {} before {action}.",
            open.join(", ")
        ))
    }
    pub fn task(&self, number: u32) -> Result<(&Split, &Task)> {
        let split = self.wf()?.split.as_ref().ok_or("There are no tasks yet.")?;
        let task = split
            .tasks
            .iter()
            .find(|t| t.number == number)
            .ok_or("Unknown task.")?;
        Ok((split, task))
    }
    fn task_mut(&mut self, number: u32) -> Result<&mut Task> {
        self.wf_mut()?
            .split
            .iter_mut()
            .flat_map(|s| &mut s.tasks)
            .find(|t| t.number == number)
            .ok_or_else(|| "Unknown task.".into())
    }
    fn place(&self, number: u32) -> Result<TaskGit> {
        let (split, task) = self.task(number)?;
        let name = format!("{}-{number}", &split.id[..8]);
        Ok(TaskGit {
            project: self.store.project().to_path_buf(),
            worktree: self.store.worktrees_dir(&self.wf()?.id)?.join(&name),
            branch: format!("fleetui/{name}-{}", store::safe_name(&task.title)),
            target: split.target.clone(),
        })
    }
    /// Whether the task can run now: new, or again after it did not succeed.
    pub fn runnable(&self, number: u32) -> Result<()> {
        let (split, task) = self.task(number)?;
        match task.state {
            TaskState::Running => return Err("The task is running.".into()),
            TaskState::Verified => {
                return Err("The task is verified: merge or discard it.".into());
            }
            TaskState::Merged => return Err("The task is merged.".into()),
            _ => {}
        }
        match self.approval() {
            Some((approval, true)) if approval.id == split.approval => {}
            _ => {
                return Err(
                    "The plan these tasks came from is not the current approval. Approve the document and plan again."
                        .into(),
                );
            }
        }
        let waiting: Vec<String> = task
            .depends
            .iter()
            .filter(|d| {
                !split
                    .tasks
                    .iter()
                    .any(|t| t.number == **d && t.state == TaskState::Merged)
            })
            .map(u32::to_string)
            .collect();
        if !waiting.is_empty() {
            return Err(format!("Merge task(s) {} first.", waiting.join(", ")));
        }
        if split.tasks.iter().filter(|t| t.state.active()).count() >= MAX_RUNNING {
            return Err(format!("At most {MAX_RUNNING} tasks run at once."));
        }
        Ok(())
    }
    pub fn run_task(&mut self, number: u32) -> Result<()> {
        self.refresh_live();
        self.runnable(number)?;
        let role = self.load_roles()?.implementer;
        let role = self.resolve_role(&role);
        let place = self.place(number)?;
        let (split, task) = self.task(number)?;
        let document = self.revision_text(split.revision)?;
        let workflow = self.wf()?;
        let approval = workflow
            .approvals
            .last()
            .ok_or("There is no approval.")?
            .clone();
        let prompt = prompts::implementer(&workflow.document, &document, &approval, task);
        let commit_message = format!(
            "{}\n\nTask {number} of {} v{} ({}).",
            task.title,
            workflow.document,
            split.revision,
            &approval.digest[..12.min(approval.digest.len())]
        );
        let verify = task.verify.clone();
        let feedback = (task.worktree && !task.log.is_empty()).then(|| task.log.clone());
        let document = workflow.document.clone();
        let run = id()?;
        let schema = self.write_schema(&run, prompts::implementer_schema())?;
        store::atomic_write(
            &schema.with_file_name(crate::clients::PROMPT),
            prompt.as_bytes(),
            0o600,
        )?;
        let job = JobRequest {
            id: run.clone(),
            role: JobRole::Implementer,
            provider: role.provider(),
            program: self.program(role.provider()),
            cwd: place.worktree.clone(),
            prompt,
            schema,
            model: role.model.clone(),
            effort: role.effort.clone(),
            timeout: IMPLEMENTER_TIMEOUT,
            max_output: MAX_OUTPUT,
            isolated_home: None,
        };
        let task = self.task_mut(number)?;
        task.role = role;
        task.worktree = true;
        task.agent_run = Some(run.clone());
        self.start_step(
            number,
            run,
            place,
            TaskStep::Run(Box::new(TaskRun {
                job,
                document,
                verify,
                verify_timeout: VERIFY_TIMEOUT,
                commit_message,
                attempts: ATTEMPTS,
                feedback,
            })),
        )
    }
    /// Merge the verified commit, or update and verify it when the target moved.
    pub fn merge_task(&mut self, number: u32) -> Result<()> {
        let (_, task) = self.task(number)?;
        let commit = match (&task.state, &task.commit) {
            (TaskState::Verified, Some(commit)) => commit.clone(),
            _ => return Err("Only a verified task can be merged.".into()),
        };
        let verify = task.verify.clone();
        let place = self.place(number)?;
        self.start_step(
            number,
            id()?,
            place,
            TaskStep::Integrate {
                commit,
                verify,
                verify_timeout: VERIFY_TIMEOUT,
            },
        )
    }
    /// Delete the task's worktree and branch; the task can then start over.
    pub fn discard_task(&mut self, number: u32) -> Result<()> {
        let (_, task) = self.task(number)?;
        if task.state.active() {
            return Err("Stop the task first.".into());
        }
        if !task.worktree {
            return Err("The task has no worktree.".into());
        }
        let place = self.place(number)?;
        self.start_step(number, id()?, place, TaskStep::Discard)
    }
    pub fn stop_task(&mut self, number: u32) -> Result<()> {
        let (_, task) = self.task(number)?;
        match (&task.run, task.state.active()) {
            (Some(run), true) => {
                let run = run.clone();
                self.effects.push(Effect::Cancel(run));
                Ok(())
            }
            _ => Err("The task is not running.".into()),
        }
    }
    fn start_step(
        &mut self,
        number: u32,
        run: String,
        place: TaskGit,
        step: TaskStep,
    ) -> Result<()> {
        let task = self.task_mut(number)?;
        task.before = task.state;
        task.state = TaskState::Running;
        task.run = Some(run.clone());
        task.progress = "starting".into();
        task.branch = place.branch.clone();
        task.path = place.worktree.to_string_lossy().into_owned();
        self.save()?;
        self.effects.push(Effect::StartTask(TaskRequest {
            id: run,
            place,
            step,
        }));
        Ok(())
    }
    /// Events of a running task step; other ids are ignored.
    pub fn on_task_event(&mut self, event: JobEvent) -> Result<()> {
        let run = match &event {
            JobEvent::Progress { id, .. }
            | JobEvent::TaskFinished { id, .. }
            | JobEvent::Started { id, .. } => id.clone(),
            JobEvent::Finished { .. } => return Ok(()),
        };
        let Some(number) = self
            .wf()?
            .split
            .iter()
            .flat_map(|s| &s.tasks)
            .find(|t| t.run.as_deref() == Some(&run) && t.state.active())
            .map(|t| t.number)
        else {
            return Ok(());
        };
        let task = self.task_mut(number)?;
        let outcome = match event {
            JobEvent::Progress { text, .. } => {
                // Kept in memory; the state on disk does not change.
                task.progress = text;
                return Ok(());
            }
            JobEvent::Started { args, .. } => {
                task.args = args;
                return self.save();
            }
            JobEvent::TaskFinished { outcome, .. } => outcome,
            JobEvent::Finished { .. } => return Ok(()),
        };
        task.run = None;
        task.progress.clear();
        task.error = None;
        let notice = match outcome {
            TaskOutcome::Verified { commit, summary } => {
                task.state = TaskState::Verified;
                task.commit = Some(commit);
                task.log.clear();
                match summary {
                    Some(summary) => {
                        task.summary = Some(summary);
                        "verified; [m]erge it in [5] Tasks".to_owned()
                    }
                    None => "updated to the current code and verified; merge it now".to_owned(),
                }
            }
            TaskOutcome::Merged { note } => {
                task.state = TaskState::Merged;
                task.worktree = false;
                task.error = note;
                "merged".into()
            }
            TaskOutcome::Discarded => {
                task.state = TaskState::Planned;
                task.worktree = false;
                task.commit = None;
                task.summary = None;
                task.log.clear();
                "discarded".into()
            }
            TaskOutcome::Failed { error, log } => {
                task.state = TaskState::Failed;
                task.error = Some(error.clone());
                task.log = log;
                format!("failed: {error}")
            }
            TaskOutcome::Kept(reason) => {
                task.state = task.before;
                task.error = Some(reason.clone());
                reason
            }
            TaskOutcome::Cancelled => {
                // A stopped merge or discard left the verified work as it was.
                task.state = if task.before == TaskState::Verified {
                    TaskState::Verified
                } else {
                    TaskState::Stopped
                };
                "stopped".into()
            }
        };
        self.save()?;
        self.refresh_live();
        self.effects
            .push(Effect::Notify(format!("Task {number} {notice}.")));
        Ok(())
    }
}

/// Branch the project's checkout is on; tasks are merged back into it.
fn target_branch(project: &std::path::Path) -> Result<String> {
    let output = std::process::Command::new("git")
        .args(["symbolic-ref", "--short", "HEAD"])
        .current_dir(project)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Could not run git: {e}"))?;
    if !output.status.success() {
        return Err("Tasks need a git repository with a branch checked out.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
