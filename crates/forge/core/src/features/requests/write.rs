//! Write actions of pull and merge requests: comment, edit, review/approve,
//! close/reopen, merge bound to the reviewed head SHA, checkout and create.
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::shared::action::{
    Action, Builder, Ctx, Executor, Field, Outcome, Refresh, Reviewer, Spec, Style, Values,
};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::{TextLine, Tone, prose};
use crate::shared::identity::{Provider, RepoRef, encode};

pub fn create_name(provider: Provider) -> &'static str {
    match provider {
        Provider::GitHub => "New pull request",
        Provider::GitLab => "New merge request",
    }
}

fn review_action(repo: &RepoRef, n: u64, command: Option<&str>) -> Action {
    match command.filter(|program| !program.trim().is_empty()) {
        Some(program) => Action::handoff(
            "Review in editor",
            program,
            vec![
                "workflow".into(),
                "review".into(),
                "--repository".into(),
                repo.web_url(),
                "--provider".into(),
                repo.provider.name().to_ascii_lowercase(),
                "--request".into(),
                n.to_string(),
            ],
        ),
        None => Action::blocked(
            "Review in editor",
            "Set GTUI_REVIEW_COMMAND to a review integration executable",
        ),
    }
}

/// Actions of one request, offered on its row and its detail.
pub fn object_actions(repo: &RepoRef, n: u64) -> Vec<Action> {
    let command = std::env::var("GTUI_REVIEW_COMMAND").ok();
    let mut actions = vec![
        review_action(repo, n, command.as_deref()),
        Action::form("Comment", comment(repo, n)),
        Action::form("Edit", edit(repo, n)),
        Action::form("Merge", merge(repo, n)),
        Action::form("Close", state_change(repo, n, true)),
        Action::form("Reopen", state_change(repo, n, false)),
        Action::form("Checkout", checkout(repo, n)),
        Action::form("Prepare agent task", super::agent::prepare(repo, n)),
    ];
    match repo.provider {
        Provider::GitHub => actions.push(Action::form("Review", review(repo, n))),
        Provider::GitLab => {
            actions.push(Action::form("Approve", approval(repo, n, true)));
            actions.push(Action::form("Revoke approval", approval(repo, n, false)));
        }
    }
    actions
}

/// Actions of the Requests view itself.
pub fn view_actions(repo: &RepoRef) -> Vec<Action> {
    vec![Action::form(create_name(repo.provider), create(repo))]
}

fn draft_key(repo: &RepoRef, ctx: &Ctx, object: &str) -> String {
    format!(
        "{}/{}/{}/{object}",
        repo.host,
        ctx.me.as_deref().unwrap_or("?"),
        repo.path
    )
}

pub(super) fn target(repo: &RepoRef, n: u64) -> String {
    format!("Target: {} {}", repo.full(), repo.provider.request_label(n))
}

fn account(ctx: &Ctx) -> String {
    format!("Account: {}", ctx.me.as_deref().unwrap_or("UNKNOWN"))
}

fn gl_base(repo: &RepoRef, n: u64) -> String {
    format!("projects/{}/merge_requests/{n}", repo.gl_id())
}

/// Current state of a request, read again right before writing.
pub(super) struct Current {
    pub(super) state: String,
    pub(super) title: String,
    body: String,
    pub(super) head: String,
    pub(super) base: String,
    pub(super) sha: String,
    merge: String,
    checks: String,
    reviews: String,
    cross_repo: bool,
}

pub(super) fn current(repo: &RepoRef, n: u64) -> Result<Current, CliError> {
    match repo.provider {
        Provider::GitHub => {
            let v = cli::parse_json(&cli::run(
                "gh",
                &[
                    "pr",
                    "view",
                    &n.to_string(),
                    "-R",
                    &repo.full(),
                    "--json",
                    "state,title,body,headRefName,baseRefName,headRefOid,mergeStateStatus,isDraft,isCrossRepository,statusCheckRollup,latestReviews",
                ],
                &repo.host,
            )?)?;
            let rollup = v
                .get("statusCheckRollup")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let (state, passed, total) = super::github::checks(&rollup);
            let approvals = v
                .get("latestReviews")
                .and_then(Value::as_array)
                .map_or(0, |r| {
                    r.iter()
                        .filter(|r| cli::s(r, "state") == "APPROVED")
                        .count()
                });
            Ok(Current {
                state: cli::s(&v, "state").to_owned(),
                title: cli::s(&v, "title").to_owned(),
                body: cli::s(&v, "body").to_owned(),
                head: cli::s(&v, "headRefName").to_owned(),
                base: cli::s(&v, "baseRefName").to_owned(),
                sha: cli::s(&v, "headRefOid").to_owned(),
                merge: super::github::merge_state(cli::s(&v, "mergeStateStatus")).to_owned(),
                checks: if total == 0 {
                    "none reported".into()
                } else {
                    format!("{state} {passed}/{total}")
                },
                reviews: format!(
                    "{approvals} approval{}",
                    if approvals == 1 { "" } else { "s" }
                ),
                cross_repo: cli::boolean(&v, "isCrossRepository"),
            })
        }
        Provider::GitLab => {
            let v = cli::api_json(repo.provider, &repo.host, &gl_base(repo, n))?;
            let approvals = cli::api_json(
                repo.provider,
                &repo.host,
                &format!("{}/approvals", gl_base(repo, n)),
            )
            .ok()
            .map(|a| {
                a.get("approved_by")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len)
            });
            let pipeline = cli::ps(&v, &["head_pipeline", "status"]).to_uppercase();
            Ok(Current {
                state: cli::s(&v, "state").to_uppercase().replace("OPENED", "OPEN"),
                title: cli::s(&v, "title").to_owned(),
                body: cli::s(&v, "description").to_owned(),
                head: cli::s(&v, "source_branch").to_owned(),
                base: cli::s(&v, "target_branch").to_owned(),
                sha: cli::s(&v, "sha").to_owned(),
                merge: super::gitlab::merge_word(cli::s(&v, "detailed_merge_status")).to_owned(),
                checks: if pipeline.is_empty() {
                    "UNKNOWN".into()
                } else {
                    format!("{pipeline} pipeline")
                },
                reviews: approvals.map_or("UNKNOWN".into(), |a| {
                    format!("{a} approval{}", if a == 1 { "" } else { "s" })
                }),
                cross_repo: cli::num(&v, "source_project_id") != cli::num(&v, "target_project_id"),
            })
        }
    }
}

pub(super) fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

fn text_review(target: String) -> Reviewer {
    Arc::new(move |values: &Values| {
        let mut lines = vec![
            TextLine::tone(target.clone(), Tone::Heading),
            TextLine::blank(),
        ];
        lines.extend(prose(values.get("body"), Tone::Normal));
        Ok(lines)
    })
}

fn comment(repo: &RepoRef, n: u64) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let label = repo.provider.request_label(n);
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            let body = values.get("body");
            match r.provider {
                Provider::GitHub => cli::run(
                    "gh",
                    &[
                        "pr",
                        "comment",
                        &n.to_string(),
                        "-R",
                        &r.full(),
                        "--body",
                        body,
                    ],
                    &r.host,
                )
                .map(|_| ()),
                Provider::GitLab => cli::api_write(
                    r.provider,
                    &r.host,
                    "POST",
                    &format!("{}/notes", gl_base(&r, n)),
                    &json!({ "body": body }),
                )
                .map(|_| ()),
            }
            .map(|()| Outcome::done(format!("Comment posted on {}", r.provider.request_label(n))))
        });
        Ok(Spec::new(
            format!("Comment on {label}"),
            Style::Write,
            "Publish",
            execute,
        )
        .target(target(&repo, n))
        .target(account(ctx))
        .field(Field::multiline("body", "Comment", "").required())
        .review(text_review(format!("Comment on {} {label}", repo.full())))
        .draft(draft_key(&repo, ctx, &format!("request/{n}/comment")))
        .refresh(Refresh::Detail)
        .activity(format!("Posting comment on {label}")))
    })
}

fn edit(repo: &RepoRef, n: u64) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = current(&repo, n)?;
        let label = repo.provider.request_label(n);
        let (old_title, old_body) = (now.title.clone(), now.body.clone());
        let review_old = (old_title.clone(), old_body.clone());
        let review: Reviewer = Arc::new(move |values: &Values| {
            let mut lines = Vec::new();
            if values.get("title") != review_old.0 {
                lines.push(TextLine::tone("Title", Tone::Heading));
                lines.push(TextLine::tone(format!("- {}", review_old.0), Tone::Removed));
                lines.push(TextLine::tone(
                    format!("+ {}", values.get("title")),
                    Tone::Added,
                ));
            }
            if values.get("body") != review_old.1 {
                lines.push(TextLine::tone("Description changed", Tone::Heading));
                lines.extend(prose(values.get("body"), Tone::Normal));
            }
            if lines.is_empty() {
                return Err("Nothing changed".into());
            }
            Ok(lines)
        });
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            let fresh = current(&r, n)?;
            if fresh.title != old_title || fresh.body != old_body {
                return Ok(Outcome::conflict(
                    "Changed remotely since you opened the form; your text is kept",
                ));
            }
            let title = values.get("title");
            let body = values.get("body");
            match r.provider {
                Provider::GitHub => {
                    let n = n.to_string();
                    let full = r.full();
                    let mut args = vec!["pr", "edit", n.as_str(), "-R", full.as_str()];
                    if title != old_title {
                        args.extend(["--title", title]);
                    }
                    if body != old_body {
                        args.extend(["--body", body]);
                    }
                    cli::run("gh", &args, &r.host).map(|_| ())
                }
                Provider::GitLab => {
                    let mut change = serde_json::Map::new();
                    if title != old_title {
                        change.insert("title".into(), json!(title));
                    }
                    if body != old_body {
                        change.insert("description".into(), json!(body));
                    }
                    cli::api_write(
                        r.provider,
                        &r.host,
                        "PUT",
                        &gl_base(&r, n),
                        &Value::Object(change),
                    )
                    .map(|_| ())
                }
            }
            .map(|()| Outcome::done(format!("Saved {}", r.provider.request_label(n))))
        });
        Ok(
            Spec::new(format!("Edit {label}"), Style::Write, "Save", execute)
                .target(target(&repo, n))
                .target(account(ctx))
                .field(Field::text("title", "Title", &now.title).required())
                .field(Field::multiline("body", "Description", &now.body))
                .review(review)
                .draft(draft_key(&repo, ctx, &format!("request/{n}/edit")))
                .activity(format!("Editing {label}")),
        )
    })
}

fn state_change(repo: &RepoRef, n: u64, close: bool) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = current(&repo, n)?;
        let label = repo.provider.request_label(n);
        let verb = if close { "Close" } else { "Reopen" };
        match (close, now.state.as_str()) {
            (true, "OPEN") | (false, "CLOSED") => {}
            (_, state) => {
                return Err(CliError::Unsupported(format!(
                    "{label} is {state}; {verb} does not apply"
                )));
            }
        }
        let r = repo.clone();
        let execute: Executor = Arc::new(move |_, _| {
            match r.provider {
                Provider::GitHub => {
                    let sub = if close { "close" } else { "reopen" };
                    cli::run("gh", &["pr", sub, &n.to_string(), "-R", &r.full()], &r.host)
                        .map(|_| ())
                }
                Provider::GitLab => cli::api_write(
                    r.provider,
                    &r.host,
                    "PUT",
                    &gl_base(&r, n),
                    &json!({ "state_event": if close { "close" } else { "reopen" } }),
                )
                .map(|_| ()),
            }
            .map(|()| {
                Outcome::done(format!(
                    "{} {} · {} is available",
                    if close { "Closed" } else { "Reopened" },
                    r.provider.request_label(n),
                    if close { "Reopen" } else { "Close" }
                ))
            })
        });
        Ok(Spec::new(
            format!("{verb} {label}"),
            Style::Confirm,
            format!("{verb} {label}"),
            execute,
        )
        .target(target(&repo, n))
        .target(account(ctx))
        .summary(vec![
            TextLine::tone(now.title.clone(), Tone::Heading),
            TextLine::new(format!(
                "State now: {} · {} -> {}",
                now.state, now.head, now.base
            )),
        ])
        .activity(format!("{verb} {label}")))
    })
}

fn merge(repo: &RepoRef, n: u64) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = current(&repo, n)?;
        let label = repo.provider.request_label(n);
        if now.state != "OPEN" {
            return Err(CliError::Unsupported(format!(
                "{label} is {}; there is nothing to merge",
                now.state
            )));
        }
        let reviewed = now.sha.clone();
        let mut fields = Vec::new();
        let (modes, methods) = match repo.provider {
            Provider::GitHub => (
                vec!["Merge now", "Enable auto-merge"],
                vec!["Squash", "Merge", "Rebase"],
            ),
            Provider::GitLab => (
                vec!["Merge now", "Merge when pipeline succeeds"],
                vec!["Merge", "Squash"],
            ),
        };
        fields.push(Field::choice(
            "mode",
            "Mode",
            modes.iter().map(|s| (*s).to_owned()).collect(),
            "Merge now",
        ));
        fields.push(Field::choice(
            "method",
            "Method",
            methods.iter().map(|s| (*s).to_owned()).collect(),
            methods[0],
        ));
        let delete = Field::toggle("delete", "Delete source branch", false);
        fields.push(if now.cross_repo {
            delete.unsupported("the source branch is in another repository (fork)")
        } else {
            delete
        });
        let summary = vec![
            TextLine::new(format!("Source: {} -> {}", now.head, now.base)),
            TextLine::new(format!("Reviewed head: {}", short(&reviewed))),
            TextLine::blank(),
            TextLine::new(format!("Checks: {}", now.checks))
                .push(format!("    Reviews: {}", now.reviews), Tone::Normal),
            TextLine::new(format!("Policy: {} at last refresh", now.merge)),
            TextLine::blank(),
            TextLine::tone(
                "Head and policy will be checked again before merging.",
                Tone::Muted,
            ),
            TextLine::tone(
                "A new commit returns you to review. No admin override is used.",
                Tone::Muted,
            ),
        ];
        let r = repo.clone();
        let head = now.head.clone();
        let execute: Executor =
            Arc::new(move |values: &Values, _| execute_merge(&r, n, &reviewed, &head, values));
        let mut spec = Spec::new(
            format!("Merge review · {label}"),
            Style::Confirm,
            format!("Merge {label}"),
            execute,
        )
        .target(target(&repo, n))
        .target(account(ctx))
        .summary(summary)
        .activity(format!("Merging {label}"));
        spec.fields = fields;
        Ok(spec)
    })
}

fn execute_merge(
    repo: &RepoRef,
    n: u64,
    reviewed: &str,
    head: &str,
    values: &Values,
) -> Result<Outcome, CliError> {
    let label = repo.provider.request_label(n);
    let fresh = current(repo, n)?;
    if fresh.state != "OPEN" {
        return Ok(Outcome::failed(format!("{label} is now {}", fresh.state)));
    }
    if fresh.sha != reviewed {
        return Ok(Outcome::conflict(format!(
            "A new commit arrived (head {} instead of {}): review the diff again",
            short(&fresh.sha),
            short(reviewed)
        )));
    }
    let auto = values.get("mode") != "Merge now";
    let method = values.get("method").to_lowercase();
    let delete = values.flag("delete");
    let mut outcome = match repo.provider {
        Provider::GitHub => {
            let n_text = n.to_string();
            let full = repo.full();
            let flag = format!("--{method}");
            let mut args = vec![
                "pr",
                "merge",
                n_text.as_str(),
                "-R",
                full.as_str(),
                flag.as_str(),
                "--match-head-commit",
                reviewed,
            ];
            if auto {
                args.push("--auto");
            }
            // A neutral directory: gh never touches a local branch here.
            if let Err(error) = cli::run_in("gh", &args, &repo.host, Some(&cli::neutral_dir())) {
                return Ok(match error {
                    CliError::Timeout(_) => Outcome::from_error(&error),
                    other
                        if other.detail().contains("head") && other.detail().contains("match") =>
                    {
                        Outcome::conflict(format!("Head changed: {}", other.detail()))
                    }
                    other => Outcome::failed(other.to_string()),
                });
            }
            let v = cli::parse_json(&cli::run(
                "gh",
                &[
                    "pr",
                    "view",
                    &n_text,
                    "-R",
                    &full,
                    "--json",
                    "state,autoMergeRequest",
                ],
                &repo.host,
            )?)?;
            if cli::s(&v, "state") == "MERGED" {
                Outcome::done(format!("Merged {label}"))
            } else if !cli::path(&v, &["autoMergeRequest"]).is_null() {
                Outcome::pending(format!("Auto-merge enabled for {label}; not merged yet"))
            } else {
                Outcome::pending(format!(
                    "Queued: {label} is in the merge queue; not merged yet"
                ))
            }
        }
        Provider::GitLab => {
            let mut body = json!({
                "sha": reviewed,
                "squash": method == "squash",
                "should_remove_source_branch": delete,
            });
            if auto {
                body["merge_when_pipeline_succeeds"] = json!(true);
                body["auto_merge"] = json!(true);
            }
            match cli::api_write(
                repo.provider,
                &repo.host,
                "PUT",
                &format!("{}/merge", gl_base(repo, n)),
                &body,
            ) {
                Ok(v) if cli::s(&v, "state") == "merged" => {
                    Outcome::done(format!("Merged {label}"))
                }
                Ok(_) => {
                    Outcome::pending(format!("Auto-merge enabled for {label}; not merged yet"))
                }
                Err(error) if error.detail().contains("409") => {
                    Outcome::conflict(format!("Head changed on GitLab: {}", error.detail()))
                }
                Err(error) => Outcome::from_error(&error),
            }
        }
    };
    // GitHub: delete only the remote branch, only after a real merge.
    if repo.provider == Provider::GitHub && delete && outcome.message.starts_with("Merged") {
        let path = format!(
            "repos/{}/git/refs/heads/{}",
            repo.path,
            encode(head).replace("%2F", "/")
        );
        match cli::api_delete(repo.provider, &repo.host, &path) {
            Ok(()) => outcome
                .message
                .push_str(&format!(" · remote branch {head} deleted")),
            Err(error) => outcome
                .message
                .push_str(&format!(" · branch {head} not deleted: {}", error.title())),
        }
    }
    Ok(outcome)
}

fn review(repo: &RepoRef, n: u64) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = current(&repo, n)?;
        let label = repo.provider.request_label(n);
        let reviewed = now.sha.clone();
        let review_target = format!("{} {label} at {}", repo.full(), short(&reviewed));
        let reviewer: Reviewer = Arc::new(move |values: &Values| {
            let result = values.get("result");
            if result != "Approve" && values.trimmed("body").is_empty() {
                return Err(format!("{result} needs a text"));
            }
            let mut lines = vec![
                TextLine::tone(review_target.clone(), Tone::Heading),
                TextLine::new("Result: ").push(result.to_owned(), Tone::Accent),
                TextLine::blank(),
            ];
            lines.extend(prose(values.get("body"), Tone::Normal));
            Ok(lines)
        });
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            let fresh = current(&r, n)?;
            if fresh.sha != reviewed {
                return Ok(Outcome::conflict(format!(
                    "A new commit arrived ({}); review again",
                    short(&fresh.sha)
                )));
            }
            let flag = match values.get("result") {
                "Approve" => "--approve",
                "Request changes" => "--request-changes",
                _ => "--comment",
            };
            let n = n.to_string();
            let full = r.full();
            let mut args = vec!["pr", "review", n.as_str(), "-R", full.as_str(), flag];
            let body = values.get("body");
            if !body.trim().is_empty() {
                args.extend(["--body", body]);
            }
            cli::run("gh", &args, &r.host)
                .map(|_| Outcome::done(format!("Review submitted on PR #{n}")))
        });
        Ok(Spec::new(
            format!("Review {label}"),
            Style::Write,
            "Submit review",
            execute,
        )
        .target(target(&repo, n))
        .target(account(ctx))
        .field(Field::choice(
            "result",
            "Result",
            vec!["Comment".into(), "Approve".into(), "Request changes".into()],
            "Comment",
        ))
        .field(Field::multiline("body", "Review text", ""))
        .review(reviewer)
        .draft(draft_key(&repo, ctx, &format!("request/{n}/review")))
        .activity(format!("Submitting review on {label}")))
    })
}

fn approval(repo: &RepoRef, n: u64, approve: bool) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = current(&repo, n)?;
        let label = repo.provider.request_label(n);
        let reviewed = now.sha.clone();
        let verb = if approve {
            "Approve"
        } else {
            "Revoke approval of"
        };
        let r = repo.clone();
        let execute: Executor = Arc::new(move |_, _| {
            let path = format!(
                "{}/{}",
                gl_base(&r, n),
                if approve { "approve" } else { "unapprove" }
            );
            let body = if approve {
                json!({ "sha": reviewed })
            } else {
                json!({})
            };
            match cli::api_write(r.provider, &r.host, "POST", &path, &body) {
                Ok(_) => Ok(Outcome::done(format!(
                    "{} {}",
                    if approve {
                        "Approved"
                    } else {
                        "Approval revoked on"
                    },
                    r.provider.request_label(n)
                ))),
                Err(error) if error.detail().contains("409") => {
                    Ok(Outcome::conflict("Head changed since review; review again"))
                }
                Err(error) => Ok(Outcome::from_error(&error)),
            }
        });
        Ok(Spec::new(
            format!("{verb} {label}"),
            Style::Confirm,
            format!("{verb} {label}"),
            execute,
        )
        .target(target(&repo, n))
        .target(account(ctx))
        .summary(vec![
            TextLine::tone(now.title.clone(), Tone::Heading),
            TextLine::new(format!(
                "Head {} · {} · {}",
                short(&now.sha),
                now.checks,
                now.reviews
            )),
            TextLine::tone(
                "A GitLab approval is not a GitHub review; discussion stays separate.",
                Tone::Muted,
            ),
        ])
        .activity(format!("{verb} {label}")))
    })
}

/// Changes in a local working tree, or `None` when it is clean.
pub fn dirty(path: &str) -> Result<Option<String>, CliError> {
    let out = cli::run_in("git", &["status", "--porcelain"], "", Some(Path::new(path)))?;
    Ok((!out.trim().is_empty()).then(|| format!("{} changed paths", out.lines().count())))
}

fn checkout(repo: &RepoRef, n: u64) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let label = repo.provider.request_label(n);
        let path = ctx.local_path.clone().ok_or_else(|| {
            CliError::Unsupported(
                "no local checkout of this repository is known; clone it first".into(),
            )
        })?;
        if let Some(changes) = dirty(&path)? {
            return Err(CliError::Unsupported(format!(
                "working tree {path} has {changes}: commit or stash them in your git tool; nothing was changed"
            )));
        }
        let now = current(&repo, n)?;
        let r = repo.clone();
        let local = path.clone();
        let execute: Executor = Arc::new(move |_, op| {
            if let Some(changes) = dirty(&local)? {
                return Ok(Outcome::failed(format!(
                    "working tree now has {changes}; nothing was changed"
                )));
            }
            let n_text = n.to_string();
            let result = match r.provider {
                Provider::GitHub => cli::stream(
                    "gh",
                    &["pr", "checkout", &n_text, "-R", &r.full()],
                    Some(Path::new(&local)),
                    op,
                ),
                Provider::GitLab => cli::stream(
                    "glab",
                    &["mr", "checkout", &n_text, "-R", &r.web_url()],
                    Some(Path::new(&local)),
                    op,
                ),
            };
            result.map(|_| {
                Outcome::done(format!(
                    "Checked out {} in {local}",
                    r.provider.request_label(n)
                ))
            })
        });
        Ok(Spec::new(
            format!("Checkout {label}"),
            Style::Confirm,
            format!("Checkout {label}"),
            execute,
        )
        .target(target(&repo, n))
        .summary(vec![
            TextLine::new(format!("Local path: {path}")),
            TextLine::new(format!(
                "Current branch: {}",
                ctx.branch.as_deref().unwrap_or("UNKNOWN")
            )),
            TextLine::new(format!(
                "Checks out: {} (head {})",
                now.head,
                short(&now.sha)
            )),
            TextLine::tone(
                "Working tree is clean. No stash, reset or force is used.",
                Tone::Muted,
            ),
        ])
        .refresh(Refresh::Nothing)
        .background()
        .activity(format!("Checking out {label}")))
    })
}

fn default_branch(repo: &RepoRef) -> Result<String, CliError> {
    let v = match repo.provider {
        Provider::GitHub => {
            cli::api_json(repo.provider, &repo.host, &format!("repos/{}", repo.path))?
        }
        Provider::GitLab => cli::api_json(
            repo.provider,
            &repo.host,
            &format!("projects/{}", repo.gl_id()),
        )?,
    };
    Ok(cli::s(&v, "default_branch").to_owned())
}

fn create(repo: &RepoRef) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let base = default_branch(&repo)?;
        let short_name = match repo.provider {
            Provider::GitHub => "PR",
            Provider::GitLab => "MR",
        };
        let review_repo = repo.full();
        let reviewer: Reviewer = Arc::new(move |values: &Values| {
            if values.trimmed("head").is_empty() || values.trimmed("base").is_empty() {
                return Err("Source and target branch are required".into());
            }
            if values.trimmed("head") == values.trimmed("base") {
                return Err("Source and target branch are the same".into());
            }
            let mut lines = vec![
                TextLine::tone(format!("New {short_name} in {review_repo}"), Tone::Heading),
                TextLine::new(format!(
                    "{} -> {}",
                    values.trimmed("head"),
                    values.trimmed("base")
                )),
                TextLine::new(format!(
                    "Draft: {}",
                    if values.flag("draft") { "yes" } else { "no" }
                )),
                TextLine::blank(),
                TextLine::tone(values.get("title").to_owned(), Tone::Heading),
            ];
            lines.extend(prose(values.get("body"), Tone::Normal));
            Ok(lines)
        });
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            let (title, body, head, base) = (
                values.trimmed("title"),
                values.get("body").to_owned(),
                values.trimmed("head"),
                values.trimmed("base"),
            );
            match r.provider {
                Provider::GitHub => {
                    let full = r.full();
                    let mut args = vec![
                        "pr",
                        "create",
                        "-R",
                        full.as_str(),
                        "--title",
                        title.as_str(),
                        "--body",
                        body.as_str(),
                        "--base",
                        base.as_str(),
                        "--head",
                        head.as_str(),
                    ];
                    if values.flag("draft") {
                        args.push("--draft");
                    }
                    let out = cli::run_in("gh", &args, &r.host, Some(&cli::neutral_dir()))?;
                    Ok(Outcome::done(format!(
                        "Created {}",
                        out.lines().last().unwrap_or("pull request").trim()
                    )))
                }
                Provider::GitLab => {
                    let title = if values.flag("draft") {
                        format!("Draft: {title}")
                    } else {
                        title
                    };
                    let v = cli::api_write(
                        r.provider,
                        &r.host,
                        "POST",
                        &format!("projects/{}/merge_requests", r.gl_id()),
                        &json!({ "source_branch": head, "target_branch": base, "title": title, "description": body }),
                    )?;
                    Ok(Outcome::done(format!(
                        "Created !{} {}",
                        cli::num(&v, "iid").unwrap_or(0),
                        cli::s(&v, "web_url")
                    )))
                }
            }
        });
        Ok(Spec::new(
            format!("{} · {}", create_name(repo.provider), repo.full()),
            Style::Write,
            format!("Create {short_name}"),
            execute,
        )
        .target(format!("Target: {}", repo.full()))
        .target(account(ctx))
        .field(Field::text("title", "Title", "").required())
        .field(Field::multiline("body", "Description", ""))
        .field(Field::text(
            "head",
            "Source branch",
            ctx.branch.as_deref().unwrap_or(""),
        ))
        .field(Field::text("base", "Target branch", &base))
        .field(Field::toggle("draft", "Draft", false))
        .review(reviewer)
        .draft(draft_key(&repo, ctx, "new-request"))
        .refresh(Refresh::List)
        .activity(format!("Creating {short_name} in {}", repo.full())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::action::ActionKind;

    #[test]
    fn external_review_requires_a_command_and_preserves_target_arguments() {
        for provider in [Provider::GitHub, Provider::GitLab] {
            let repo = RepoRef::new(provider, "git.example.com", "owner/repo");
            for command in [None, Some(""), Some("  ")] {
                assert!(review_action(&repo, 42, command).blocked.is_some());
            }
            let action = review_action(&repo, 42, Some("review-tool"));
            assert!(action.blocked.is_none());
            let ActionKind::Handoff(program, args) = action.kind else {
                panic!("review must hand the terminal to the configured executable");
            };
            assert_eq!(program, "review-tool");
            assert_eq!(
                args,
                [
                    "workflow",
                    "review",
                    "--repository",
                    "https://git.example.com/owner/repo",
                    "--provider",
                    &provider.name().to_ascii_lowercase(),
                    "--request",
                    "42",
                ]
            );
        }
    }
}
