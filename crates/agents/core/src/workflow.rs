//! The design workflow with its job owner, for front ends without a screen
//! (CLI). The TUI composes the same two parts in its app module.
//! Jobs belong to the process that started them: when it ends they stop, and
//! the next open records any it could not finish as interrupted.
use crate::contracts::{provider::Provider, workflow::JobEvent};
use crate::features::agent_session::{self, Jobs};
use crate::features::design_workflow::{
    Effect,
    engine::Engine,
    model::{Decision, Resolution},
    store::Store,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub use crate::features::design_workflow::{model, roles};

pub type Result<T> = std::result::Result<T, String>;

/// One project's workflow, locked like the TUI's workflow view locks it, and
/// the jobs this process started for it.
pub struct Runner {
    pub engine: Engine,
    pub jobs: Jobs,
}

/// Changes to one finding; unset fields stay as they are.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingChange {
    pub decision: Option<Decision>,
    pub resolution: Option<Resolution>,
    pub include: Option<bool>,
    pub reason: Option<String>,
    pub comment: Option<String>,
}

impl Runner {
    /// Open the project's workflow in Factory's state directory. Jobs run the
    /// default client unless the project's role templates choose another.
    pub fn open(project: &Path) -> Result<Self> {
        let state = agent_session::state_directory().map_err(|e| e.to_string())?;
        Self::open_in(&state, project, Provider::default().program().into())
    }
    pub fn open_in(state: &Path, project: &Path, program: PathBuf) -> Result<Self> {
        let store = Store::open(state, project)?;
        Ok(Self {
            engine: Engine::new(store, program)?,
            jobs: Jobs::default(),
        })
    }
    /// True while a job of this process runs or is queued.
    pub fn active(&self) -> bool {
        self.jobs.active() > 0 || !self.engine.effects.is_empty()
    }
    /// Start queued jobs, record finished ones and start the jobs they queue
    /// (the next review check, a task repair). Each job event goes to `emit`.
    pub fn step(&mut self, mut emit: impl FnMut(&JobEvent)) -> Result<()> {
        self.run_effects();
        let mut result = Ok(());
        for event in self.jobs.poll() {
            emit(&event);
            if let Err(error) = self.engine.on_event(event) {
                result = Err(format!("Could not record the job result: {error}"));
            }
        }
        self.run_effects();
        result
    }
    fn run_effects(&mut self) {
        for effect in std::mem::take(&mut self.engine.effects) {
            match effect {
                Effect::Start(request) => self.jobs.start(request),
                Effect::StartTask(request) => self.jobs.start_task(request),
                Effect::Cancel(id) => self.jobs.cancel(&id),
                // Clipboard, alerts and the assistant need the TUI; job events and
                // the saved workflow carry the same results.
                Effect::Clipboard(_)
                | Effect::Notify(_)
                | Effect::Implement(_)
                | Effect::Chat { .. } => {}
            }
        }
    }
    /// Stop every job of this process and record how each ended.
    pub fn shutdown(&mut self) {
        for event in self.jobs.shutdown(Duration::from_secs(3)) {
            let _ = self.engine.on_event(event);
        }
    }
    /// Answer the author's open questions and let it continue.
    pub fn answer(&mut self, answers: &[String]) -> Result<()> {
        for (index, text) in answers.iter().enumerate() {
            self.engine.set_answer(index, text)?;
        }
        self.engine.continue_answers()
    }
    /// Stop the running author job, else the running review.
    pub fn stop(&mut self) -> Result<()> {
        let workflow = self.engine.wf()?;
        if workflow.active_author().is_some() {
            self.engine.stop_author()
        } else if workflow.active_attempt().is_some() {
            self.engine.stop_review()
        } else {
            Err("No author or review job is running.".into())
        }
    }
    pub fn change_finding(&mut self, id: &str, change: &FindingChange) -> Result<()> {
        if let Some(decision) = change.decision {
            self.engine.decide(id, decision)?;
        }
        if let Some(resolution) = change.resolution {
            self.engine.resolve(id, resolution)?;
        }
        if let Some(include) = change.include
            && self.engine.finding_mut(id)?.include != include
        {
            self.engine.toggle_include(id)?;
        }
        if let Some(reason) = &change.reason {
            self.engine.set_text(id, true, reason)?;
        }
        if let Some(comment) = &change.comment {
            self.engine.set_text(id, false, comment)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::design_workflow::store::Temp;

    #[test]
    fn import_decide_and_idle_steps_need_no_provider() {
        let (state, project) = (Temp::new("run-state"), Temp::new("run-project"));
        std::fs::write(project.0.join("plan.md"), "# Plan\n").unwrap();
        let mut runner = Runner::open_in(&state.0, &project.0, "fake-codex".into()).unwrap();
        assert!(runner.stop().is_err());
        runner.engine.import("plan.md", "").unwrap();
        assert!(!runner.active());
        runner.step(|_| panic!("no job runs")).unwrap();
        assert!(
            runner
                .change_finding("missing", &FindingChange::default())
                .is_ok()
        );
        let change = FindingChange {
            decision: Some(Decision::Accepted),
            ..FindingChange::default()
        };
        assert!(runner.change_finding("missing", &change).is_err());
        assert_eq!(runner.engine.wf().unwrap().revisions.len(), 1);
    }
}
