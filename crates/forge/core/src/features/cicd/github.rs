//! GitHub Actions runs, workflows, jobs and logs (`gh run`, `gh workflow`,
//! `gh api`), and environments/deployments through the REST API.
use std::sync::Arc;

use serde_json::Value;

use super::{PAGE, gh_state, log, short_sha};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Jump, Loader, Open, Page, Row, TextLine, Tone};
use crate::shared::form::Filters;
use crate::shared::identity::RepoRef;
use crate::shared::time;

const RUN_FIELDS: &str = "databaseId,number,displayTitle,headBranch,headSha,status,conclusion,createdAt,workflowName,event,url";

pub fn list(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    match filters.get("dataset").as_str() {
        "Workflows" => workflows(repo, page),
        "Environments" => environments(repo, page),
        _ => runs(repo, filters, page),
    }
}

fn runs(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    let limit = (PAGE * page).to_string();
    let target = repo.full();
    let status = filters.get("status");
    let status = if status == "Any" {
        String::new()
    } else {
        status
    };
    let values = [
        ("--branch", filters.get("branch")),
        ("--status", status),
        ("--workflow", filters.get("workflow")),
    ];
    let mut args = vec![
        "run", "list", "-R", &target, "--limit", &limit, "--json", RUN_FIELDS,
    ];
    for (flag, value) in &values {
        if !value.is_empty() {
            args.push(flag);
            args.push(value);
        }
    }
    let items = cli::array(cli::parse_json(&cli::run("gh", &args, &repo.host)?)?)?;
    let more = items.len() >= PAGE * page;
    Ok(Page {
        rows: items.iter().map(|item| run_row(repo, item)).collect(),
        more,
    })
}

fn run_row(repo: &RepoRef, item: &Value) -> Row {
    let id = cli::num(item, "databaseId").unwrap_or(0).to_string();
    let state = gh_state(cli::s(item, "status"), cli::s(item, "conclusion"));
    Row::new(
        format!("run:{id}"),
        format!("run {id}"),
        vec![
            Cell::fixed(state.clone(), 12, state_tone(&state)),
            Cell::fixed(cli::s(item, "workflowName"), 18, Tone::Accent).optional(2),
            Cell::flex(cli::s(item, "displayTitle")),
            Cell::fixed(cli::s(item, "headBranch"), 14, Tone::Muted).optional(3),
            Cell::fixed(short_sha(cli::s(item, "headSha")), 8, Tone::Muted).optional(4),
            Cell::fixed(time::ago(cli::s(item, "createdAt")), 5, Tone::Muted).optional(1),
        ],
    )
    .url(cli::opt(item, "url"))
    .actions(super::write::run_actions(repo, &id))
    .open(Open::Load(super::run_detail(repo, &id)))
}

fn workflows(repo: &RepoRef, page: usize) -> Result<Page, CliError> {
    let limit = (PAGE * page).to_string();
    let target = repo.full();
    let items = cli::array(cli::parse_json(&cli::run(
        "gh",
        &[
            "workflow",
            "list",
            "--all",
            "-R",
            &target,
            "--limit",
            &limit,
            "--json",
            "id,name,path,state",
        ],
        &repo.host,
    )?)?)?;
    let more = items.len() >= PAGE * page;
    let rows = items
        .iter()
        .map(|item| {
            let id = cli::num(item, "id").unwrap_or(0).to_string();
            let name = cli::s(item, "name").to_owned();
            let state = cli::s(item, "state").to_uppercase();
            let loader_repo = repo.clone();
            let loader_id = id.clone();
            let loader_name = name.clone();
            let loader: Loader =
                Arc::new(move || workflow_runs(&loader_repo, &loader_id, &loader_name));
            Row::new(
                format!("workflow:{id}"),
                format!("workflow {name}"),
                vec![
                    Cell::flex(name.clone()),
                    Cell::fixed(cli::s(item, "path"), 32, Tone::Muted).optional(1),
                    Cell::fixed(state.clone(), 18, state_tone(&state)),
                ],
            )
            .url(Some(format!(
                "{}/actions/workflows/{}",
                repo.web_url(),
                cli::s(item, "path").rsplit('/').next().unwrap_or("")
            )))
            .open(Open::Load(loader))
        })
        .collect();
    Ok(Page { rows, more })
}

fn workflow_runs(repo: &RepoRef, id: &str, name: &str) -> Result<Detail, CliError> {
    let target = repo.full();
    let limit = PAGE.to_string();
    let items = cli::array(cli::parse_json(&cli::run(
        "gh",
        &[
            "run",
            "list",
            "-R",
            &target,
            "--workflow",
            id,
            "--limit",
            &limit,
            "--json",
            RUN_FIELDS,
        ],
        &repo.host,
    )?)?)?;
    let rows: Vec<Row> = items.iter().map(|item| run_row(repo, item)).collect();
    let header = vec![TextLine::tone(
        format!(
            "Last {} runs of {name} · Space Space → Run pipeline dispatches it",
            rows.len()
        ),
        Tone::Muted,
    )];
    Ok(Detail::list(
        format!("workflow:{id}"),
        format!("Workflow {name} - runs"),
        header,
        rows,
    ))
}

pub fn run_detail(repo: &RepoRef, id: &str) -> Result<Detail, CliError> {
    let target = repo.full();
    let v = cli::parse_json(&cli::run(
        "gh",
        &[
            "run",
            "view",
            id,
            "-R",
            &target,
            "--json",
            &format!("{RUN_FIELDS},jobs"),
        ],
        &repo.host,
    )?)?;
    let status = cli::s(&v, "status");
    let state = gh_state(status, cli::s(&v, "conclusion"));
    let jobs = v
        .get("jobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rows: Vec<Row> = jobs.iter().map(|job| job_row(repo, job)).collect();
    let header = vec![
        TextLine::tone(cli::s(&v, "displayTitle"), Tone::Heading),
        TextLine::new(format!(
            "{} · run #{} · {} · Ref {} · SHA {} · ",
            cli::s(&v, "workflowName"),
            cli::num(&v, "number").unwrap_or(0),
            cli::s(&v, "event"),
            cli::s(&v, "headBranch"),
            short_sha(cli::s(&v, "headSha")),
        ))
        .push(state.clone(), state_tone(&state)),
    ];
    let artifacts = cli::api_json(
        repo.provider,
        &repo.host,
        &format!("repos/{}/actions/runs/{id}/artifacts", repo.path),
    )
    .ok()
    .and_then(|a| a.get("artifacts").and_then(Value::as_array).cloned())
    .unwrap_or_default();
    let mut footer = Vec::new();
    if !artifacts.is_empty() {
        footer.push(TextLine::tone(
            "Artifacts (Space Space → Download artifact):",
            Tone::Heading,
        ));
        for a in &artifacts {
            let size = cli::num(a, "size_in_bytes").map_or("size UNKNOWN".into(), human_size);
            let expired = if cli::boolean(a, "expired") {
                " · EXPIRED"
            } else {
                ""
            };
            footer.push(TextLine::new(format!(
                "  {} · {size}{expired}",
                cli::s(a, "name")
            )));
        }
    }
    let mut detail = Detail::list(
        format!("run:{id}"),
        format!("Run {id} - jobs"),
        header,
        rows,
    )
    .url(cli::opt(&v, "url"))
    .footer(footer);
    if !status.eq_ignore_ascii_case("completed") {
        let repo = repo.clone();
        let id = id.to_owned();
        detail.live = Some(Arc::new(move || run_detail(&repo, &id)));
    }
    Ok(detail.actions(super::write::run_actions(repo, id)))
}

fn job_row(repo: &RepoRef, job: &Value) -> Row {
    let id = cli::num(job, "databaseId").unwrap_or(0).to_string();
    let name = cli::s(job, "name").to_owned();
    let state = gh_state(cli::s(job, "status"), cli::s(job, "conclusion"));
    let duration = match (
        time::parse(cli::s(job, "startedAt")),
        time::parse(cli::s(job, "completedAt")),
    ) {
        (Some(a), Some(b)) if b >= a => time::duration(b - a),
        _ => String::new(),
    };
    let steps: Vec<(String, String)> = job
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .map(|s| {
                    (
                        cli::s(s, "name").to_owned(),
                        gh_state(cli::s(s, "status"), cli::s(s, "conclusion")),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let loader_repo = repo.clone();
    let loader_id = id.clone();
    let loader_name = name.clone();
    let loader: Loader = Arc::new(move || job_log(&loader_repo, &loader_id, &loader_name, &steps));
    Row::new(
        format!("job:{id}"),
        format!("job {name}"),
        vec![
            Cell::fixed(state.clone(), 12, state_tone(&state)),
            Cell::flex(name),
            Cell::fixed(duration, 7, Tone::Muted).optional(1),
        ],
    )
    .url(cli::opt(job, "url"))
    .actions(super::write::job_actions(repo, &id))
    .open(Open::Load(loader))
}

fn job_log(
    repo: &RepoRef,
    id: &str,
    name: &str,
    steps: &[(String, String)],
) -> Result<Detail, CliError> {
    let job = cli::api_json(
        repo.provider,
        &repo.host,
        &format!("repos/{}/actions/jobs/{id}", repo.path),
    )?;
    let status = cli::s(&job, "status");
    let state = gh_state(status, cli::s(&job, "conclusion"));
    let mut lines = vec![
        TextLine::tone(format!("Job {name}"), Tone::Heading),
        TextLine::new("State: ").push(state.clone(), state_tone(&state)),
    ];
    for (step, step_state) in steps {
        lines.push(
            TextLine::new("  ")
                .push(format!("{step_state:<12}"), state_tone(step_state))
                .push(step.clone(), Tone::Normal),
        );
    }
    lines.push(TextLine::blank());
    let mut notice = None;
    match cli::api_text(
        repo.provider,
        &repo.host,
        &format!("repos/{}/actions/jobs/{id}/logs", repo.path),
    ) {
        Ok(raw) => {
            let (log_lines, cut) = log::lines(&raw, true);
            lines.extend(log_lines);
            notice = cut;
        }
        Err(_) if !status.eq_ignore_ascii_case("completed") => {
            lines.push(TextLine::tone(
                "GitHub provides the log after the job finishes; this view refreshes.",
                Tone::Warn,
            ));
        }
        Err(error) => return Err(error),
    }
    let mut detail = Detail::raw(format!("job:{id}"), format!("Job {name} - log"), lines)
        .url(cli::opt(&job, "html_url"))
        .notice(notice);
    detail.log = true;
    if !status.eq_ignore_ascii_case("completed") {
        let repo = repo.clone();
        let id = id.to_owned();
        let name = name.to_owned();
        let steps = steps.to_vec();
        detail.live = Some(Arc::new(move || job_log(&repo, &id, &name, &steps)));
    }
    Ok(detail.actions(super::write::job_actions(repo, id)))
}

fn human_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
        _ => format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0),
    }
}

fn environments(repo: &RepoRef, page: usize) -> Result<Page, CliError> {
    let v = cli::api_json(
        repo.provider,
        &repo.host,
        &format!(
            "repos/{}/environments?per_page={PAGE}&page={page}",
            repo.path
        ),
    )?;
    let envs = v
        .get("environments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total = cli::num(&v, "total_count").unwrap_or(0) as usize;
    let more = total > PAGE * page;
    let rows = envs
        .iter()
        .map(|env| {
            let name = cli::s(env, "name").to_owned();
            let last = latest_deployments(repo, &name, 1)
                .ok()
                .and_then(|d| d.into_iter().next());
            let (reference, sha, state, when) = match &last {
                Some(d) => (
                    cli::s(d, "ref").to_owned(),
                    short_sha(cli::s(d, "sha")),
                    deployment_state(repo, d),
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
                    Cell::fixed(reference, 14, Tone::Muted).optional(2),
                    Cell::fixed(sha, 8, Tone::Muted).optional(3),
                    Cell::fixed(state.clone(), 15, state_tone(&state)),
                    Cell::fixed(time::ago(&when), 5, Tone::Muted).optional(1),
                ],
            )
            .url(cli::opt(env, "html_url"))
            .open(Open::Load(loader))
        })
        .collect();
    Ok(Page { rows, more })
}

fn latest_deployments(
    repo: &RepoRef,
    environment: &str,
    count: usize,
) -> Result<Vec<Value>, CliError> {
    let path = cli::with_query(
        &format!("repos/{}/deployments", repo.path),
        &[
            ("environment", environment.into()),
            ("per_page", count.to_string()),
        ],
    );
    cli::array(cli::api_json(repo.provider, &repo.host, &path)?)
}

/// State of the latest status of a deployment; UNKNOWN when none is reported.
fn deployment_state(repo: &RepoRef, deployment: &Value) -> String {
    let Some(id) = cli::num(deployment, "id") else {
        return "UNKNOWN".into();
    };
    cli::api_json(
        repo.provider,
        &repo.host,
        &format!("repos/{}/deployments/{id}/statuses?per_page=1", repo.path),
    )
    .and_then(cli::array)
    .ok()
    .and_then(|s| s.first().map(|s| cli::s(s, "state").to_uppercase()))
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "UNKNOWN".into())
}

fn environment_history(repo: &RepoRef, environment: &str) -> Result<Detail, CliError> {
    let deployments = latest_deployments(repo, environment, PAGE)?;
    let rows: Vec<Row> = deployments
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let id = cli::num(d, "id").unwrap_or(0);
            // Status lookups cost one call each; later rows say UNKNOWN until opened.
            let state = if i < 10 {
                deployment_state(repo, d)
            } else {
                "UNKNOWN".into()
            };
            let loader_repo = repo.clone();
            let loader_env = environment.to_owned();
            let deployment = d.clone();
            let loader: Loader =
                Arc::new(move || deployment_detail(&loader_repo, &loader_env, &deployment));
            Row::new(
                format!("deployment:{id}"),
                format!("deployment {id}"),
                vec![
                    Cell::fixed(state.clone(), 12, state_tone(&state)),
                    Cell::fixed(cli::s(d, "ref"), 16, Tone::Accent),
                    Cell::fixed(short_sha(cli::s(d, "sha")), 8, Tone::Muted),
                    Cell::flex(cli::ps(d, &["creator", "login"])),
                    Cell::fixed(time::ago(cli::s(d, "created_at")), 5, Tone::Muted),
                ],
            )
            .open(Open::Load(loader))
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
    )
    .url(Some(format!(
        "{}/deployments/{}",
        repo.web_url(),
        crate::shared::identity::encode(environment)
    ))))
}

fn deployment_detail(repo: &RepoRef, environment: &str, d: &Value) -> Result<Detail, CliError> {
    let id = cli::num(d, "id").unwrap_or(0);
    let statuses = cli::api_json(
        repo.provider,
        &repo.host,
        &format!("repos/{}/deployments/{id}/statuses?per_page=30", repo.path),
    )
    .and_then(cli::array)?;
    let header = vec![
        TextLine::tone(format!("Deployment {id} to {environment}"), Tone::Heading),
        TextLine::new(format!(
            "Ref {} · SHA {}",
            cli::s(d, "ref"),
            cli::s(d, "sha")
        )),
        TextLine::new(format!(
            "Created {} by {}",
            time::stamp(cli::s(d, "created_at")),
            cli::ps(d, &["creator", "login"])
        )),
        TextLine::blank(),
        TextLine::tone(
            "Status history · Enter opens the source run or the log URL",
            Tone::Muted,
        ),
    ];
    let rows = statuses
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let state = cli::s(s, "state").to_uppercase();
            let url = cli::opt(s, "log_url").or_else(|| cli::opt(s, "target_url"));
            let run = url
                .as_deref()
                .and_then(|u| u.split("/actions/runs/").nth(1))
                .map(|rest| {
                    rest.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                })
                .filter(|id| !id.is_empty());
            let open = match (&run, &url) {
                (Some(id), _) => Open::Jump(Jump::Run(id.clone())),
                (None, Some(url)) => Open::Web(url.clone()),
                _ => Open::Nothing,
            };
            Row::new(
                format!("status:{i}"),
                format!("status {state}"),
                vec![
                    Cell::fixed(state.clone(), 12, state_tone(&state)),
                    Cell::flex(cli::s(s, "description")),
                    Cell::fixed(time::ago(cli::s(s, "created_at")), 5, Tone::Muted),
                ],
            )
            .url(url)
            .open(open)
        })
        .collect();
    Ok(Detail::list(
        format!("deployment:{id}"),
        format!("Deployment {id}"),
        header,
        rows,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn run_rows_keep_native_identity() {
        let repo = RepoRef::new(
            crate::shared::identity::Provider::GitHub,
            "github.com",
            "team/payments",
        );
        let row = run_row(
            &repo,
            &json!({"databaseId": 42719831288u64, "status": "completed", "conclusion": "failure",
                    "workflowName": "CI", "displayTitle": "Fix", "headBranch": "main", "headSha": "a83f29d0"}),
        );
        assert_eq!(row.key, "run:42719831288");
        assert_eq!(row.cells[0].text, "FAILURE");
        assert_eq!(row.cells[4].text, "a83f29d");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KiB");
    }
}
