//! Workflow engine: typed operations on the persisted workflow. It emits job
//! effects; the app owns the processes and returns job events.
use super::{
    digest::sha256,
    model::*,
    prompts::{self, AuthorInput, AuthorOutput, Source},
    roles::{self, Library, Reviewer, Roles},
    store::{self, MAX_BRIEF, MAX_DOCUMENT, MAX_EVIDENCE_FILE, MAX_EVIDENCE_TOTAL, Result, Store},
};
use crate::contracts::{
    new_id, now,
    provider::Provider,
    workflow::{JobEvent, JobOutcome, JobRequest, JobRole, TaskRequest},
};
use std::{path::PathBuf, time::Duration};

const AUTHOR_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const REVIEW_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum Effect {
    Start(JobRequest),
    StartTask(TaskRequest),
    Cancel(String),
    Clipboard(String),
    /// A user-visible completion; the app decides whether to notify.
    Notify(String),
    /// Hand the implementation prompt to the assistant session (pasted, not
    /// sent), or to the clipboard when no assistant runs.
    Implement(String),
    /// Continue a finished job's conversation interactively in the agent terminal.
    Chat {
        provider: Provider,
        model: Option<String>,
        cwd: PathBuf,
        resume: String,
    },
}

/// Current working-tree identity compared to the frozen inputs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    pub document: Option<String>,
    pub error: Option<String>,
    /// Evidence paths whose current content differs from the latest review.
    pub evidence_changed: Vec<String>,
}

pub struct Engine {
    pub store: Store,
    pub workflow: Option<Workflow>,
    pub program: PathBuf,
    pub effects: Vec<Effect>,
    pub live: Live,
    /// The workflow's team, else the role templates, as of the last refresh;
    /// an invalid file blocks new jobs of a workflow without a team.
    pub roles: Result<Roles>,
    /// Templates and jobs the Team page offers.
    pub library: Result<Library>,
    /// The saved workflow could not be loaded; it stays on disk unchanged.
    pub load_error: Option<String>,
    /// The test stack starting on a thread.
    pub stack_run: Option<std::sync::mpsc::Receiver<Result<String>>>,
}

/// Clients used by `checks`, each once.
fn providers(checks: &[Check]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for check in checks {
        let name = check.role.provider().program();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}
/// The model of every check, when they share one.
fn common_model(checks: &[Check]) -> Option<String> {
    let model = checks.first()?.role.model.clone();
    checks
        .iter()
        .all(|c| c.role.model == model)
        .then_some(model)?
}

pub fn id() -> Result<String> {
    new_id().map_err(|e| format!("Cannot allocate an ID: {e}"))
}

impl Engine {
    pub fn new(store: Store, program: PathBuf) -> Result<Self> {
        let mut engine = Self {
            workflow: None,
            store,
            program,
            effects: Vec::new(),
            live: Live::default(),
            roles: Ok(Roles::default()),
            library: Ok(Library::default()),
            load_error: None,
            stack_run: None,
        };
        match engine.store.load() {
            Ok(workflow) => engine.workflow = workflow,
            Err(error) => engine.load_error = Some(error),
        }
        engine.recover()?;
        engine.refresh_live();
        Ok(engine)
    }
    /// `role` with its client made explicit. The Factory session's own model
    /// is never used: a workflow runs with its team, whatever the session runs.
    pub fn resolve_role(&self, role: &Role) -> Role {
        Role {
            provider: Some(role.provider()),
            ..role.clone()
        }
    }
    pub fn program(&self, provider: Provider) -> PathBuf {
        if provider == Provider::default() {
            self.program.clone()
        } else {
            provider.program().into()
        }
    }
    pub fn load_roles(&mut self) -> Result<Roles> {
        let loaded = roles::load_all(self.store.project());
        self.library = loaded
            .as_ref()
            .map(|(_, l)| l.clone())
            .map_err(Clone::clone);
        self.roles = match self.workflow.as_ref().and_then(|w| w.team.clone()) {
            Some(team) => Ok(team),
            None => loaded.map(|(roles, _)| roles),
        };
        self.roles.clone()
    }
    /// Make `team` this workflow's own; the next jobs use it.
    pub fn set_team(&mut self, team: Roles) -> Result<()> {
        self.wf_mut()?.team = Some(team);
        self.save()?;
        self.load_roles().map(|_| ())
    }
    fn project(&self) -> String {
        self.store.project().to_string_lossy().into_owned()
    }
    pub fn wf(&self) -> Result<&Workflow> {
        self.workflow
            .as_ref()
            .ok_or_else(|| "No design workflow is open.".into())
    }
    pub fn wf_mut(&mut self) -> Result<&mut Workflow> {
        self.workflow
            .as_mut()
            .ok_or_else(|| "No design workflow is open.".into())
    }
    /// Persist; on failure the in-memory change is reported, never claimed saved.
    pub fn save(&mut self) -> Result<()> {
        let workflow = self.wf_mut()?;
        workflow.updated = now();
        let workflow = self.wf()?;
        self.store.save(workflow)
    }
    /// Jobs from an earlier Factory that never finished become Interrupted.
    fn recover(&mut self) -> Result<()> {
        let Some(workflow) = self.workflow.as_mut() else {
            return Ok(());
        };
        let note = "Factory ended while this job was active. Artifacts were kept; no new provider call was made.";
        let mut changed = false;
        for job in &mut workflow.author_jobs {
            if job.state.active() {
                job.state = JobState::Interrupted;
                job.error = Some(note.into());
                changed = true;
            }
        }
        for task in workflow.split.iter_mut().flat_map(|s| &mut s.tasks) {
            if task.state.active() {
                task.state = if task.before == TaskState::Verified {
                    TaskState::Verified
                } else {
                    TaskState::Interrupted
                };
                task.run = None;
                task.progress.clear();
                task.error = Some(note.into());
                changed = true;
            }
        }
        for attempt in &mut workflow.attempts {
            for check in &mut attempt.checks {
                if check.state.active() {
                    check.state = JobState::Interrupted;
                    check.error = Some(note.into());
                    changed = true;
                }
            }
        }
        if changed {
            self.save()?;
        }
        Ok(())
    }

    fn read_evidence(&self, paths: &[String]) -> Result<Vec<(String, String)>> {
        let mut total = 0;
        let mut out = Vec::new();
        for path in paths {
            let (absolute, relative) = store::resolve(self.store.project(), path)?;
            if !absolute.is_file() {
                return Err(format!("Evidence {relative} is not a regular file."));
            }
            let bytes = store::read_bounded(&absolute, MAX_EVIDENCE_FILE)
                .map_err(|e| format!("Evidence: {e}"))?;
            total += bytes.len() as u64;
            if total > MAX_EVIDENCE_TOTAL {
                return Err(format!(
                    "Selected evidence exceeds {} KiB in total; select fewer files.",
                    MAX_EVIDENCE_TOTAL / 1024
                ));
            }
            out.push((relative.clone(), store::utf8(&relative, bytes)?));
        }
        Ok(out)
    }
    fn evidence_paths(&self, text: &str) -> Result<Vec<String>> {
        let mut paths: Vec<String> = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (_, relative) = store::resolve(self.store.project(), line)?;
            if !paths.contains(&relative) {
                paths.push(relative);
            }
        }
        self.read_evidence(&paths)?;
        Ok(paths)
    }
    fn document_path(&self) -> Result<PathBuf> {
        Ok(store::resolve(self.store.project(), &self.wf()?.document)?.0)
    }
    fn read_document(&self) -> Result<Option<Vec<u8>>> {
        let path = self.document_path()?;
        if !path.exists() {
            return Ok(None);
        }
        store::read_bounded(&path, MAX_DOCUMENT).map(Some)
    }

    fn fresh(
        &mut self,
        brief: String,
        document: String,
        evidence: Vec<String>,
        origin: Origin,
    ) -> Result<()> {
        if self.workflow.as_ref().is_some_and(Workflow::busy) {
            return Err("A job is still active. Stop it before starting a new workflow.".into());
        }
        let title = brief
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or(&document)
            .chars()
            .take(80)
            .collect();
        let workflow = Workflow {
            schema_version: SCHEMA_VERSION,
            id: id()?,
            project: self.project(),
            title,
            created: now(),
            updated: now(),
            origin,
            brief,
            document,
            evidence,
            exchanges: Vec::new(),
            revisions: Vec::new(),
            author_jobs: Vec::new(),
            attempts: Vec::new(),
            findings: Vec::new(),
            approvals: Vec::new(),
            feedback: Vec::new(),
            request_draft: String::new(),
            skeleton: None,
            next_finding: 1,
            handoffs: Vec::new(),
            split: None,
            team: None,
            // The compose file and versions usually outlive one workflow.
            stack: self
                .workflow
                .as_ref()
                .map(|w| w.stack.clone())
                .unwrap_or_default(),
        };
        // The previous record is archived (never deleted); on failure it stays in memory.
        let previous = self.workflow.replace(workflow);
        let saved = self.store.archive_active().and_then(|()| self.save());
        if let Err(error) = saved {
            self.workflow = previous;
            return Err(error);
        }
        self.load_error = None;
        self.refresh_live();
        Ok(())
    }
    pub fn default_document(&self, brief: &str) -> String {
        let title = brief
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("design");
        format!("docs/design/{}.md", store::safe_name(title))
    }
    /// Validate and persist a brief before any job starts.
    pub fn create_brief(&mut self, brief: &str, document: &str, evidence: &str) -> Result<()> {
        if brief.trim().is_empty() {
            return Err("Describe the task in the brief.".into());
        }
        if brief.len() > MAX_BRIEF {
            return Err("The brief exceeds 64 KiB.".into());
        }
        let document = if document.trim().is_empty() {
            self.default_document(brief)
        } else {
            document.trim().to_owned()
        };
        let (absolute, relative) = store::resolve(self.store.project(), &document)?;
        if !relative.ends_with(".md") {
            return Err("The document path must end with .md.".into());
        }
        if absolute.exists() {
            return Err(format!(
                "{relative} already exists. Choose another path or use Existing document to import it."
            ));
        }
        let mut existing = absolute.parent();
        while let Some(directory) = existing
            && !directory.exists()
        {
            existing = directory.parent();
        }
        let writable = existing.is_some_and(|directory| {
            let path = std::ffi::CString::new(directory.as_os_str().as_encoded_bytes()).ok();
            // SAFETY: access only reads the NUL-terminated path for this call.
            path.is_some_and(|p| unsafe { libc::access(p.as_ptr(), libc::W_OK) } == 0)
        });
        if !writable {
            return Err(format!(
                "{relative} cannot be created: its directory is not writable."
            ));
        }
        let evidence = self.evidence_paths(evidence)?;
        self.fresh(brief.to_owned(), relative, evidence, Origin::Brief)?;
        // The brief is saved first; a skeleton failure is reported, not fatal.
        self.write_skeleton(&absolute)
            .map_err(|e| format!("Brief saved, but the skeleton could not be created: {e}"))?;
        self.save()?;
        self.refresh_live();
        Ok(())
    }
    /// Section outline for a new document, created next to the brief.
    pub fn skeleton_text(&self) -> Result<String> {
        let workflow = self.wf()?;
        let mut text = format!(
            "# {}\n\n> Skeleton created by Factory from the brief. Edit it yourself, or use Draft to let the author write it.\n\n## Brief\n\n{}\n",
            workflow.title.trim(),
            workflow.brief.trim()
        );
        if !workflow.evidence.is_empty() {
            text.push_str("\nContext files:\n");
            for path in &workflow.evidence {
                text.push_str(&format!("- `{path}`\n"));
            }
        }
        for section in [
            "Problem and goals",
            "Scope and non-goals",
            "Constraints",
            "Proposed solution",
            "Alternatives considered",
            "Risks and open questions",
            "Implementation steps",
            "Verification",
        ] {
            text.push_str(&format!("\n## {section}\n\n_TODO_\n"));
        }
        Ok(text)
    }
    /// Create the skeleton as a new file; an existing file is never replaced.
    fn write_skeleton(&mut self, path: &std::path::Path) -> Result<()> {
        use std::io::Write as _;
        let text = self.skeleton_text()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        self.wf_mut()?.skeleton = Some(sha256(text.as_bytes()));
        Ok(())
    }
    /// The working document is still Factory's untouched skeleton.
    pub fn is_skeleton(&self) -> bool {
        let Some(workflow) = self.workflow.as_ref() else {
            return false;
        };
        workflow.revisions.is_empty()
            && workflow.skeleton.is_some()
            && workflow.skeleton == self.live.document
    }
    /// Import an existing Markdown file as v1. The original file is not modified.
    pub fn import(&mut self, document: &str, evidence: &str) -> Result<()> {
        let (absolute, relative) = store::resolve(self.store.project(), document)?;
        if !(relative.ends_with(".md") || relative.ends_with(".markdown")) {
            return Err("Import a Markdown file (.md or .markdown).".into());
        }
        if !absolute.is_file() {
            return Err(format!("{relative} does not exist or is not a file."));
        }
        let bytes = store::read_bounded(&absolute, MAX_DOCUMENT)?;
        let text = store::utf8(&relative, bytes)?;
        if text.trim().is_empty() {
            return Err(format!("{relative} is empty."));
        }
        let evidence = self.evidence_paths(evidence)?;
        self.fresh(
            String::new(),
            relative.clone(),
            evidence,
            Origin::Imported { original: relative },
        )?;
        self.add_revision(text.as_bytes(), RevisionSource::Imported, None, true)?;
        self.save()?;
        self.refresh_live();
        Ok(())
    }
    fn add_revision(
        &mut self,
        bytes: &[u8],
        source: RevisionSource,
        job: Option<String>,
        written: bool,
    ) -> Result<u32> {
        let workflow = self.wf()?;
        let number = workflow.revisions.len() as u32 + 1;
        let workflow_id = workflow.id.clone();
        self.store.put_revision(&workflow_id, number, bytes)?;
        self.wf_mut()?.revisions.push(Revision {
            number,
            digest: sha256(bytes),
            bytes: bytes.len() as u64,
            created: now(),
            source,
            job,
            written,
        });
        Ok(number)
    }
    pub fn revision_text(&self, number: u32) -> Result<String> {
        self.store.revision(&self.wf()?.id, number)
    }

    /// Readable tail of a job's live stream; empty before it starts or when it was never kept.
    /// `full` reads the whole stream with nothing shortened.
    pub fn transcript(&self, job: &str, provider: Provider, full: bool) -> Vec<String> {
        let Ok(dir) = self.wf().and_then(|w| self.store.job_dir(&w.id, job)) else {
            return Vec::new();
        };
        // shortcut: re-reads the file on every redraw; cache by file length if it ever shows up in profiles.
        crate::clients::transcript(
            provider.client().jobs(),
            &dir.join(crate::clients::EVENTS),
            if full { MAX_OUTPUT as u64 } else { 256 * 1024 },
            full,
        )
    }
    /// What the client CLI itself sent to the model API (system prompt, tools),
    /// or `None` when this client's requests are not captured.
    pub fn job_requests(&self, job: &str, provider: Provider) -> Option<Vec<String>> {
        provider.client().jobs().upstream(None)?;
        let dir = self.store.job_dir(&self.wf().ok()?.id, job).ok()?;
        // shortcut: re-reads up to 8 MiB on every redraw of the Input view; cache by file length if it lags.
        Some(crate::clients::capture::summary(
            &dir.join(crate::clients::capture::REQUESTS),
            8 * 1024 * 1024,
        ))
    }
    /// Continue a finished author or implementer job as a chat in `cwd`, where
    /// it ran: the client finds its conversations by working directory.
    pub fn open_chat(&mut self, job: &str, role: &Role, cwd: PathBuf) -> Result<()> {
        let provider = role.provider();
        let dir = self.store.job_dir(&self.wf()?.id, job)?;
        let resume = crate::clients::conversation(
            provider.client().jobs(),
            &dir.join(crate::clients::EVENTS),
        )
        .ok_or(
            "This job kept no conversation: reviewers never do, nor jobs from before this version.",
        )?;
        if !cwd.is_dir() {
            return Err(format!("{} no longer exists.", cwd.display()));
        }
        self.effects.push(Effect::Chat {
            provider,
            model: role.model.clone(),
            cwd,
            resume,
        });
        Ok(())
    }
    /// The exact prompt the job sent to the provider on stdin.
    pub fn job_prompt(&self, job: &str) -> Result<String> {
        let path = self
            .store
            .job_dir(&self.wf()?.id, job)?
            .join(crate::clients::PROMPT);
        store::utf8(
            crate::clients::PROMPT,
            store::read_bounded(&path, MAX_OUTPUT as u64)?,
        )
    }
    pub fn write_schema(&self, job: &str, schema: serde_json::Value) -> Result<PathBuf> {
        let dir = self.store.job_dir(&self.wf()?.id, job)?;
        let path = dir.join("schema.json");
        store::atomic_write(&path, schema.to_string().as_bytes(), 0o600)?;
        Ok(path)
    }

    /// Start a draft (or a revision when `feedback` is given). Explicit only.
    pub fn start_author(&mut self, feedback: Option<(String, String)>) -> Result<()> {
        let workflow = self.wf()?;
        if workflow.busy() {
            return Err("Another job is active. Wait for it or stop it first.".into());
        }
        if workflow.brief.trim().is_empty() && feedback.is_none() && workflow.revisions.is_empty() {
            return Err("There is no brief to draft from.".into());
        }
        let author = self.load_roles()?.author;
        let role = self.resolve_role(&author);
        // Edits you made to the working document (or the skeleton) are kept as a
        // revision and become the author's base, so a draft never discards them.
        if let Some(bytes) = self.read_document()? {
            let digest = sha256(&bytes);
            let workflow = self.wf()?;
            let known = workflow
                .latest_revision()
                .map(|r| r.digest.clone())
                .or(workflow
                    .skeleton
                    .clone()
                    .filter(|_| workflow.revisions.is_empty()));
            if known.as_deref() != Some(digest.as_str()) {
                store::utf8(&workflow.document, bytes.clone())?;
                self.add_revision(&bytes, RevisionSource::WorkingCopy, None, true)?;
                self.save()?;
            }
        }
        let workflow = self.wf()?;
        let evidence = self.read_evidence(&workflow.evidence)?;
        let draft = match workflow.latest_revision() {
            Some(revision) => Some(self.revision_text(revision.number)?),
            None => None,
        };
        let exchange: Vec<(String, String)> = workflow
            .exchanges
            .iter()
            .filter(|e| e.sent)
            .flat_map(|e| e.questions.iter().cloned().zip(e.answers.iter().cloned()))
            .collect();
        let job = id()?;
        let prompt = prompts::author(&AuthorInput {
            project: &workflow.project,
            document: &workflow.document,
            brief: &workflow.brief,
            evidence: evidence
                .iter()
                .map(|(path, text)| Source { path, text })
                .collect(),
            exchange: exchange
                .iter()
                .map(|(q, a)| (q.as_str(), a.as_str()))
                .collect(),
            draft: draft.as_deref(),
            feedback: feedback.as_ref().map(|(_, text)| text.as_str()),
        });
        let base = workflow.latest_revision().map(|r| r.number);
        let schema = self.write_schema(&job, prompts::author_schema())?;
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
            timeout: AUTHOR_TIMEOUT,
            max_output: MAX_OUTPUT,
            isolated_home: None,
        };
        let workflow = self.wf_mut()?;
        workflow.author_jobs.push(AuthorJob {
            id: job.clone(),
            kind: if feedback.is_some() {
                AuthorKind::Revision
            } else {
                AuthorKind::Draft
            },
            base_revision: base,
            feedback: feedback.as_ref().map(|(id, _)| id.clone()),
            state: JobState::Queued,
            error: None,
            result: None,
            args: Vec::new(),
            created: now(),
            finished: None,
            role,
            tools: Vec::new(),
        });
        if let Some((feedback_id, _)) = &feedback
            && let Some(record) = workflow.feedback.iter_mut().find(|f| &f.id == feedback_id)
        {
            record.job = Some(job.clone());
        }
        self.save()?;
        self.effects.push(Effect::Start(request));
        Ok(())
    }
    pub fn set_answer(&mut self, index: usize, text: &str) -> Result<()> {
        let workflow = self.wf_mut()?;
        let exchange = workflow
            .exchanges
            .last_mut()
            .filter(|e| !e.sent)
            .ok_or("There are no open author questions.")?;
        if let Some(answer) = exchange.answers.get_mut(index)
            && answer != text
        {
            *answer = text.to_owned();
            return self.save();
        }
        Ok(())
    }
    /// Send persisted answers with an explicit Continue.
    pub fn continue_answers(&mut self) -> Result<()> {
        let exchange = self
            .wf()?
            .pending_questions()
            .ok_or("There are no open author questions.")?;
        if exchange.answers.iter().all(|a| a.trim().is_empty()) {
            return Err("Answer at least one question before continuing.".into());
        }
        if self.wf()?.busy() {
            return Err("Another job is active. Wait for it or stop it first.".into());
        }
        self.wf_mut()?.exchanges.last_mut().unwrap().sent = true;
        if let Err(error) = self.start_author(None) {
            self.wf_mut()?.exchanges.last_mut().unwrap().sent = false;
            return Err(error);
        }
        Ok(())
    }
    pub fn stop_author(&mut self) -> Result<()> {
        let job = self
            .wf()?
            .active_author()
            .map(|j| j.id.clone())
            .ok_or("No author job is active.")?;
        self.effects.push(Effect::Cancel(job));
        Ok(())
    }

    /// Freeze the current working document and evidence, then queue the reviewers.
    pub fn start_review(&mut self) -> Result<()> {
        let workflow = self.wf()?;
        if workflow.busy() {
            return Err("Another job is active. Wait for it or stop it first.".into());
        }
        let reviewers = self.load_roles()?.reviewers;
        let workflow = self.wf()?;
        let bytes = self.read_document()?.ok_or_else(|| {
            if workflow.revisions.is_empty() {
                format!(
                    "No document yet: [2] Draft generates {} first (or start over with Existing document).",
                    workflow.document
                )
            } else {
                format!(
                    "{} was deleted; Jobs → Write revision restores the latest one.",
                    workflow.document
                )
            }
        })?;
        if workflow.revisions.is_empty() && workflow.skeleton.as_deref() == Some(&sha256(&bytes)) {
            return Err(format!(
                "{} is still the empty skeleton. Fill it in yourself or use [2] Draft first.",
                workflow.document
            ));
        }
        let text = store::utf8(&workflow.document, bytes.clone())?;
        if text.trim().is_empty() {
            return Err("The working document is empty.".into());
        }
        let evidence = self.read_evidence(&workflow.evidence)?;
        let digest = sha256(&bytes);
        let revision = match workflow.latest_revision() {
            Some(r) if r.digest == digest => r.number,
            _ => self.add_revision(&bytes, RevisionSource::WorkingCopy, None, true)?,
        };
        let workflow_id = self.wf()?.id.clone();
        let attempt_id = id()?;
        let snapshot = self.store.snapshot_dir(&workflow_id, &attempt_id)?;
        store::atomic_write(&snapshot.join("document.md"), &bytes, 0o600)?;
        let frozen_dir = snapshot.join("evidence");
        std::fs::DirBuilder::new()
            .recursive(true)
            .create(&frozen_dir)
            .map_err(|e| e.to_string())?;
        let mut items = Vec::new();
        for (index, (path, content)) in evidence.iter().enumerate() {
            let frozen = format!("{:02}-{}", index + 1, store::safe_name(path));
            store::atomic_write(&frozen_dir.join(&frozen), content.as_bytes(), 0o600)?;
            items.push(EvidenceItem {
                path: path.clone(),
                digest: sha256(content.as_bytes()),
                bytes: content.len() as u64,
                frozen,
            });
        }
        let number = self.wf()?.attempts.len() as u32 + 1;
        let checks = reviewers
            .iter()
            .map(|r| self.check(r))
            .collect::<Result<Vec<_>>>()?;
        self.wf_mut()?.attempts.push(Attempt {
            id: attempt_id.clone(),
            number,
            revision,
            document_digest: digest,
            snapshot: attempt_id,
            evidence: items,
            retry_of: None,
            provider: providers(&checks),
            model: common_model(&checks),
            created: now(),
            checks,
        });
        self.save()?;
        self.refresh_live();
        self.next_check()
    }
    fn check(&self, reviewer: &Reviewer) -> Result<Check> {
        let role = self.resolve_role(&reviewer.role);
        Ok(Check {
            perspective: reviewer.perspective.clone(),
            job: id()?,
            state: JobState::Queued,
            error: None,
            args: Vec::new(),
            context: role.provider().client().jobs().review_context().into(),
            role,
            instructions: reviewer.instructions.clone(),
            findings: None,
            summary: None,
            finished: None,
            tools: Vec::new(),
        })
    }
    /// Start the first queued check of the active attempt, sequentially.
    fn next_check(&mut self) -> Result<()> {
        let workflow = self.wf()?;
        let Some(attempt) = workflow.attempts.iter().find(|a| {
            a.checks.iter().any(|c| c.state == JobState::Queued)
                && !a.checks.iter().any(|c| c.state == JobState::Running)
        }) else {
            return Ok(());
        };
        let check = attempt
            .checks
            .iter()
            .find(|c| c.state == JobState::Queued)
            .unwrap()
            .clone();
        let snapshot = self.store.snapshot_dir(&workflow.id, &attempt.snapshot)?;
        // Read only the frozen bytes; the working tree may have changed since.
        let document = store::utf8(
            "frozen document",
            store::read_bounded(&snapshot.join("document.md"), MAX_DOCUMENT)?,
        )?;
        let mut evidence = Vec::new();
        for item in &attempt.evidence {
            let bytes = store::read_bounded(
                &snapshot.join("evidence").join(&item.frozen),
                MAX_EVIDENCE_FILE,
            )?;
            if sha256(&bytes) != item.digest {
                return Err(format!(
                    "Frozen evidence {} was modified in the store.",
                    item.path
                ));
            }
            evidence.push((item.path.clone(), store::utf8(&item.path, bytes)?));
        }
        let prompt = prompts::reviewer(
            &check.perspective,
            check.instructions.as_deref(),
            &document,
            &evidence
                .iter()
                .map(|(path, text)| Source { path, text })
                .collect::<Vec<_>>(),
        );
        let schema = self.write_schema(&check.job, prompts::review_schema())?;
        store::atomic_write(
            &schema.with_file_name(crate::clients::PROMPT),
            prompt.as_bytes(),
            0o600,
        )?;
        self.effects.push(Effect::Start(JobRequest {
            id: check.job.clone(),
            role: JobRole::Reviewer,
            provider: check.role.provider(),
            program: self.program(check.role.provider()),
            cwd: snapshot,
            prompt,
            schema,
            model: check.role.model.clone(),
            effort: check.role.effort.clone(),
            timeout: REVIEW_TIMEOUT,
            max_output: MAX_OUTPUT,
            // A fish starts from an empty provider home of its own.
            isolated_home: Some(
                self.store
                    .job_dir(&workflow.id, &check.job)?
                    .join("client-home"),
            ),
        }));
        self.set_check(&check.job, |c| c.state = JobState::Running)?;
        self.save()
    }
    fn set_check(&mut self, job: &str, change: impl FnOnce(&mut Check)) -> Result<()> {
        let check = self
            .wf_mut()?
            .attempts
            .iter_mut()
            .flat_map(|a| a.checks.iter_mut())
            .find(|c| c.job == job)
            .ok_or("Unknown review job.")?;
        change(check);
        Ok(())
    }
    /// Stop the active attempt: its running check and any queued checks.
    pub fn stop_review(&mut self) -> Result<()> {
        let attempt = self
            .wf()?
            .active_attempt()
            .ok_or("No review is active.")?
            .id
            .clone();
        let mut cancel = Vec::new();
        for attempt in self
            .wf_mut()?
            .attempts
            .iter_mut()
            .filter(|a| a.id == attempt)
        {
            for check in &mut attempt.checks {
                match check.state {
                    JobState::Running => cancel.push(check.job.clone()),
                    JobState::Queued => {
                        check.state = JobState::Cancelled;
                        check.error = Some("Stopped before it started.".into());
                        check.finished = Some(now());
                    }
                    _ => {}
                }
            }
        }
        self.save()?;
        self.effects.extend(cancel.into_iter().map(Effect::Cancel));
        Ok(())
    }
    /// A new attempt for the same revision and the same frozen snapshot, only
    /// for checks without a successful result. Never automatic.
    pub fn retry(&mut self, attempt_id: &str) -> Result<()> {
        let workflow = self.wf()?;
        if workflow.busy() {
            return Err("Another job is active. Wait for it or stop it first.".into());
        }
        let original = workflow
            .attempts
            .iter()
            .find(|a| a.id == attempt_id)
            .ok_or("Unknown review attempt.")?
            .clone();
        // Checks planned for this snapshot that no attempt completed.
        let mut missing: Vec<Perspective> = Vec::new();
        let planned = || {
            workflow
                .attempts
                .iter()
                .filter(|a| a.snapshot == original.snapshot)
                .flat_map(|a| a.checks.iter())
        };
        for check in planned() {
            let done = planned()
                .any(|c| c.perspective == check.perspective && c.state == JobState::Succeeded);
            if !done && !missing.contains(&check.perspective) {
                missing.push(check.perspective.clone());
            }
        }
        if missing.is_empty() {
            return Err("All checks already succeeded for this snapshot.".into());
        }
        // Current templates, so a corrected model applies to the retry.
        let reviewers = self.load_roles()?.reviewers;
        let checks = missing
            .iter()
            .map(|p| {
                let reviewer = reviewers
                    .iter()
                    .find(|r| &r.perspective == p)
                    .ok_or_else(|| {
                        format!(
                            "Reviewer {} is no longer in the team (Team page or {}). Start a new review instead.",
                            p.title(),
                            roles::FILE
                        )
                    })?;
                self.check(reviewer)
            })
            .collect::<Result<Vec<_>>>()?;
        let workflow = self.wf()?;
        let number = workflow.attempts.len() as u32 + 1;
        let attempt = Attempt {
            id: id()?,
            number,
            retry_of: Some(original.id.clone()),
            created: now(),
            provider: providers(&checks),
            model: common_model(&checks),
            checks,
            ..original
        };
        self.wf_mut()?.attempts.push(attempt);
        self.save()?;
        self.next_check()
    }

    pub fn on_event(&mut self, event: JobEvent) -> Result<()> {
        let Some(workflow) = self.workflow.as_mut() else {
            return Ok(());
        };
        match event {
            JobEvent::Started { id, args } => {
                if let Some(job) = workflow.author_jobs.iter_mut().find(|j| j.id == id) {
                    job.state = JobState::Running;
                    job.args = args;
                } else if let Some(check) = workflow
                    .attempts
                    .iter_mut()
                    .flat_map(|a| a.checks.iter_mut())
                    .find(|c| c.job == id)
                {
                    check.args = args;
                } else {
                    return self.on_task_event(JobEvent::Started { id, args });
                }
                self.save()
            }
            JobEvent::Finished { id, outcome } => {
                if workflow.author_jobs.iter().any(|j| j.id == id) {
                    self.author_finished(&id, outcome)
                } else if workflow
                    .attempts
                    .iter()
                    .any(|a| a.checks.iter().any(|c| c.job == id))
                {
                    self.check_finished(&id, outcome)
                } else {
                    Ok(())
                }
            }
            JobEvent::Progress { .. } | JobEvent::TaskFinished { .. } => self.on_task_event(event),
        }
    }
    fn author_finished(&mut self, job: &str, outcome: JobOutcome) -> Result<()> {
        let used = match &outcome {
            JobOutcome::Completed { tools, .. } => tools.clone(),
            _ => Vec::new(),
        };
        let (state, error, result) = match outcome {
            JobOutcome::Cancelled => (JobState::Cancelled, Some("Stopped by you.".into()), None),
            JobOutcome::Failed(error) => (JobState::Failed, Some(error), None),
            JobOutcome::Completed { message, .. }
                if self
                    .wf()?
                    .author_jobs
                    .iter()
                    .any(|j| j.id == job && j.kind == AuthorKind::Split) =>
            {
                match self.save_split(&message) {
                    Ok(note) => (JobState::Succeeded, None, Some(note)),
                    Err(error) => (JobState::Failed, Some(error), None),
                }
            }
            JobOutcome::Completed { message, .. } => match prompts::parse_author(&message) {
                Err(error) => (JobState::Failed, Some(error), None),
                Ok(AuthorOutput::Questions(questions)) => {
                    let answers = vec![String::new(); questions.len()];
                    let count = questions.len();
                    self.wf_mut()?.exchanges.push(Exchange {
                        job: job.into(),
                        questions,
                        answers,
                        sent: false,
                    });
                    (
                        JobState::Succeeded,
                        None,
                        Some(format!("{count} question(s)")),
                    )
                }
                Ok(AuthorOutput::Draft(markdown)) => match self.save_draft(job, &markdown) {
                    Ok(note) => (JobState::Succeeded, None, Some(note)),
                    Err(error) => (JobState::Failed, Some(error), None),
                },
            },
        };
        let workflow = self.wf_mut()?;
        let entry = workflow
            .author_jobs
            .iter_mut()
            .find(|j| j.id == job)
            .ok_or("Unknown author job.")?;
        entry.state = state;
        entry.error = error.clone();
        entry.result = result.clone();
        entry.finished = Some(now());
        entry.tools = used;
        let kind = entry.kind;
        self.save()?;
        self.refresh_live();
        self.effects.push(Effect::Notify(match (state, kind) {
            (JobState::Succeeded, AuthorKind::Split) => format!(
                "Task plan ready: {}. [5] Tasks shows it.",
                result.unwrap_or_default()
            ),
            (JobState::Cancelled, AuthorKind::Split) => "Task planning stopped.".into(),
            (_, AuthorKind::Split) => {
                format!("Task planning failed: {}", error.unwrap_or_default())
            }
            (JobState::Succeeded, _) => format!("Author finished: {}", result.unwrap_or_default()),
            (JobState::Cancelled, _) => "Author job stopped.".into(),
            (_, AuthorKind::Draft) => format!("Draft failed: {}", error.unwrap_or_default()),
            (_, AuthorKind::Revision) => format!("Revision failed: {}", error.unwrap_or_default()),
        }));
        Ok(())
    }
    /// Save a new immutable revision; write the working file only when that
    /// cannot overwrite content Factory did not produce.
    fn save_draft(&mut self, job: &str, markdown: &str) -> Result<String> {
        let current = self.read_document()?;
        let latest = self.wf()?.latest_revision().cloned();
        let safe = match (&current, &latest) {
            (None, _) => true,
            (Some(bytes), Some(revision)) => sha256(bytes) == revision.digest,
            // The untouched skeleton may be replaced by the first draft.
            (Some(bytes), None) => self.wf()?.skeleton.as_deref() == Some(&sha256(bytes)),
        };
        let source = if latest.is_some() {
            RevisionSource::Revision
        } else {
            RevisionSource::Draft
        };
        let number = self.add_revision(markdown.as_bytes(), source, Some(job.into()), false)?;
        self.save()?;
        if !safe {
            return Ok(format!(
                "v{number} saved in the workflow; the working document has other edits, so it was not overwritten. Use Write revision in Jobs."
            ));
        }
        self.write_working(number)?;
        Ok(format!("v{number} saved to {}", self.wf()?.document))
    }
    /// Explicitly write a stored revision to the working document path.
    pub fn write_working(&mut self, number: u32) -> Result<()> {
        let text = self.revision_text(number)?;
        let path = self.document_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        store::atomic_write(&path, text.as_bytes(), 0o644)?;
        if let Some(revision) = self
            .wf_mut()?
            .revisions
            .iter_mut()
            .find(|r| r.number == number)
        {
            revision.written = true;
        }
        self.save()?;
        self.refresh_live();
        Ok(())
    }
    /// Write the latest revision to the working document when it never was,
    /// or when the file is missing; other edits are never overwritten.
    pub fn write_latest(&mut self) -> Result<()> {
        self.refresh_live();
        let current = self.live.document.clone();
        match self.wf().ok().and_then(Workflow::latest_revision) {
            // Write when it never was, or when the working file is missing.
            Some(revision) if !revision.written || current.is_none() => {
                let number = revision.number;
                self.write_working(number)
            }
            Some(revision) if current.as_deref() == Some(revision.digest.as_str()) => {
                Err("The latest revision is already in the working document.".into())
            }
            Some(_) => Err(
                "The working document has other edits; Factory does not overwrite them. Review them (they become a new revision) or move the file away first."
                    .into(),
            ),
            None => Err("There is no revision.".into()),
        }
    }
    fn check_finished(&mut self, job: &str, outcome: JobOutcome) -> Result<()> {
        let (attempt_id, revision, perspective, workflow_id) = {
            let workflow = self.wf()?;
            let attempt = workflow
                .attempts
                .iter()
                .find(|a| a.checks.iter().any(|c| c.job == job))
                .unwrap();
            let check = attempt.checks.iter().find(|c| c.job == job).unwrap();
            (
                attempt.id.clone(),
                attempt.revision,
                check.perspective.clone(),
                workflow.id.clone(),
            )
        };
        let used = match &outcome {
            JobOutcome::Completed { tools, .. } => tools.clone(),
            _ => Vec::new(),
        };
        if !used.is_empty() {
            let tools = used.clone();
            self.set_check(job, |c| c.tools = tools)?;
        }
        let parsed = match outcome {
            // A fish must review only its prompt: any tool use voids the result.
            JobOutcome::Completed { .. } if !used.is_empty() => Err(format!(
                "Context not clean: the reviewer used or attempted tools ({}). The result was not counted; Retry runs a fresh check.",
                used.join("; ")
            )),
            JobOutcome::Completed { message, .. } => prompts::parse_review(&message),
            JobOutcome::Failed(error) => Err(error),
            JobOutcome::Cancelled => Err(String::new()),
        };
        let notice = match parsed {
            Ok((summary, findings)) => {
                let count = findings.len() as u32;
                let workflow = self.wf_mut()?;
                for finding in findings {
                    let number = workflow.next_finding;
                    workflow.next_finding += 1;
                    workflow.findings.push(Finding {
                        id: format!("F-{number}"),
                        workflow: workflow_id.clone(),
                        attempt: attempt_id.clone(),
                        revision,
                        perspective: perspective.clone(),
                        job: job.into(),
                        severity: finding.severity,
                        title: finding.title,
                        explanation: finding.explanation,
                        evidence: finding.evidence,
                        recommendation: finding.recommendation,
                        decision: Decision::Undecided,
                        reason: String::new(),
                        resolution: Resolution::NeedsChanges,
                        comment: String::new(),
                        include: true,
                        accepted_risk: false,
                        decided: None,
                    });
                }
                self.set_check(job, |c| {
                    c.state = JobState::Succeeded;
                    c.findings = Some(count);
                    c.summary = Some(summary);
                    c.finished = Some(now());
                })?;
                format!("{}: {count} finding(s).", perspective.title())
            }
            Err(error) => {
                let cancelled = error.is_empty();
                self.set_check(job, |c| {
                    c.state = if cancelled {
                        JobState::Cancelled
                    } else {
                        JobState::Failed
                    };
                    c.error = Some(if cancelled {
                        "Stopped by you.".into()
                    } else {
                        error.clone()
                    });
                    c.finished = Some(now());
                })?;
                // Later checks stay unstarted after a failure; Retry runs them explicitly.
                for attempt in self
                    .wf_mut()?
                    .attempts
                    .iter_mut()
                    .filter(|a| a.id == attempt_id)
                {
                    for check in attempt
                        .checks
                        .iter_mut()
                        .filter(|c| c.state == JobState::Queued)
                    {
                        check.state = JobState::Cancelled;
                        check.error =
                            Some("Not started because an earlier check did not succeed.".into());
                        check.finished = Some(now());
                    }
                }
                if cancelled {
                    format!("{} stopped.", perspective.title())
                } else {
                    format!("{} failed: {error}", perspective.title())
                }
            }
        };
        self.save()?;
        self.effects.push(Effect::Notify(notice));
        self.next_check()
    }

    pub fn finding_mut(&mut self, id: &str) -> Result<&mut Finding> {
        self.wf_mut()?
            .findings
            .iter_mut()
            .find(|f| f.id == id)
            .ok_or_else(|| format!("Unknown finding {id}."))
    }
    /// Decisions are saved immediately and are reversible. They never edit the document.
    pub fn decide(&mut self, id: &str, decision: Decision) -> Result<()> {
        let finding = self.finding_mut(id)?;
        finding.decision = decision;
        finding.decided = Some(now());
        if decision != Decision::Accepted {
            finding.accepted_risk = false;
        }
        self.save()
    }
    pub fn resolve(&mut self, id: &str, resolution: Resolution) -> Result<()> {
        let finding = self.finding_mut(id)?;
        if finding.decision != Decision::Accepted {
            return Err("Only accepted findings have a resolution.".into());
        }
        finding.resolution = resolution;
        self.save()
    }
    pub fn toggle_include(&mut self, id: &str) -> Result<bool> {
        let finding = self.finding_mut(id)?;
        finding.include = !finding.include;
        let include = finding.include;
        self.save()?;
        Ok(include)
    }
    pub fn set_text(&mut self, id: &str, reason: bool, text: &str) -> Result<()> {
        let finding = self.finding_mut(id)?;
        let target = if reason {
            &mut finding.reason
        } else {
            &mut finding.comment
        };
        if target != text {
            *target = text.to_owned();
            self.save()?;
        }
        Ok(())
    }
    pub fn set_request(&mut self, text: &str) -> Result<()> {
        if self.wf()?.request_draft != text {
            self.wf_mut()?.request_draft = text.to_owned();
            self.save()?;
        }
        Ok(())
    }

    /// Exact feedback text and the IDs it includes.
    pub fn feedback(&self, request: &str) -> Result<(String, Vec<String>)> {
        let workflow = self.wf()?;
        let mut text = String::new();
        let mut ids = Vec::new();
        for finding in workflow.findings.iter().filter(|f| {
            f.include && f.decision == Decision::Accepted && f.resolution != Resolution::Resolved
        }) {
            ids.push(finding.id.clone());
            text.push_str(&format!(
                "## {} [{}] {} (v{}, {})\n{}\nRecommendation: {}\n",
                finding.id,
                finding.severity.label(),
                finding.title,
                finding.revision,
                finding.perspective.title(),
                finding.explanation,
                finding.recommendation
            ));
            if !finding.comment.trim().is_empty() {
                text.push_str(&format!("User comment: {}\n", finding.comment.trim()));
            }
            text.push('\n');
        }
        if !request.trim().is_empty() {
            text.push_str(&format!(
                "## Additional change request\n{}\n",
                request.trim()
            ));
        }
        Ok((text, ids))
    }
    fn record_feedback(&mut self, request: &str) -> Result<(String, String)> {
        let (text, findings) = self.feedback(request)?;
        if text.trim().is_empty() {
            return Err(
                "Nothing to send: include accepted findings or write a change request.".into(),
            );
        }
        let feedback = Feedback {
            id: id()?,
            created: now(),
            revision: self.wf()?.latest_revision().map(|r| r.number),
            text: text.clone(),
            findings,
            job: None,
            exported: None,
        };
        let feedback_id = feedback.id.clone();
        self.wf_mut()?.feedback.push(feedback);
        self.save()?;
        Ok((feedback_id, text))
    }
    /// Explicit Submit to author: records the feedback and starts a revision job.
    pub fn submit_feedback(&mut self, request: &str) -> Result<()> {
        if self.wf()?.revisions.is_empty() {
            return Err("There is no draft to revise yet.".into());
        }
        if self.wf()?.busy() {
            return Err("Another job is active. Wait for it or stop it first.".into());
        }
        let (feedback_id, text) = self.record_feedback(request)?;
        self.start_author(Some((feedback_id, text)))?;
        self.wf_mut()?.request_draft.clear();
        self.save()
    }
    /// Save feedback as a Markdown file in the store and offer it to the clipboard.
    pub fn export_feedback(&mut self, request: &str) -> Result<String> {
        let (feedback_id, text) = self.record_feedback(request)?;
        let path = self.store.feedback_path(&self.wf()?.id, &feedback_id)?;
        store::atomic_write(&path, text.as_bytes(), 0o600)?;
        let shown = path.to_string_lossy().into_owned();
        if let Some(record) = self
            .wf_mut()?
            .feedback
            .iter_mut()
            .find(|f| f.id == feedback_id)
        {
            record.exported = Some(shown.clone());
        }
        self.save()?;
        self.effects.push(Effect::Clipboard(text));
        Ok(shown)
    }

    /// Review -> implementation in one step: append the included accepted
    /// findings to the document as a new revision, approve it and start the
    /// task planner. Checks first, so a refusal leaves the document untouched.
    pub fn ship(&mut self, request: &str) -> Result<u32> {
        self.refresh_live();
        let check = self.approval_check()?;
        if self.wf()?.busy() {
            return Err("Wait for active jobs to finish before shipping.".into());
        }
        if !check.working_matches {
            return Err(format!(
                "The working document has edits that are not in v{}. Review them first.",
                check.revision
            ));
        }
        if !check.undecided.is_empty() {
            return Err(format!(
                "Decide first (Accept, Reject or Defer) the undecided major/blocker findings on v{}: {}.",
                check.revision,
                check.undecided.join(", ")
            ));
        }
        let (notes, ids) = self.feedback(request)?;
        let left: Vec<String> = check
            .blocking
            .into_iter()
            .filter(|b| !ids.contains(b))
            .collect();
        if !left.is_empty() {
            return Err(format!(
                "Include, resolve or accept as risks first: {}.",
                left.join(", ")
            ));
        }
        self.no_open_worktrees("shipping")?;
        if !notes.trim().is_empty() {
            self.record_feedback(request)?;
            let text = format!(
                "{}\n\n## Review notes (v{})\n\n{}\n",
                self.revision_text(check.revision)?.trim_end(),
                check.revision,
                notes.trim_end()
            );
            let number =
                self.add_revision(text.as_bytes(), RevisionSource::Revision, None, false)?;
            for id in &ids {
                self.finding_mut(id)?.resolution = Resolution::Resolved;
            }
            self.wf_mut()?.request_draft.clear();
            self.write_working(number)?;
        }
        let revision = self.approve()?;
        self.plan_tasks()?;
        Ok(revision)
    }

    pub fn refresh_live(&mut self) {
        let _ = self.load_roles();
        let Some(workflow) = self.workflow.as_ref() else {
            self.live = Live::default();
            return;
        };
        let mut live = Live::default();
        match self.read_document() {
            Ok(Some(bytes)) => live.document = Some(sha256(&bytes)),
            Ok(None) => live.error = Some(format!("{} does not exist.", workflow.document)),
            Err(error) => live.error = Some(error),
        }
        if let Some(attempt) = workflow.attempts.last() {
            for item in &attempt.evidence {
                let current = store::resolve(self.store.project(), &item.path)
                    .and_then(|(path, _)| store::read_bounded(&path, MAX_EVIDENCE_FILE))
                    .map(|bytes| sha256(&bytes));
                if current.as_deref() != Ok(item.digest.as_str()) {
                    live.evidence_changed.push(item.path.clone());
                }
            }
        }
        self.live = live;
    }
    /// What an approval would cover right now.
    pub fn approval_check(&self) -> Result<ApprovalCheck> {
        let workflow = self.wf()?;
        let revision = workflow
            .latest_revision()
            .ok_or("There is no revision to approve.")?;
        let matches = self.live.document.as_deref() == Some(revision.digest.as_str());
        let mut blocking = Vec::new();
        let mut undecided = Vec::new();
        let mut remaining = Vec::new();
        for finding in &workflow.findings {
            if finding.blocks_approval() {
                blocking.push(finding.id.clone());
            }
            // Undecided major/blocker findings on the revision being approved
            // need a decision first; accepted risks only cover accepted findings.
            if finding.revision == revision.number
                && finding.decision == Decision::Undecided
                && finding.severity <= Severity::Major
            {
                undecided.push(finding.id.clone());
            }
            let state = match finding.decision {
                Decision::Accepted if finding.resolution == Resolution::Resolved => continue,
                Decision::Accepted if finding.accepted_risk => "accepted risk".to_owned(),
                Decision::Accepted => finding.resolution.label().to_owned(),
                other => other.label().to_owned(),
            };
            remaining.push(format!(
                "{} {} ({state})",
                finding.id,
                finding.severity.label()
            ));
        }
        Ok(ApprovalCheck {
            revision: revision.number,
            digest: revision.digest.clone(),
            working_matches: matches,
            reviewed: workflow
                .attempts
                .iter()
                .any(|a| a.revision == revision.number),
            blocking,
            undecided,
            remaining,
        })
    }
    pub fn accept_risks(&mut self) -> Result<()> {
        let blocking = self.approval_check()?.blocking;
        for id in blocking {
            self.finding_mut(&id)?.accepted_risk = true;
        }
        self.save()
    }
    /// Explicit approval of the exact current revision content.
    pub fn approve(&mut self) -> Result<u32> {
        let check = self.approval_check()?;
        if self.wf()?.busy() {
            return Err("Wait for active jobs to finish before approving.".into());
        }
        if !check.working_matches {
            return Err(format!(
                "The working document no longer matches v{}. Review the current content before approving.",
                check.revision
            ));
        }
        if !check.undecided.is_empty() {
            return Err(format!(
                "Decide first (Accept, Reject or Defer) the undecided major/blocker findings on v{}: {}.",
                check.revision,
                check.undecided.join(", ")
            ));
        }
        if !check.blocking.is_empty() {
            return Err(format!(
                "Resolve or record as accepted risks first: {}.",
                check.blocking.join(", ")
            ));
        }
        let accepted_risks = self
            .wf()?
            .findings
            .iter()
            .filter(|f| f.accepted_risk && f.decision == Decision::Accepted)
            .map(|f| f.id.clone())
            .collect();
        let approval = Approval {
            id: id()?,
            revision: check.revision,
            digest: check.digest,
            created: now(),
            accepted_risks,
            remaining: check.remaining,
        };
        self.wf_mut()?.approvals.push(approval);
        self.save()?;
        Ok(check.revision)
    }
    /// The latest approval and whether it still applies to the working document.
    pub fn approval(&self) -> Option<(&Approval, bool)> {
        let approval = self.workflow.as_ref()?.approvals.last()?;
        Some((
            approval,
            self.live.document.as_deref() == Some(approval.digest.as_str()),
        ))
    }
    /// The approval an implementation may start from: the latest one, still
    /// matching the working document, with no job running.
    pub fn implementable(&self) -> Result<&Approval> {
        let workflow = self.wf()?;
        let Some((approval, applies)) = self.approval() else {
            return Err(
                "Approve a revision first: [A]pprove records it, then [I]mplement hands it over."
                    .into(),
            );
        };
        if !applies {
            return Err(format!(
                "The working document changed after v{} was approved. Review and approve the current content first.",
                approval.revision
            ));
        }
        if workflow.busy() {
            return Err(
                "Wait for active jobs to finish before handing off the implementation.".into(),
            );
        }
        Ok(approval)
    }
    /// The latest handoff of the current approval, if it was handed off.
    pub fn handoff(&self) -> Option<&Handoff> {
        let approval = self.workflow.as_ref()?.approvals.last()?;
        self.workflow
            .as_ref()?
            .handoffs
            .iter()
            .rev()
            .find(|h| h.approval == approval.id)
    }
    /// The exact prompt that starts the implementation of the approved revision.
    pub fn implementation_prompt(&self) -> Result<String> {
        let approval = self.implementable()?;
        let workflow = self.wf()?;
        let list = |items: &[String]| {
            if items.is_empty() {
                "none".to_owned()
            } else {
                items.join("; ")
            }
        };
        let evidence = if workflow.evidence.is_empty() {
            String::new()
        } else {
            format!(
                "\nContext files used while designing: {}.",
                workflow.evidence.join(", ")
            )
        };
        Ok(format!(
            "Implement the approved design document `{document}` (\"{title}\", approved revision v{revision}, SHA-256 {digest}).{evidence}\n\
\n\
1. Read `{document}` completely before changing code. It is the specification: follow its implementation steps and run its verification.\n\
2. Do not edit `{document}`. If the design is wrong, incomplete or contradicts the code, stop and report the conflict instead of improvising.\n\
3. Accepted risks recorded with the approval: {risks}.\n\
4. Findings left open at approval (rejected, deferred or unresolved): {remaining}.\n\
5. Work in the current checkout. Do not commit, push or change branches unless I ask.\n\
6. Finish with a report: changed files, the verification commands and their results, and anything not done.\n",
            document = workflow.document,
            title = workflow.title,
            revision = approval.revision,
            digest = approval.digest,
            risks = list(&approval.accepted_risks),
            remaining = list(&approval.remaining),
        ))
    }
    /// Record the handoff, save the prompt and ask the app to deliver it.
    /// Returns the saved prompt path.
    pub fn hand_off(&mut self, to_assistant: bool) -> Result<String> {
        let prompt = self.implementation_prompt()?;
        let approval = self.implementable()?.clone();
        let handoff_id = id()?;
        let path = self.store.handoff_path(&self.wf()?.id, &handoff_id)?;
        store::atomic_write(&path, prompt.as_bytes(), 0o600)?;
        let shown = path.to_string_lossy().into_owned();
        self.wf_mut()?.handoffs.push(Handoff {
            id: handoff_id,
            approval: approval.id,
            revision: approval.revision,
            digest: approval.digest,
            created: now(),
            target: if to_assistant {
                "assistant session"
            } else {
                "clipboard"
            }
            .into(),
            prompt: shown.clone(),
        });
        self.save()?;
        self.effects.push(Effect::Implement(prompt));
        Ok(shown)
    }
}

#[derive(Debug)]
pub struct ApprovalCheck {
    pub revision: u32,
    pub digest: String,
    pub working_matches: bool,
    pub reviewed: bool,
    pub blocking: Vec<String>,
    /// Undecided major/blocker findings on the revision being approved.
    pub undecided: Vec<String>,
    pub remaining: Vec<String>,
}
