//! GitLab pipelines, jobs, traces, environments and deployments (`glab api`).
//! A stage is a non-mutating heading; a job retry is never a pipeline retry.
use std::sync::Arc;

use serde_json::Value;

use super::{PAGE, log, short_sha};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Jump, Loader, Open, Page, Row, RowData, TextLine, Tone};
use crate::shared::form::Filters;
use crate::shared::identity::RepoRef;
use crate::shared::time;

const RUNNING: [&str; 6] = [
    "running",
    "pending",
    "created",
    "preparing",
    "waiting_for_resource",
    "scheduled",
];

pub fn list(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    if filters.get("dataset") == "Environments" {
        return environments(repo, page);
    }
    let status = filters.get("status");
    let path = cli::with_query(
        &format!("projects/{}/pipelines", repo.gl_id()),
        &[
            ("per_page", PAGE.to_string()),
            ("page", page.to_string()),
            ("ref", filters.get("branch")),
            (
                "status",
                if status == "Any" {
                    String::new()
                } else {
                    status
                },
            ),
        ],
    );
    let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
    let more = items.len() >= PAGE;
    let rows = items
        .iter()
        .map(|p| {
            let id = cli::num(p, "id").unwrap_or(0).to_string();
            let state = cli::s(p, "status").to_uppercase();
            Row::new(
                format!("pipeline:{id}"),
                format!("pipeline #{id}"),
                vec![
                    Cell::fixed(format!("#{id}"), 11, Tone::Accent),
                    Cell::flex(cli::s(p, "ref")),
                    Cell::fixed(short_sha(cli::s(p, "sha")), 8, Tone::Muted).optional(3),
                    Cell::fixed(state.clone(), 10, state_tone(&state)),
                    Cell::fixed(cli::s(p, "source"), 18, Tone::Muted).optional(2),
                    Cell::fixed(time::ago(cli::s(p, "updated_at")), 5, Tone::Muted).optional(1),
                ],
            )
            .url(cli::opt(p, "web_url"))
            .actions(super::write::run_actions(repo, &id))
            .open(Open::Load(super::run_detail(repo, &id)))
        })
        .collect();
    Ok(Page { rows, more })
}

pub fn pipeline_detail(repo: &RepoRef, id: &str) -> Result<Detail, CliError> {
    let base = format!("projects/{}/pipelines/{id}", repo.gl_id());
    let p = cli::api_json(repo.provider, &repo.host, &base)?;
    let mut jobs = cli::array(cli::api_json(
        repo.provider,
        &repo.host,
        &format!("{base}/jobs?per_page=100"),
    )?)?;
    jobs.sort_by_key(|j| cli::num(j, "id").unwrap_or(0));
    let status = cli::s(&p, "status").to_owned();
    let state = status.to_uppercase();

    let mut stages: Vec<String> = Vec::new();
    for job in &jobs {
        let stage = cli::s(job, "stage").to_owned();
        if !stages.contains(&stage) {
            stages.push(stage);
        }
    }
    let mut rows = Vec::new();
    let mut manual = None;
    for stage in &stages {
        rows.push(
            Row::new(
                format!("stage:{stage}"),
                "",
                vec![
                    Cell::flex(stage.clone()),
                    Cell::fixed("stage", 7, Tone::Muted),
                ],
            )
            .data(RowData::Heading),
        );
        for job in jobs.iter().filter(|j| cli::s(j, "stage") == stage) {
            let job_state = cli::s(job, "status").to_uppercase();
            let environment = cli::ps(job, &["environment", "name"]).to_owned();
            if job_state == "MANUAL" && manual.is_none() {
                manual = Some(if environment.is_empty() {
                    "Environment unknown".to_owned()
                } else {
                    format!("Environment: {environment}")
                });
            }
            rows.push(job_row(repo, job, &environment));
        }
    }
    let header = vec![
        TextLine::tone(
            format!("Pipeline #{id} · {}", cli::s(&p, "source")),
            Tone::Heading,
        ),
        TextLine::new(format!(
            "Ref {} · SHA {} · ",
            cli::s(&p, "ref"),
            short_sha(cli::s(&p, "sha"))
        ))
        .push(state.clone(), state_tone(&state)),
    ];
    let mut footer = Vec::new();
    if let Some(env) = manual {
        footer.push(TextLine::tone(
            format!("A manual job has not run. {env}"),
            Tone::Warn,
        ));
        footer.push(TextLine::tone(
            "Run manual job is planned for M1; it will review project, pipeline, job and ref first.",
            Tone::Muted,
        ));
    }
    let mut detail = Detail::list(
        format!("pipeline:{id}"),
        format!("Pipeline #{id} - jobs"),
        header,
        rows,
    )
    .url(cli::opt(&p, "web_url"))
    .footer(footer);
    if RUNNING.contains(&status.as_str()) {
        let repo = repo.clone();
        let id = id.to_owned();
        detail.live = Some(Arc::new(move || pipeline_detail(&repo, &id)));
    }
    Ok(detail.actions(super::write::run_actions(repo, id)))
}

fn job_row(repo: &RepoRef, job: &Value, environment: &str) -> Row {
    let id = cli::num(job, "id").unwrap_or(0).to_string();
    let name = cli::s(job, "name").to_owned();
    let state = cli::s(job, "status").to_uppercase();
    let loader_repo = repo.clone();
    let loader_id = id.clone();
    let loader: Loader = Arc::new(move || job_log(&loader_repo, &loader_id));
    Row::new(
        format!("job:{id}"),
        format!("job #{id} {name}"),
        vec![
            Cell::fixed("", 2, Tone::Normal),
            Cell::flex(name),
            Cell::fixed(state.clone(), 10, state_tone(&state)),
            Cell::fixed(environment, 14, Tone::Accent).optional(1),
        ],
    )
    .url(cli::opt(job, "web_url"))
    .actions(super::write::job_actions(repo, &id))
    .open(Open::Load(loader))
}

fn job_log(repo: &RepoRef, id: &str) -> Result<Detail, CliError> {
    let base = format!("projects/{}/jobs/{id}", repo.gl_id());
    let job = cli::api_json(repo.provider, &repo.host, &base)?;
    let status = cli::s(&job, "status").to_owned();
    let state = status.to_uppercase();
    let environment = cli::ps(&job, &["environment", "name"]);
    let mut lines = vec![
        TextLine::tone(format!("Job #{id} {}", cli::s(&job, "name")), Tone::Heading),
        TextLine::new(format!(
            "Stage {} · pipeline #{} · ref {} · ",
            cli::s(&job, "stage"),
            cli::num(cli::path(&job, &["pipeline"]), "id").unwrap_or(0),
            cli::s(&job, "ref"),
        ))
        .push(state.clone(), state_tone(&state)),
        TextLine::tone(
            if environment.is_empty() {
                "Environment unknown".to_owned()
            } else {
                format!("Environment: {environment}")
            },
            Tone::Muted,
        ),
        TextLine::blank(),
    ];
    let mut notice = None;
    match cli::api_text(repo.provider, &repo.host, &format!("{base}/trace")) {
        Ok(raw) if raw.trim().is_empty() => {
            lines.push(TextLine::tone("No log output yet.", Tone::Muted))
        }
        Ok(raw) => {
            let (log_lines, cut) = log::lines(&raw, false);
            lines.extend(log_lines);
            notice = cut;
        }
        Err(CliError::NotFound(_)) => {
            lines.push(TextLine::tone("This job has no log.", Tone::Muted))
        }
        Err(error) => return Err(error),
    }
    let mut detail = Detail::raw(format!("job:{id}"), format!("Job #{id} - log"), lines)
        .url(cli::opt(&job, "web_url"))
        .notice(notice);
    detail.log = true;
    if RUNNING.contains(&status.as_str()) {
        let repo = repo.clone();
        let id = id.to_owned();
        detail.live = Some(Arc::new(move || job_log(&repo, &id)));
    }
    Ok(detail.actions(super::write::job_actions(repo, id)))
}

fn environments(repo: &RepoRef, page: usize) -> Result<Page, CliError> {
    let items = cli::array(cli::api_json(
        repo.provider,
        &repo.host,
        &format!(
            "projects/{}/environments?per_page={PAGE}&page={page}",
            repo.gl_id()
        ),
    )?)?;
    let more = items.len() >= PAGE;
    let rows = items
        .iter()
        .map(|env| {
            let env_id = cli::num(env, "id").unwrap_or(0);
            let name = cli::s(env, "name").to_owned();
            // The single-environment endpoint carries the last deployment.
            let full = cli::api_json(
                repo.provider,
                &repo.host,
                &format!("projects/{}/environments/{env_id}", repo.gl_id()),
            )
            .ok();
            let last = full
                .as_ref()
                .map(|f| cli::path(f, &["last_deployment"]).clone())
                .filter(|d| !d.is_null());
            let (reference, sha, state, when) = match &last {
                Some(d) => (
                    cli::s(d, "ref").to_owned(),
                    short_sha(cli::s(d, "sha")),
                    cli::s(d, "status").to_uppercase(),
                    cli::s(d, "created_at").to_owned(),
                ),
                None => (
                    String::new(),
                    String::new(),
                    "NO DEPLOYMENTS".to_owned(),
                    String::new(),
                ),
            };
            let loader_repo = repo.clone();
            let loader_name = name.clone();
            let loader: Loader = Arc::new(move || environment_history(&loader_repo, &loader_name));
            Row::new(
                format!("env:{name}"),
                format!("environment {name}"),
                vec![
                    Cell::flex(name.clone()),
                    Cell::fixed(cli::s(env, "state").to_uppercase(), 9, Tone::Muted).optional(4),
                    Cell::fixed(reference, 14, Tone::Muted).optional(2),
                    Cell::fixed(sha, 8, Tone::Muted).optional(3),
                    Cell::fixed(state.clone(), 15, state_tone(&state)),
                    Cell::fixed(time::ago(&when), 5, Tone::Muted).optional(1),
                ],
            )
            .url(Some(format!("{}/-/environments/{env_id}", repo.web_url())))
            .open(Open::Load(loader))
        })
        .collect();
    Ok(Page { rows, more })
}

fn environment_history(repo: &RepoRef, environment: &str) -> Result<Detail, CliError> {
    let path = cli::with_query(
        &format!("projects/{}/deployments", repo.gl_id()),
        &[
            ("environment", environment.into()),
            ("order_by", "created_at".into()),
            ("sort", "desc".into()),
            ("per_page", PAGE.to_string()),
        ],
    );
    let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
    let rows: Vec<Row> = items
        .iter()
        .map(|d| {
            let id = cli::num(d, "id").unwrap_or(0);
            let state = cli::s(d, "status").to_uppercase();
            Row::new(
                format!("deployment:{id}"),
                format!("deployment {id}"),
                vec![
                    Cell::fixed(state.clone(), 10, state_tone(&state)),
                    Cell::fixed(cli::s(d, "ref"), 16, Tone::Accent),
                    Cell::fixed(short_sha(cli::s(d, "sha")), 8, Tone::Muted),
                    Cell::flex(cli::ps(d, &["user", "username"])),
                    Cell::fixed(time::ago(cli::s(d, "created_at")), 5, Tone::Muted),
                ],
            )
            .open(Open::Child(Box::new(deployment_detail(environment, d))))
        })
        .collect();
    let header = vec![TextLine::tone(
        format!(
            "{environment} · {} deployments · SUCCESS belongs to a deployment, not the environment",
            rows.len()
        ),
        Tone::Muted,
    )];
    Ok(Detail::list(
        format!("env:{environment}"),
        format!("Environment {environment} - deployments"),
        header,
        rows,
    ))
}

fn deployment_detail(environment: &str, d: &Value) -> Detail {
    let id = cli::num(d, "id").unwrap_or(0);
    let state = cli::s(d, "status").to_uppercase();
    let job = cli::path(d, &["deployable"]);
    let pipeline = cli::num(cli::path(job, &["pipeline"]), "id");
    let header = vec![
        TextLine::tone(format!("Deployment {id} to {environment}"), Tone::Heading),
        TextLine::new("Status: ").push(state.clone(), state_tone(&state)),
        TextLine::new(format!(
            "Ref {} · SHA {}",
            cli::s(d, "ref"),
            cli::s(d, "sha")
        )),
        TextLine::new(format!(
            "Created {} by {}",
            time::stamp(cli::s(d, "created_at")),
            cli::ps(d, &["user", "username"])
        )),
        TextLine::blank(),
    ];
    let rows = match pipeline {
        Some(pid) => vec![
            Row::new(
                format!("pipeline:{pid}"),
                format!("pipeline #{pid}"),
                vec![Cell::flex(format!(
                    "Source pipeline #{pid} · job {}",
                    cli::s(job, "name")
                ))],
            )
            .url(cli::opt(job, "web_url"))
            .open(Open::Jump(Jump::Run(pid.to_string()))),
        ],
        None => vec![Row::message(
            "no-source",
            "No documented source job.",
            Tone::Muted,
        )],
    };
    Detail::list(
        format!("deployment:{id}"),
        format!("Deployment {id}"),
        header,
        rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deployment_links_its_pipeline() {
        let d = json!({"id": 9, "status": "success", "ref": "main", "sha": "abc",
                       "deployable": {"name": "deploy", "pipeline": {"id": 812}}});
        let detail = deployment_detail("production", &d);
        let crate::shared::doc::Body::List { rows, .. } = detail.body else {
            panic!("list");
        };
        assert!(matches!(&rows[0].open, Open::Jump(Jump::Run(id)) if id == "812"));
    }
}
