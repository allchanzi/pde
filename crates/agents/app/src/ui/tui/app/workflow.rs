//! Composition of the design workflow feature with agent_session's job owner.
//! The feature emits effects; the app starts/cancels processes and returns events.
use super::input::Navigation;
use crate::features::{agent_session::Jobs, design_workflow::Effect};

/// What the host must surface after a pump. Only a confirmed implementation
/// handoff changes focus.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Signal {
    Clipboard(String),
    Notify(String),
    /// Paste the implementation prompt into the assistant (not sent), or copy
    /// it when no assistant runs. The one signal allowed to move focus, because
    /// the user confirmed exactly this handoff.
    Implement(String),
    /// Resume a finished job's conversation in the agent terminal; the user
    /// asked for exactly this, so it may move focus too.
    Chat {
        provider: crate::clients::Provider,
        model: Option<String>,
        cwd: std::path::PathBuf,
        resume: String,
    },
}

/// Forward queued workflow effects to the job owner and job events back.
pub(super) fn pump(nav: &mut Navigation, jobs: &mut Jobs) -> Vec<Signal> {
    nav.ux.workflow_jobs = jobs.active();
    let Some(workflow) = nav.workflow.as_mut() else {
        return Vec::new();
    };
    workflow.assistant = nav.has_session && nav.process_active;
    workflow.tick();
    let mut signals = Vec::new();
    for effect in workflow.take_effects() {
        match effect {
            Effect::Start(request) => jobs.start(request),
            Effect::StartTask(request) => jobs.start_task(request),
            Effect::Cancel(id) => jobs.cancel(&id),
            Effect::Clipboard(text) => signals.push(Signal::Clipboard(text)),
            Effect::Notify(text) => signals.push(Signal::Notify(text)),
            Effect::Implement(text) => signals.push(Signal::Implement(text)),
            Effect::Chat {
                provider,
                model,
                cwd,
                resume,
            } => signals.push(Signal::Chat {
                provider,
                model,
                cwd,
                resume,
            }),
        }
    }
    for event in jobs.poll() {
        workflow.on_event(event);
    }
    nav.ux.workflow_jobs = jobs.active();
    signals
}

#[cfg(test)]
#[path = "workflow_tests.rs"]
mod tests;
