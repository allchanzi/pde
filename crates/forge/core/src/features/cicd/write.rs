//! CI/CD write actions at their exact native level: a GitHub workflow run,
//! its failed jobs or one job; a GitLab pipeline or one job. A dispatch is
//! never mistaken for a started run, and nothing is retried automatically.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::short_sha;
use crate::shared::action::{
    Action, Builder, Ctx, Executor, Field, Outcome, Refresh, Reviewer, Spec, Style, Values,
    check_target,
};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::{TextLine, Tone};
use crate::shared::identity::{Provider, RepoRef, encode};
use crate::shared::time;

const RUN_PIPELINE: &str = "Run pipeline";

pub fn view_actions(repo: &RepoRef) -> Vec<Action> {
    vec![Action::form(RUN_PIPELINE, run_pipeline(repo))]
}

/// Actions of a GitHub run or GitLab pipeline.
pub fn run_actions(repo: &RepoRef, id: &str) -> Vec<Action> {
    match repo.provider {
        Provider::GitHub => vec![
            Action::form("Rerun workflow run", gh_run_action(repo, id, RunOp::Rerun)),
            Action::form(
                "Rerun failed jobs",
                gh_run_action(repo, id, RunOp::RerunFailed),
            ),
            Action::form("Cancel run", gh_run_action(repo, id, RunOp::Cancel)),
            Action::form("Download artifact", gh_download(repo, id)),
        ],
        Provider::GitLab => vec![
            Action::form("Retry failed jobs", gl_pipeline_action(repo, id, false)),
            Action::form("Cancel pipeline", gl_pipeline_action(repo, id, true)),
        ],
    }
}

/// Actions of one job.
pub fn job_actions(repo: &RepoRef, id: &str) -> Vec<Action> {
    match repo.provider {
        Provider::GitHub => vec![Action::form("Rerun job", gh_rerun_job(repo, id))],
        Provider::GitLab => vec![
            Action::form("Retry job", gl_job_action(repo, id, JobOp::Retry)),
            Action::form("Cancel job", gl_job_action(repo, id, JobOp::Cancel)),
            Action::form("Run manual job", gl_job_action(repo, id, JobOp::Play)),
            Action::form("Download artifact", gl_download(repo, id)),
        ],
    }
}

fn account(ctx: &Ctx) -> String {
    format!("Account: {}", ctx.me.as_deref().unwrap_or("UNKNOWN"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunOp {
    Rerun,
    RerunFailed,
    Cancel,
}

fn gh_run(repo: &RepoRef, id: &str) -> Result<Value, CliError> {
    cli::parse_json(&cli::run(
        "gh",
        &[
            "run",
            "view",
            id,
            "-R",
            &repo.full(),
            "--json",
            "status,conclusion,headBranch,headSha,workflowName,event,displayTitle,url",
        ],
        &repo.host,
    )?)
}

fn gh_run_action(repo: &RepoRef, id: &str, op: RunOp) -> Builder {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let v = gh_run(&repo, &id)?;
        let status = cli::s(&v, "status");
        let conclusion = cli::s(&v, "conclusion");
        let completed = status == "completed";
        match op {
            RunOp::Cancel if completed => {
                return Err(CliError::Unsupported(format!(
                    "run {id} has already finished"
                )));
            }
            RunOp::Rerun | RunOp::RerunFailed if !completed => {
                return Err(CliError::Unsupported(format!(
                    "run {id} is still {status}; wait or cancel it first"
                )));
            }
            RunOp::RerunFailed
                if !matches!(
                    conclusion,
                    "failure" | "cancelled" | "timed_out" | "startup_failure"
                ) =>
            {
                return Err(CliError::Unsupported(format!(
                    "run {id} has no failed jobs ({conclusion})"
                )));
            }
            _ => {}
        }
        let (title, commit, level) = match op {
            RunOp::Rerun => (
                "Rerun workflow run",
                format!("Rerun run {id}"),
                "the whole workflow run",
            ),
            RunOp::RerunFailed => (
                "Rerun failed jobs",
                format!("Rerun failed jobs of {id}"),
                "failed jobs and their dependencies",
            ),
            RunOp::Cancel => (
                "Cancel run",
                format!("Cancel run {id}"),
                "the whole workflow run",
            ),
        };
        let r = repo.clone();
        let run_id = id.clone();
        let execute: Executor = Arc::new(move |_, _| {
            let full = r.full();
            let args: Vec<&str> = match op {
                RunOp::Rerun => vec!["run", "rerun", &run_id, "-R", &full],
                RunOp::RerunFailed => vec!["run", "rerun", &run_id, "--failed", "-R", &full],
                RunOp::Cancel => vec!["run", "cancel", &run_id, "-R", &full],
            };
            cli::run("gh", &args, &r.host)?;
            Ok(match op {
                RunOp::Cancel => Outcome::pending(format!("Cancel requested for run {run_id}")),
                _ => Outcome::pending(format!(
                    "Rerun requested: run {run_id} starts a new attempt"
                )),
            })
        });
        let mut summary = vec![
            TextLine::tone(cli::s(&v, "displayTitle"), Tone::Heading),
            TextLine::new(format!(
                "Workflow: {} · run {id} · event {}",
                cli::s(&v, "workflowName"),
                cli::s(&v, "event")
            )),
            TextLine::new(format!(
                "Ref {} · SHA {} · {}",
                cli::s(&v, "headBranch"),
                short_sha(cli::s(&v, "headSha")),
                super::gh_state(status, conclusion)
            )),
            TextLine::new(format!("Level: {level}")),
        ];
        if op != RunOp::Cancel {
            summary.push(TextLine::tone(
                "If this workflow deploys, a rerun deploys again.",
                Tone::Warn,
            ));
        }
        Ok(Spec::new(
            format!("{title} · run {id}"),
            Style::Confirm,
            commit,
            execute,
        )
        .target(format!("Target: {} workflow run {id}", repo.full()))
        .target(account(ctx))
        .summary(summary)
        .activity(format!("{title} {id}")))
    })
}

fn gh_rerun_job(repo: &RepoRef, id: &str) -> Builder {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let job = cli::api_json(
            repo.provider,
            &repo.host,
            &format!("repos/{}/actions/jobs/{id}", repo.path),
        )?;
        if cli::s(&job, "status") != "completed" {
            return Err(CliError::Unsupported(format!(
                "job {id} is still {}",
                cli::s(&job, "status")
            )));
        }
        let r = repo.clone();
        let job_id = id.clone();
        let execute: Executor = Arc::new(move |_, _| {
            cli::run(
                "gh",
                &["run", "rerun", "--job", &job_id, "-R", &r.full()],
                &r.host,
            )?;
            Ok(Outcome::pending(format!(
                "Rerun requested for job {job_id} (and the jobs it needs)"
            )))
        });
        Ok(Spec::new(
            format!("Rerun job {}", cli::s(&job, "name")),
            Style::Confirm,
            format!("Rerun job {id}"),
            execute,
        )
        .target(format!("Target: {} job {id}", repo.full()))
        .target(account(ctx))
        .summary(vec![
            TextLine::new(format!(
                "Job: {} · run {}",
                cli::s(&job, "name"),
                cli::num(&job, "run_id").unwrap_or(0)
            )),
            TextLine::new(format!(
                "Ref {} · SHA {}",
                cli::s(&job, "head_branch"),
                short_sha(cli::s(&job, "head_sha"))
            )),
            TextLine::new("Level: this job and the jobs it depends on"),
            TextLine::tone("If this job deploys, a rerun deploys again.", Tone::Warn),
        ])
        .activity(format!("Rerun job {id}")))
    })
}

fn gl_pipeline_action(repo: &RepoRef, id: &str, cancel: bool) -> Builder {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let base = format!("projects/{}/pipelines/{id}", repo.gl_id());
        let p = cli::api_json(repo.provider, &repo.host, &base)?;
        let status = cli::s(&p, "status").to_owned();
        let running = matches!(
            status.as_str(),
            "running" | "pending" | "created" | "preparing" | "waiting_for_resource" | "scheduled"
        );
        if cancel && !running {
            return Err(CliError::Unsupported(format!(
                "pipeline #{id} is {status}; nothing to cancel"
            )));
        }
        if !cancel && !matches!(status.as_str(), "failed" | "canceled") {
            return Err(CliError::Unsupported(format!(
                "pipeline #{id} is {status}; no failed jobs to retry"
            )));
        }
        let r = repo.clone();
        let pid = id.clone();
        let execute: Executor = Arc::new(move |_, _| {
            let path = format!(
                "projects/{}/pipelines/{pid}/{}",
                r.gl_id(),
                if cancel { "cancel" } else { "retry" }
            );
            cli::api_write(r.provider, &r.host, "POST", &path, &json!({}))?;
            Ok(Outcome::pending(if cancel {
                format!("Cancel requested for pipeline #{pid}")
            } else {
                format!("Retry requested for failed jobs of pipeline #{pid}")
            }))
        });
        let verb = if cancel {
            "Cancel pipeline"
        } else {
            "Retry failed jobs"
        };
        Ok(Spec::new(
            format!("{verb} #{id}"),
            Style::Confirm,
            format!("{verb} #{id}"),
            execute,
        )
        .target(format!("Target: {} pipeline #{id}", repo.full()))
        .target(account(ctx))
        .summary(vec![
            TextLine::new(format!(
                "Ref {} · SHA {} · {}",
                cli::s(&p, "ref"),
                short_sha(cli::s(&p, "sha")),
                status.to_uppercase()
            )),
            TextLine::new(if cancel {
                "Level: every running job of this pipeline"
            } else {
                "Level: failed jobs of this pipeline (not a new pipeline)"
            }),
            TextLine::tone("Deploy jobs among them run again.", Tone::Warn),
        ])
        .activity(format!("{verb} #{id}")))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobOp {
    Retry,
    Cancel,
    Play,
}

fn gl_job_action(repo: &RepoRef, id: &str, op: JobOp) -> Builder {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let job = cli::api_json(
            repo.provider,
            &repo.host,
            &format!("projects/{}/jobs/{id}", repo.gl_id()),
        )?;
        let status = cli::s(&job, "status").to_owned();
        let name = cli::s(&job, "name").to_owned();
        let environment = cli::ps(&job, &["environment", "name"]).to_owned();
        match op {
            JobOp::Play if status != "manual" => {
                return Err(CliError::Unsupported(format!(
                    "job #{id} is {status}, not a manual job"
                )));
            }
            JobOp::Cancel
                if !matches!(
                    status.as_str(),
                    "running" | "pending" | "created" | "preparing" | "waiting_for_resource"
                ) =>
            {
                return Err(CliError::Unsupported(format!(
                    "job #{id} is {status}; nothing to cancel"
                )));
            }
            JobOp::Retry
                if matches!(
                    status.as_str(),
                    "running" | "pending" | "created" | "manual"
                ) =>
            {
                return Err(CliError::Unsupported(format!(
                    "job #{id} is {status}; it cannot be retried now"
                )));
            }
            _ => {}
        }
        let pipeline = cli::num(cli::path(&job, &["pipeline"]), "id").unwrap_or(0);
        let (title, commit) = match op {
            JobOp::Retry => (format!("Retry job #{id}"), format!("Retry job #{id}")),
            JobOp::Cancel => (format!("Cancel job #{id}"), format!("Cancel job #{id}")),
            JobOp::Play if !environment.is_empty() => (
                format!("Run manual job #{id}"),
                format!("Deploy to {environment}"),
            ),
            JobOp::Play => (format!("Run manual job #{id}"), "Run manual job".to_owned()),
        };
        let r = repo.clone();
        let job_id = id.clone();
        let execute: Executor = Arc::new(move |_, _| {
            let verb = match op {
                JobOp::Retry => "retry",
                JobOp::Cancel => "cancel",
                JobOp::Play => "play",
            };
            let v = cli::api_write(
                r.provider,
                &r.host,
                "POST",
                &format!("projects/{}/jobs/{job_id}/{verb}", r.gl_id()),
                &json!({}),
            )?;
            Ok(match op {
                JobOp::Retry => Outcome::pending(format!(
                    "Retry requested: new job #{} for job #{job_id} (not the whole pipeline)",
                    cli::num(&v, "id").unwrap_or(0)
                )),
                JobOp::Cancel => Outcome::pending(format!("Cancel requested for job #{job_id}")),
                JobOp::Play => Outcome::pending(format!(
                    "Manual job #{job_id} started; follow it in the pipeline"
                )),
            })
        });
        Ok(Spec::new(title.clone(), Style::Confirm, commit, execute)
            .target(format!(
                "Target: {} pipeline #{pipeline} job #{id}",
                repo.full()
            ))
            .target(account(ctx))
            .summary(vec![
                TextLine::new(format!(
                    "Job: {name} · stage {} · {}",
                    cli::s(&job, "stage"),
                    status.to_uppercase()
                )),
                TextLine::new(format!(
                    "Ref {} · SHA {}",
                    cli::s(&job, "ref"),
                    short_sha(cli::ps(&job, &["commit", "id"]))
                )),
                TextLine::new(if environment.is_empty() {
                    "Environment unknown".to_owned()
                } else {
                    format!("Environment: {environment}")
                }),
                TextLine::tone(
                    "Protected environments and approvals on the server still apply.",
                    Tone::Muted,
                ),
            ])
            .activity(title))
    })
}

/// `KEY=value` with secret-looking keys masked; values never go to Activity.
fn masked(key: &str, value: &str) -> String {
    let lower = key.to_lowercase();
    if ["token", "secret", "password", "pass", "key", "credential"]
        .iter()
        .any(|w| lower.contains(w))
    {
        format!("{key}=••••")
    } else {
        format!("{key}={value}")
    }
}

fn resolve_sha(repo: &RepoRef, reference: &str) -> Result<String, CliError> {
    let v = match repo.provider {
        Provider::GitHub => cli::api_json(
            repo.provider,
            &repo.host,
            &format!("repos/{}/commits/{}", repo.path, encode(reference)),
        )?,
        Provider::GitLab => cli::api_json(
            repo.provider,
            &repo.host,
            &format!(
                "projects/{}/repository/commits/{}",
                repo.gl_id(),
                encode(reference)
            ),
        )?,
    };
    Ok(cli::opt(&v, "sha")
        .or_else(|| cli::opt(&v, "id"))
        .unwrap_or_default())
}

fn run_pipeline(repo: &RepoRef) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let default = match repo.provider {
            Provider::GitHub => {
                cli::api_json(repo.provider, &repo.host, &format!("repos/{}", repo.path))?
            }
            Provider::GitLab => cli::api_json(
                repo.provider,
                &repo.host,
                &format!("projects/{}", repo.gl_id()),
            )?,
        };
        let default_branch = cli::s(&default, "default_branch").to_owned();
        match repo.provider {
            Provider::GitHub => gh_dispatch(&repo, ctx, &default_branch),
            Provider::GitLab => gl_pipeline(&repo, ctx, &default_branch),
        }
    })
}

fn gh_dispatch(repo: &RepoRef, ctx: &Ctx, default_branch: &str) -> Result<Spec, CliError> {
    let workflows = cli::array(cli::parse_json(&cli::run(
        "gh",
        &[
            "workflow",
            "list",
            "-R",
            &repo.full(),
            "--json",
            "id,name,path,state",
            "--limit",
            "100",
        ],
        &repo.host,
    )?)?)?;
    let workflows: Vec<(String, String)> = workflows
        .iter()
        .filter(|w| cli::s(w, "state") == "active")
        .map(|w| {
            (
                cli::s(w, "name").to_owned(),
                cli::num(w, "id").unwrap_or(0).to_string(),
            )
        })
        .collect();
    if workflows.is_empty() {
        return Err(CliError::Unsupported(
            "no active workflows in this repository".into(),
        ));
    }
    let names: Vec<String> = workflows.iter().map(|(n, _)| n.clone()).collect();
    let review_repo = repo.clone();
    let review: Reviewer = Arc::new(move |values: &Values| {
        let inputs = values.pairs("inputs")?;
        let reference = values.trimmed("ref");
        let sha = resolve_sha(&review_repo, &reference)
            .map_err(|e| format!("Ref {reference}: {}", e.title()))?;
        let mut lines = vec![
            TextLine::tone(
                format!(
                    "Dispatch {} in {}",
                    values.get("workflow"),
                    review_repo.full()
                ),
                Tone::Heading,
            ),
            TextLine::new(format!(
                "Ref: {reference} · current SHA {}",
                short_sha(&sha)
            )),
            TextLine::tone(
                "GitHub runs the named ref; the SHA is what it points to now, not a pin.",
                Tone::Muted,
            ),
            TextLine::tone(
                "The workflow must accept workflow_dispatch; unsupported inputs fail, never vanish.",
                Tone::Muted,
            ),
            TextLine::blank(),
            TextLine::tone("Inputs", Tone::Heading),
        ];
        if inputs.is_empty() {
            lines.push(TextLine::tone("none", Tone::Muted));
        }
        lines.extend(inputs.iter().map(|(k, v)| TextLine::new(masked(k, v))));
        Ok(lines)
    });
    let r = repo.clone();
    let me = ctx.me.clone();
    let execute: Executor = Arc::new(move |values: &Values, _| {
        let workflow = values.get("workflow").to_owned();
        let id = workflows
            .iter()
            .find(|(n, _)| *n == workflow)
            .map(|(_, id)| id.clone())
            .unwrap_or_default();
        let reference = values.trimmed("ref");
        let inputs = values.pairs("inputs").map_err(CliError::Other)?;
        let fields: Vec<String> = inputs.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let full = r.full();
        let mut args = vec![
            "workflow",
            "run",
            id.as_str(),
            "-R",
            full.as_str(),
            "--ref",
            reference.as_str(),
        ];
        for field in &fields {
            args.extend(["-f", field.as_str()]);
        }
        let sent = time::now();
        cli::run("gh", &args, &r.host)?;
        // The run appears a few seconds later; match it, never guess the newest.
        std::thread::sleep(Duration::from_secs(4));
        let mut list = vec![
            "run",
            "list",
            "-R",
            full.as_str(),
            "--workflow",
            id.as_str(),
            "--branch",
            reference.as_str(),
            "--event",
            "workflow_dispatch",
            "--limit",
            "10",
            "--json",
            "databaseId,createdAt,url",
        ];
        if let Some(me) = &me {
            list.extend(["--user", me.as_str()]);
        }
        let runs = cli::run("gh", &list, &r.host)
            .and_then(|t| cli::parse_json(&t))
            .and_then(cli::array)
            .unwrap_or_default();
        let fresh: Vec<&Value> = runs
            .iter()
            .filter(|run| time::parse(cli::s(run, "createdAt")).is_some_and(|at| at >= sent - 5))
            .collect();
        Ok(match fresh.as_slice() {
            [run] => Outcome::done(format!(
                "Run {} started: {}",
                cli::num(run, "databaseId").unwrap_or(0),
                cli::s(run, "url")
            )),
            [] => Outcome::pending(
                "Dispatch accepted — locating run: none yet; refresh CI/CD or open web (no second dispatch)",
            ),
            many => Outcome::pending(format!(
                "Dispatch accepted — {} candidate runs; not guessing. Refresh CI/CD or open web",
                many.len()
            )),
        })
    });
    Ok(Spec::new(
        format!("{RUN_PIPELINE} · {}", repo.full()),
        Style::Write,
        "Run",
        execute,
    )
    .target(format!("Target: {}", repo.full()))
    .target(account(ctx))
    .field(Field::choice(
        "workflow",
        "Workflow",
        names.clone(),
        &names[0],
    ))
    .field(Field::text("ref", "Branch or tag", default_branch).required())
    .field(Field::multiline("inputs", "Inputs (key=value per line)", "").sensitive())
    .review(review)
    .refresh(Refresh::List)
    .activity(format!("Dispatching a workflow in {}", repo.full())))
}

fn gl_pipeline(repo: &RepoRef, ctx: &Ctx, default_branch: &str) -> Result<Spec, CliError> {
    let review_repo = repo.clone();
    let review: Reviewer = Arc::new(move |values: &Values| {
        let variables = values.pairs("variables")?;
        let mr = values.get("mode") == "Merge request pipeline";
        if mr && values.trimmed("mr").parse::<u64>().is_err() {
            return Err("Merge request pipeline needs the MR number".into());
        }
        if mr && !variables.is_empty() {
            return Err("Merge request pipelines take no variables here; remove them or use a branch pipeline".into());
        }
        let reference = values.trimmed("ref");
        let mut lines = vec![TextLine::tone(
            format!("New pipeline in {}", review_repo.full()),
            Tone::Heading,
        )];
        if mr {
            lines.push(TextLine::new(format!(
                "Merge request pipeline for !{}",
                values.trimmed("mr")
            )));
        } else {
            let sha = resolve_sha(&review_repo, &reference)
                .map_err(|e| format!("Ref {reference}: {}", e.title()))?;
            lines.push(TextLine::new(format!(
                "Branch/tag pipeline · ref {reference} · current SHA {}",
                short_sha(&sha)
            )));
            lines.push(TextLine::tone(
                "GitLab runs the named ref; the SHA is not pinned.",
                Tone::Muted,
            ));
        }
        lines.push(TextLine::blank());
        lines.push(TextLine::tone("Variables", Tone::Heading));
        if variables.is_empty() {
            lines.push(TextLine::tone("none", Tone::Muted));
        }
        lines.extend(variables.iter().map(|(k, v)| TextLine::new(masked(k, v))));
        Ok(lines)
    });
    let r = repo.clone();
    let execute: Executor = Arc::new(move |values: &Values, _| {
        let v = if values.get("mode") == "Merge request pipeline" {
            cli::api_write(
                r.provider,
                &r.host,
                "POST",
                &format!(
                    "projects/{}/merge_requests/{}/pipelines",
                    r.gl_id(),
                    values.trimmed("mr")
                ),
                &json!({}),
            )?
        } else {
            let variables: Vec<Value> = values
                .pairs("variables")
                .map_err(CliError::Other)?
                .into_iter()
                .map(|(key, value)| json!({ "key": key, "value": value }))
                .collect();
            cli::api_write(
                r.provider,
                &r.host,
                "POST",
                &format!("projects/{}/pipeline", r.gl_id()),
                &json!({ "ref": values.trimmed("ref"), "variables": variables }),
            )?
        };
        Ok(Outcome::done(format!(
            "Pipeline #{} created: {}",
            cli::num(&v, "id").unwrap_or(0),
            cli::s(&v, "web_url")
        )))
    });
    Ok(Spec::new(
        format!("{RUN_PIPELINE} · {}", repo.full()),
        Style::Write,
        "Run",
        execute,
    )
    .target(format!("Target: {}", repo.full()))
    .target(account(ctx))
    .field(Field::choice(
        "mode",
        "Mode",
        vec![
            "Branch/tag pipeline".into(),
            "Merge request pipeline".into(),
        ],
        "Branch/tag pipeline",
    ))
    .field(Field::text("ref", "Branch or tag", default_branch).required())
    .field(Field::text("mr", "MR number (MR mode)", ""))
    .field(Field::multiline("variables", "Variables (KEY=value per line)", "").sensitive())
    .review(review)
    .refresh(Refresh::List)
    .activity(format!("Creating a pipeline in {}", repo.full())))
}

fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(rest),
        None => PathBuf::from(path),
    }
}

fn gh_download(repo: &RepoRef, id: &str) -> Builder {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let v = cli::api_json(
            repo.provider,
            &repo.host,
            &format!("repos/{}/actions/runs/{id}/artifacts", repo.path),
        )?;
        let artifacts = v
            .get("artifacts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let names: Vec<String> = artifacts
            .iter()
            .filter(|a| !cli::boolean(a, "expired"))
            .map(|a| cli::s(a, "name").to_owned())
            .collect();
        if names.is_empty() {
            return Err(CliError::Unsupported(format!(
                "run {id} has no downloadable artifacts ({} listed, all expired or none)",
                artifacts.len()
            )));
        }
        let default = Path::new(&ctx.cwd).join(format!("artifacts-{id}"));
        let r = repo.clone();
        let run_id = id.clone();
        let execute: Executor = Arc::new(move |values: &Values, op| {
            let dir = expand(&values.trimmed("dir"));
            if let Err(reason) = check_target(&dir) {
                return Ok(Outcome::failed(reason));
            }
            let target = dir.display().to_string();
            match cli::stream(
                "gh",
                &[
                    "run",
                    "download",
                    &run_id,
                    "-R",
                    &r.full(),
                    "-n",
                    values.get("artifact"),
                    "-D",
                    &target,
                ],
                None,
                op,
            ) {
                Ok(_) => Ok(Outcome::done(format!(
                    "Downloaded {} into {target}",
                    values.get("artifact")
                ))),
                Err(_) if op.is_cancelled() => Ok(Outcome::cancelled(format!(
                    "Download cancelled; {target} may be partial"
                ))),
                Err(error) => Ok(Outcome::failed(format!("Download failed: {error}"))),
            }
        });
        Ok(Spec::new(
            format!("Download artifact · run {id}"),
            Style::Confirm,
            "Download",
            execute,
        )
        .target(format!("Target: {} run {id}", repo.full()))
        .field(Field::choice(
            "artifact",
            "Artifact",
            names.clone(),
            &names[0],
        ))
        .field(
            Field::text(
                "dir",
                "Into directory (new or empty)",
                &default.display().to_string(),
            )
            .required(),
        )
        .refresh(Refresh::Nothing)
        .background()
        .activity(format!("Downloading an artifact of run {id}")))
    })
}

fn gl_download(repo: &RepoRef, id: &str) -> Builder {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let job = cli::api_json(
            repo.provider,
            &repo.host,
            &format!("projects/{}/jobs/{id}", repo.gl_id()),
        )?;
        let file = cli::ps(&job, &["artifacts_file", "filename"]).to_owned();
        if file.is_empty() {
            return Err(CliError::Unsupported(format!(
                "job #{id} has no artifacts archive"
            )));
        }
        if let Some(expires) = time::parse(cli::s(&job, "artifacts_expire_at"))
            && expires < time::now()
        {
            return Err(CliError::Unsupported(format!(
                "artifacts of job #{id} expired"
            )));
        }
        let default = Path::new(&ctx.cwd).join(format!("artifacts-job-{id}.zip"));
        let r = repo.clone();
        let job_id = id.clone();
        let execute: Executor = Arc::new(move |values: &Values, op| {
            let path = expand(&values.trimmed("path"));
            if path.exists() {
                return Ok(Outcome::failed(format!(
                    "{} exists; nothing was overwritten",
                    path.display()
                )));
            }
            op.log(&format!("GET artifacts of job #{job_id}"));
            let bytes = cli::api_bytes(
                r.provider,
                &r.host,
                &format!("projects/{}/jobs/{job_id}/artifacts", r.gl_id()),
            )?;
            std::fs::write(&path, &bytes)
                .map_err(|e| CliError::Other(format!("{}: {e}", path.display())))?;
            Ok(Outcome::done(format!(
                "Downloaded {} bytes into {}",
                bytes.len(),
                path.display()
            )))
        });
        Ok(Spec::new(
            format!("Download artifact · job #{id}"),
            Style::Confirm,
            "Download",
            execute,
        )
        .target(format!("Target: {} job #{id}", repo.full()))
        .summary(vec![TextLine::new(format!("Archive: {file}"))])
        .field(
            Field::text(
                "path",
                "Save as (must not exist)",
                &default.display().to_string(),
            )
            .required(),
        )
        .refresh(Refresh::Nothing)
        .background()
        .activity(format!("Downloading artifacts of job #{id}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked() {
        assert_eq!(masked("API_TOKEN", "abc"), "API_TOKEN=••••");
        assert_eq!(masked("environment", "prod"), "environment=prod");
    }
}
