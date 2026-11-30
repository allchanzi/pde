//! Workflow jobs as agents for the communication map and agent views. The
//! records use the shared evidence contracts; the app overlays them on the
//! observation snapshot. No files are read here, only the persisted model.
use super::{model::*, ui::DesignWorkflow};
use crate::contracts::{AgentRecord, Category, Communication};

use crate::contracts::workflow::{MAP_COORDINATOR as COORDINATOR, MAP_OBSERVATION_PREFIX};

fn excerpt(text: &str, limit: usize) -> String {
    let mut out: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        out.push('…');
    }
    out
}

fn status(state: JobState) -> &'static str {
    match state {
        JobState::Queued | JobState::Running => "ongoing",
        JobState::Succeeded => "completed",
        JobState::Failed | JobState::Cancelled | JobState::Interrupted => "error",
    }
}

impl DesignWorkflow {
    /// Agents (coordinator, author jobs, reviewer checks) and their delegations.
    pub fn map_overlay(&self) -> (Vec<AgentRecord>, Vec<Communication>) {
        let Some(workflow) = self.workflow() else {
            return (Vec::new(), Vec::new());
        };
        if workflow.author_jobs.is_empty() && workflow.attempts.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let mut records = vec![AgentRecord {
            id: COORDINATOR.into(),
            name: "Design workflow".into(),
            parent: String::new(),
            assignment: format!(
                "FleetUI design workflow for {}. {}",
                workflow.document,
                match &workflow.origin {
                    Origin::Brief => format!("Brief: {}", excerpt(&workflow.brief, 600)),
                    Origin::Imported { original } => format!("Imported {original}."),
                }
            ),
            messages: Vec::new(),
            last_message_time: String::new(),
        }];
        let mut calls = Vec::new();
        let context = if workflow.evidence.is_empty() {
            "none".to_owned()
        } else {
            workflow.evidence.join(", ")
        };
        for job in &workflow.author_jobs {
            let id = format!("design-author-{}", &job.id[..8.min(job.id.len())]);
            let kind = job.kind.label();
            let feedback = job
                .feedback
                .as_ref()
                .and_then(|f| workflow.feedback.iter().find(|r| &r.id == f));
            let assignment = match (job.kind, feedback) {
                (AuthorKind::Revision, Some(feedback)) => format!(
                    "Revise v{} of {} using the feedback ({}):\n{}",
                    job.base_revision.unwrap_or(0),
                    workflow.document,
                    if feedback.findings.is_empty() {
                        "free-text request only".into()
                    } else {
                        feedback.findings.join(", ")
                    },
                    excerpt(&feedback.text, 1500)
                ),
                (AuthorKind::Split, _) => format!(
                    "Split approved v{} of {} into implementation tasks.",
                    job.base_revision.unwrap_or(0),
                    workflow.document
                ),
                _ => format!(
                    "Write {} from the brief. Context files: {context}. Answers so far: {}.\nBrief: {}",
                    workflow.document,
                    workflow
                        .exchanges
                        .iter()
                        .filter(|e| e.sent)
                        .map(|e| e.answers.len())
                        .sum::<usize>(),
                    excerpt(&workflow.brief, 1200)
                ),
            };
            let result = match job.state {
                JobState::Succeeded => job.result.clone().unwrap_or_default(),
                JobState::Queued | JobState::Running => "Working…".into(),
                _ => job
                    .error
                    .clone()
                    .unwrap_or_else(|| job.state.label().into()),
            };
            records.push(AgentRecord {
                id: id.clone(),
                name: format!("Author ({kind})"),
                parent: COORDINATOR.into(),
                assignment: assignment.clone(),
                messages: vec![
                    ("Assignment".into(), assignment.clone()),
                    (job.state.label().into(), result.clone()),
                ],
                last_message_time: String::new(),
            });
            calls.push(Communication {
                observation_id: format!("{MAP_OBSERVATION_PREFIX}{}", job.id),
                agent: COORDINATOR.into(),
                tool: "spawn_agent".into(),
                call: job.id.clone(),
                target: id,
                // Readable event title on the map (no skill category is set).
                skill: format!("Author ({kind})"),
                input: assignment,
                output: result,
                status: status(job.state),
                started: job.created,
                finished: job.finished,
                categories: vec![Category::Agents],
            });
        }
        for attempt in &workflow.attempts {
            for check in &attempt.checks {
                let id = format!("design-review-{}", &check.job[..8.min(check.job.len())]);
                let assignment = format!(
                    "{} review of frozen v{} (SHA-256 {}), review attempt {}. Context files: {}. Fresh read-only process; no author discussion or earlier reports.",
                    check.perspective.title(),
                    attempt.revision,
                    &attempt.document_digest[..12.min(attempt.document_digest.len())],
                    attempt.number,
                    if attempt.evidence.is_empty() {
                        "none".into()
                    } else {
                        attempt
                            .evidence
                            .iter()
                            .map(|e| e.path.clone())
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                );
                let findings: Vec<String> = workflow
                    .findings
                    .iter()
                    .filter(|f| f.job == check.job)
                    .map(|f| format!("{} [{}] {}", f.id, f.severity.label(), f.title))
                    .collect();
                let result = match check.state {
                    JobState::Succeeded => format!(
                        "{} finding(s). {}\n{}",
                        check.findings.unwrap_or(0),
                        check.summary.clone().unwrap_or_default(),
                        findings.join("\n")
                    ),
                    JobState::Queued => "Queued".into(),
                    JobState::Running => "Reviewing…".into(),
                    _ => check
                        .error
                        .clone()
                        .unwrap_or_else(|| check.state.label().into()),
                };
                records.push(AgentRecord {
                    id: id.clone(),
                    name: format!(
                        "Reviewer: {} (Review {}, v{})",
                        check.perspective.title(),
                        attempt.number,
                        attempt.revision
                    ),
                    parent: COORDINATOR.into(),
                    assignment: assignment.clone(),
                    messages: vec![
                        ("Assignment".into(), assignment.clone()),
                        (check.state.label().into(), result.clone()),
                    ],
                    last_message_time: String::new(),
                });
                calls.push(Communication {
                    observation_id: format!("{MAP_OBSERVATION_PREFIX}{}", check.job),
                    agent: COORDINATOR.into(),
                    tool: "spawn_agent".into(),
                    call: check.job.clone(),
                    target: id,
                    skill: format!(
                        "Reviewer: {} (Review {}, v{})",
                        check.perspective.title(),
                        attempt.number,
                        attempt.revision
                    ),
                    input: assignment,
                    output: result,
                    status: status(check.state),
                    started: attempt.created,
                    finished: check.finished,
                    categories: vec![Category::Agents],
                });
            }
        }
        (records, calls)
    }
}
