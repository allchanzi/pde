//! Write actions of issues: comment, edit (title, body, assignees, existing
//! labels and milestone), close/reopen with a reason, and create.
use std::sync::Arc;

use serde_json::{Value, json};

use crate::shared::action::{
    Action, Builder, Ctx, Executor, Field, Outcome, Refresh, Reviewer, Spec, Style, Values,
};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::{TextLine, Tone, prose};
use crate::shared::identity::{Provider, RepoRef};

pub const CREATE: &str = "New issue";

pub fn object_actions(repo: &RepoRef, n: u64) -> Vec<Action> {
    vec![
        Action::form("Comment", comment(repo, n)),
        Action::form("Edit", edit(repo, Some(n))),
        Action::form("Close", state_change(repo, n, true)),
        Action::form("Reopen", state_change(repo, n, false)),
    ]
}

pub fn view_actions(repo: &RepoRef) -> Vec<Action> {
    vec![Action::form(CREATE, edit(repo, None))]
}

fn draft_key(repo: &RepoRef, ctx: &Ctx, object: &str) -> String {
    format!(
        "{}/{}/{}/{object}",
        repo.host,
        ctx.me.as_deref().unwrap_or("?"),
        repo.path
    )
}

fn path(repo: &RepoRef, n: u64) -> String {
    match repo.provider {
        Provider::GitHub => format!("repos/{}/issues/{n}", repo.path),
        Provider::GitLab => format!("projects/{}/issues/{n}", repo.gl_id()),
    }
}

#[derive(Clone, Default)]
struct Issue {
    title: String,
    body: String,
    state: String,
    labels: Vec<String>,
    assignees: Vec<String>,
    milestone: String,
    updated: String,
    confidential: bool,
}

fn names(v: &Value, list: &str, field: &str) -> Vec<String> {
    v.get(list)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.as_str().map(str::to_owned).or_else(|| cli::opt(i, field)))
                .collect()
        })
        .unwrap_or_default()
}

fn issue(repo: &RepoRef, n: u64) -> Result<Issue, CliError> {
    let v = cli::api_json(repo.provider, &repo.host, &path(repo, n))?;
    Ok(match repo.provider {
        Provider::GitHub => Issue {
            title: cli::s(&v, "title").into(),
            body: cli::s(&v, "body").into(),
            state: cli::s(&v, "state").to_uppercase(),
            labels: names(&v, "labels", "name"),
            assignees: names(&v, "assignees", "login"),
            milestone: cli::ps(&v, &["milestone", "title"]).into(),
            updated: cli::s(&v, "updated_at").into(),
            confidential: false,
        },
        Provider::GitLab => Issue {
            title: cli::s(&v, "title").into(),
            body: cli::s(&v, "description").into(),
            state: cli::s(&v, "state").to_uppercase().replace("OPENED", "OPEN"),
            labels: names(&v, "labels", "name"),
            assignees: names(&v, "assignees", "username"),
            milestone: cli::ps(&v, &["milestone", "title"]).into(),
            updated: cli::s(&v, "updated_at").into(),
            confidential: cli::boolean(&v, "confidential"),
        },
    })
}

/// Existing labels and milestones (title → id/number); nothing is created.
/// Label names and (milestone title, id) pairs.
type Options = (Vec<String>, Vec<(String, u64)>);

fn options(repo: &RepoRef) -> Result<Options, CliError> {
    let (labels, milestones) = match repo.provider {
        Provider::GitHub => (
            format!("repos/{}/labels?per_page=100", repo.path),
            format!("repos/{}/milestones?state=open&per_page=100", repo.path),
        ),
        Provider::GitLab => (
            format!("projects/{}/labels?per_page=100", repo.gl_id()),
            format!(
                "projects/{}/milestones?state=active&per_page=100",
                repo.gl_id()
            ),
        ),
    };
    let labels = cli::array(cli::api_json(repo.provider, &repo.host, &labels)?)?
        .iter()
        .map(|l| cli::s(l, "name").to_owned())
        .collect();
    let id_key = if repo.provider == Provider::GitHub {
        "number"
    } else {
        "id"
    };
    let milestones = cli::array(cli::api_json(repo.provider, &repo.host, &milestones)?)?
        .iter()
        .filter_map(|m| Some((cli::s(m, "title").to_owned(), cli::num(m, id_key)?)))
        .collect();
    Ok((labels, milestones))
}

fn gl_user_ids(repo: &RepoRef, names: &[String]) -> Result<Vec<u64>, CliError> {
    names
        .iter()
        .map(|name| {
            let users = cli::array(cli::api_json(
                repo.provider,
                &repo.host,
                &format!("users?username={}", crate::shared::identity::encode(name)),
            )?)?;
            users
                .first()
                .and_then(|u| cli::num(u, "id"))
                .ok_or_else(|| CliError::NotFound(format!("GitLab user {name}")))
        })
        .collect()
}

fn comment(repo: &RepoRef, n: u64) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            let body = values.get("body");
            match r.provider {
                Provider::GitHub => cli::run(
                    "gh",
                    &[
                        "issue",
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
                    &format!("{}/notes", path(&r, n)),
                    &json!({ "body": body }),
                )
                .map(|_| ()),
            }
            .map(|()| Outcome::done(format!("Comment posted on issue #{n}")))
        });
        let target = format!("{} issue #{n}", repo.full());
        let review_target = target.clone();
        let review: Reviewer = Arc::new(move |values: &Values| {
            let mut lines = vec![
                TextLine::tone(format!("Comment on {review_target}"), Tone::Heading),
                TextLine::blank(),
            ];
            lines.extend(prose(values.get("body"), Tone::Normal));
            Ok(lines)
        });
        Ok(Spec::new(
            format!("Comment on issue #{n}"),
            Style::Write,
            "Publish",
            execute,
        )
        .target(format!("Target: {target}"))
        .target(format!(
            "Account: {}",
            ctx.me.as_deref().unwrap_or("UNKNOWN")
        ))
        .field(Field::multiline("body", "Comment", "").required())
        .review(review)
        .draft(draft_key(&repo, ctx, &format!("issue/{n}/comment")))
        .refresh(Refresh::Detail)
        .activity(format!("Posting comment on issue #{n}")))
    })
}

/// Edit an issue, or create one when `n` is `None`.
fn edit(repo: &RepoRef, n: Option<u64>) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let old = match n {
            Some(n) => issue(&repo, n)?,
            None => Issue::default(),
        };
        let (labels, milestones) = options(&repo)?;
        let mut milestone_names = vec!["none".to_owned()];
        milestone_names.extend(milestones.iter().map(|(t, _)| t.clone()));
        let current_milestone = if old.milestone.is_empty() {
            "none".to_owned()
        } else {
            old.milestone.clone()
        };
        if !milestone_names.contains(&current_milestone) {
            milestone_names.push(current_milestone.clone());
        }
        let confidential = Field::toggle("confidential", "Confidential", old.confidential);
        let confidential = if repo.provider == Provider::GitHub {
            confidential.unsupported("GitHub issues have no confidential flag")
        } else {
            confidential
        };
        let label = n.map_or("new issue".to_owned(), |n| format!("issue #{n}"));
        let review_old = old.clone();
        let review_target = format!("{} {label}", repo.full());
        let review: Reviewer = Arc::new(move |values: &Values| {
            let mut lines = vec![
                TextLine::tone(review_target.clone(), Tone::Heading),
                TextLine::blank(),
            ];
            let mut changed = |name: &str, old: String, new: String| {
                if old != new {
                    lines.push(TextLine::tone(name.to_owned(), Tone::Heading));
                    if !old.is_empty() {
                        lines.push(TextLine::tone(format!("- {old}"), Tone::Removed));
                    }
                    lines.push(TextLine::tone(format!("+ {new}"), Tone::Added));
                }
            };
            changed("Title", review_old.title.clone(), values.trimmed("title"));
            changed(
                "Assignees",
                review_old.assignees.join(", "),
                values.list("assignees").join(", "),
            );
            changed(
                "Labels",
                review_old.labels.join(", "),
                values.list("labels").join(", "),
            );
            let milestone = if review_old.milestone.is_empty() {
                "none".to_owned()
            } else {
                review_old.milestone.clone()
            };
            changed("Milestone", milestone, values.get("milestone").to_owned());
            if values.get("body") != review_old.body {
                lines.push(TextLine::tone("Description", Tone::Heading));
                lines.extend(prose(values.get("body"), Tone::Normal));
            }
            if values.flag("confidential") {
                lines.push(TextLine::tone(
                    "CONFIDENTIAL: visible only to project members with access",
                    Tone::Warn,
                ));
            }
            if lines.len() == 2 {
                return Err("Nothing changed".into());
            }
            Ok(lines)
        });
        let r = repo.clone();
        let exec_old = old.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            if let Some(n) = n {
                let fresh = issue(&r, n)?;
                if fresh.updated != exec_old.updated {
                    return Ok(Outcome::conflict(
                        "Changed remotely since you opened the form; your edits are kept",
                    ));
                }
            }
            let milestone = values.get("milestone");
            let milestone_id = milestones
                .iter()
                .find(|(t, _)| t == milestone)
                .map(|(_, id)| *id);
            let value = match r.provider {
                Provider::GitHub => {
                    let mut body = json!({
                        "title": values.trimmed("title"),
                        "body": values.get("body"),
                        "labels": values.list("labels"),
                        "assignees": values.list("assignees"),
                    });
                    body["milestone"] = milestone_id.map_or(Value::Null, |id| json!(id));
                    let (method, endpoint) = match n {
                        Some(n) => ("PATCH", path(&r, n)),
                        None => ("POST", format!("repos/{}/issues", r.path)),
                    };
                    cli::api_write(r.provider, &r.host, method, &endpoint, &body)?
                }
                Provider::GitLab => {
                    let ids = gl_user_ids(&r, &values.list("assignees"))?;
                    let body = json!({
                        "title": values.trimmed("title"),
                        "description": values.get("body"),
                        "labels": values.list("labels").join(","),
                        "assignee_ids": ids,
                        "milestone_id": milestone_id.unwrap_or(0),
                        "confidential": values.flag("confidential"),
                    });
                    let (method, endpoint) = match n {
                        Some(n) => ("PUT", path(&r, n)),
                        None => ("POST", format!("projects/{}/issues", r.gl_id())),
                    };
                    cli::api_write(r.provider, &r.host, method, &endpoint, &body)?
                }
            };
            let number = cli::num(&value, "number")
                .or_else(|| cli::num(&value, "iid"))
                .unwrap_or(0);
            Ok(Outcome::done(match n {
                Some(_) => format!("Saved issue #{number}"),
                None => format!("Created issue #{number}"),
            }))
        });
        let (title, commit, object) = match n {
            Some(n) => (
                format!("Edit issue #{n}"),
                "Save",
                format!("issue/{n}/edit"),
            ),
            None => (
                format!("{CREATE} · {}", repo.full()),
                "Create issue",
                "new-issue".to_owned(),
            ),
        };
        Ok(Spec::new(title, Style::Write, commit, execute)
            .target(format!("Target: {} {label}", repo.full()))
            .target(format!(
                "Account: {}",
                ctx.me.as_deref().unwrap_or("UNKNOWN")
            ))
            .field(Field::text("title", "Title", &old.title).required())
            .field(Field::multiline("body", "Description", &old.body))
            .field(Field::text(
                "assignees",
                "Assignees (logins, comma)",
                &old.assignees.join(","),
            ))
            .field(Field::multi(
                "labels",
                "Labels (Space marks)",
                labels,
                &old.labels,
            ))
            .field(Field::choice(
                "milestone",
                "Milestone",
                milestone_names,
                &current_milestone,
            ))
            .field(confidential)
            .review(review)
            .draft(draft_key(&repo, ctx, &object))
            .refresh(if n.is_some() {
                Refresh::Both
            } else {
                Refresh::List
            })
            .activity(match n {
                Some(n) => format!("Editing issue #{n}"),
                None => format!("Creating issue in {}", repo.full()),
            }))
    })
}

fn state_change(repo: &RepoRef, n: u64, close: bool) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = issue(&repo, n)?;
        let verb = if close { "Close" } else { "Reopen" };
        match (close, now.state.as_str()) {
            (true, "OPEN") | (false, "CLOSED") => {}
            (_, state) => {
                return Err(CliError::Unsupported(format!(
                    "issue #{n} is {state}; {verb} does not apply"
                )));
            }
        }
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            match (r.provider, close) {
                (Provider::GitHub, true) => cli::run(
                    "gh",
                    &[
                        "issue",
                        "close",
                        &n.to_string(),
                        "-R",
                        &r.full(),
                        "--reason",
                        values.get("reason"),
                    ],
                    &r.host,
                )
                .map(|_| ()),
                (Provider::GitHub, false) => cli::run(
                    "gh",
                    &["issue", "reopen", &n.to_string(), "-R", &r.full()],
                    &r.host,
                )
                .map(|_| ()),
                (Provider::GitLab, _) => cli::api_write(
                    r.provider,
                    &r.host,
                    "PUT",
                    &path(&r, n),
                    &json!({ "state_event": if close { "close" } else { "reopen" } }),
                )
                .map(|_| ()),
            }
            .map(|()| {
                Outcome::done(format!(
                    "{} issue #{n} · {} is available",
                    if close { "Closed" } else { "Reopened" },
                    if close { "Reopen" } else { "Close" }
                ))
            })
        });
        let mut spec = Spec::new(
            format!("{verb} issue #{n}"),
            Style::Confirm,
            format!("{verb} issue #{n}"),
            execute,
        )
        .target(format!("Target: {} issue #{n}", repo.full()))
        .target(format!(
            "Account: {}",
            ctx.me.as_deref().unwrap_or("UNKNOWN")
        ))
        .summary(vec![
            TextLine::tone(now.title.clone(), Tone::Heading),
            TextLine::new(format!("State now: {}", now.state)),
        ])
        .activity(format!("{verb} issue #{n}"));
        if close {
            let reason = Field::choice(
                "reason",
                "Reason",
                vec!["completed".into(), "not planned".into()],
                "completed",
            );
            spec = spec.field(if repo.provider == Provider::GitLab {
                reason.unsupported("GitLab has no close reason")
            } else {
                reason
            });
        }
        Ok(spec)
    })
}
