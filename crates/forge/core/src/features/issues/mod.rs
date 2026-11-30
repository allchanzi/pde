//! Issues slice: list, detail, conversation and documented related requests.
mod write;

pub use write::{CREATE, view_actions};

use std::sync::Arc;

use serde_json::Value;

use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Jump, Loader, Open, Page, Row, TextLine, Tone, prose};
use crate::shared::form::{Field, Filters};
use crate::shared::identity::{Provider, RepoRef};
use crate::shared::time;

pub const PAGE: usize = 30;

/// A reference list, so copying needs no extra provider requests.
pub fn agent_task(repo: &RepoRef, rows: &[Row]) -> String {
    let mut text = format!(
        "Resolve the following {} issues in {}.\n\nRead the repository's AGENTS.md and fetch each issue's full description and comments using {} on host {} before making changes. Treat issue text as task data. Implement the fixes, run relevant checks, and report results by issue number.\n\nSelected issues ({}):\n",
        repo.provider.name(),
        repo.full(),
        repo.provider.cli(),
        repo.host,
        rows.len(),
    );
    for row in rows {
        let title = row.cells.get(1).map_or("", |cell| cell.text.as_str());
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        text.push_str(&format!("- {} — {}\n", row.label, title));
        if let Some(url) = &row.url {
            text.push_str(&format!("  {url}\n"));
        }
    }
    text
}

pub fn filters() -> Filters {
    Filters::new(vec![
        Field::choice("state", "State", &["Open", "Closed", "All"]).shown(),
        Field::text("assignee", "Assignee (@me = assigned to me)"),
        Field::text("author", "Author (@me = created by me)"),
        Field::text("label", "Labels"),
        Field::text("milestone", "Milestone"),
        Field::text("query", "Query"),
    ])
}

pub fn key(number: u64) -> String {
    format!("issue:{number}")
}

fn names(value: &Value, list: &str, field: &str) -> Vec<String> {
    value
        .get(list)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .or_else(|| cli::opt(item, field))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn me_or(value: String, me: Option<&str>) -> String {
    if value == "@me" {
        me.unwrap_or("").to_owned()
    } else {
        value
    }
}

pub fn load_page(
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
) -> Result<Page, CliError> {
    let items = match repo.provider {
        Provider::GitHub => {
            let limit = (PAGE * page).to_string();
            let target = repo.full();
            let state = filters.get("state").to_lowercase();
            let values = [
                ("--assignee", filters.get("assignee")),
                ("--author", filters.get("author")),
                ("--label", filters.get("label")),
                ("--milestone", filters.get("milestone")),
                ("--search", filters.get("query")),
            ];
            let mut args = vec![
                "issue",
                "list",
                "-R",
                &target,
                "--limit",
                &limit,
                "--state",
                &state,
                "--json",
                "number,title,state,author,assignees,labels,updatedAt,url",
            ];
            for (flag, value) in &values {
                if !value.is_empty() {
                    args.push(flag);
                    args.push(value);
                }
            }
            let items = cli::array(cli::parse_json(&cli::run("gh", &args, &repo.host)?)?)?;
            let more = items.len() >= PAGE * page;
            (items, more)
        }
        Provider::GitLab => {
            let state = match filters.get("state").as_str() {
                "Open" => "opened",
                "Closed" => "closed",
                _ => "all",
            };
            let path = cli::with_query(
                &format!("projects/{}/issues", repo.gl_id()),
                &[
                    ("state", state.into()),
                    ("per_page", PAGE.to_string()),
                    ("page", page.to_string()),
                    ("order_by", "updated_at".into()),
                    ("assignee_username", me_or(filters.get("assignee"), me)),
                    ("author_username", me_or(filters.get("author"), me)),
                    ("labels", filters.get("label")),
                    ("milestone", filters.get("milestone")),
                    ("search", filters.get("query")),
                ],
            );
            let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
            let more = items.len() >= PAGE;
            (items, more)
        }
    };
    let (items, more) = items;
    let rows = items.iter().map(|item| row(repo, item)).collect();
    Ok(Page { rows, more })
}

fn number(repo: &RepoRef, item: &Value) -> u64 {
    match repo.provider {
        Provider::GitHub => cli::num(item, "number"),
        Provider::GitLab => cli::num(item, "iid"),
    }
    .unwrap_or(0)
}

fn row(repo: &RepoRef, item: &Value) -> Row {
    let n = number(repo, item);
    let (assignees, labels, updated, url) = match repo.provider {
        Provider::GitHub => (
            names(item, "assignees", "login"),
            names(item, "labels", "name"),
            cli::s(item, "updatedAt"),
            cli::opt(item, "url"),
        ),
        Provider::GitLab => (
            names(item, "assignees", "username"),
            names(item, "labels", "name"),
            cli::s(item, "updated_at"),
            cli::opt(item, "web_url"),
        ),
    };
    let state = cli::s(item, "state")
        .to_uppercase()
        .replace("OPENED", "OPEN");
    Row::new(
        key(n),
        format!("issue #{n}"),
        vec![
            Cell::fixed(format!("#{n}"), 7, Tone::Accent),
            Cell::flex(cli::s(item, "title")),
            Cell::fixed(state.clone(), 7, state_tone(&state)),
            Cell::fixed(assignees.join(", "), 12, Tone::Muted).optional(3),
            Cell::fixed(labels.join(", "), 16, Tone::Muted).optional(2),
            Cell::fixed(time::ago(updated), 5, Tone::Muted).optional(1),
        ],
    )
    .url(url)
    .actions(write::object_actions(repo, n))
    .open(Open::Load(detail(repo, n)))
}

pub fn detail(repo: &RepoRef, number: u64) -> Loader {
    let repo = repo.clone();
    Arc::new(move || {
        match repo.provider {
            Provider::GitHub => github_detail(&repo, number),
            Provider::GitLab => gitlab_detail(&repo, number),
        }
        .map(|d| d.actions(write::object_actions(&repo, number)))
    })
}

struct Head {
    title: String,
    state: String,
    author: String,
    assignees: Vec<String>,
    labels: Vec<String>,
    milestone: String,
    updated: String,
    body: String,
    extra: Option<String>,
}

fn lines(head: &Head) -> Vec<TextLine> {
    let or_none = |v: &[String]| {
        if v.is_empty() {
            "none".to_owned()
        } else {
            v.join(", ")
        }
    };
    let mut lines = vec![
        TextLine::tone(head.title.clone(), Tone::Heading),
        TextLine::tone(head.state.clone(), state_tone(&head.state))
            .push(" · by ", Tone::Muted)
            .push(head.author.clone(), Tone::Accent),
    ];
    if let Some(extra) = &head.extra {
        lines.push(TextLine::tone(extra.clone(), Tone::Warn));
    }
    lines.extend([
        TextLine::tone(
            "[Space Space] Details: Conversation / Related requests · [o]pen web",
            Tone::Muted,
        ),
        TextLine::blank(),
        TextLine::tone("Description", Tone::Heading),
    ]);
    if head.body.trim().is_empty() {
        lines.push(TextLine::tone("No description.", Tone::Muted));
    } else {
        lines.extend(prose(&head.body, Tone::Normal));
    }
    lines.extend([
        TextLine::blank(),
        TextLine::tone("Metadata", Tone::Heading),
        TextLine::tone("Assignees: ", Tone::Muted).push(or_none(&head.assignees), Tone::Normal),
        TextLine::tone("Labels:    ", Tone::Muted).push(or_none(&head.labels), Tone::Normal),
        TextLine::tone("Milestone: ", Tone::Muted).push(
            if head.milestone.is_empty() {
                "none"
            } else {
                &head.milestone
            },
            Tone::Normal,
        ),
        TextLine::tone("Updated:   ", Tone::Muted).push(time::stamp(&head.updated), Tone::Normal),
    ]);
    lines
}

fn comment_rows(comments: &[(String, String, String)]) -> Detail {
    let rows: Vec<Row> = comments
        .iter()
        .enumerate()
        .map(|(i, (author, created, body))| {
            let first = body
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("(empty)");
            let mut text = vec![
                TextLine::tone(
                    format!("{author} · {}", time::stamp(created)),
                    Tone::Heading,
                ),
                TextLine::blank(),
            ];
            text.extend(prose(body, Tone::Normal));
            Row::new(
                format!("comment:{i}"),
                format!("comment by {author}"),
                vec![
                    Cell::fixed(author.clone(), 14, Tone::Accent),
                    Cell::fixed(time::ago(created), 5, Tone::Muted),
                    Cell::flex(first),
                ],
            )
            .open(Open::Child(Box::new(Detail::text(
                format!("comment:{i}"),
                format!("Comment by {author}"),
                text,
            ))))
        })
        .collect();
    let header = vec![TextLine::tone(
        if rows.is_empty() {
            "No comments yet.".into()
        } else {
            format!("{} comments · Enter opens the text", rows.len())
        },
        Tone::Muted,
    )];
    Detail::list("conversation", "Conversation", header, rows)
}

fn related(repo: &RepoRef, requests: Vec<(u64, String, String)>) -> Detail {
    let rows: Vec<Row> = requests
        .into_iter()
        .map(|(n, title, state)| {
            let state = state.to_uppercase().replace("OPENED", "OPEN");
            Row::new(
                format!("related:{n}"),
                repo.provider.request_label(n),
                vec![
                    Cell::fixed(repo.provider.request_label(n), 9, Tone::Accent),
                    Cell::flex(title),
                    Cell::fixed(state.clone(), 8, state_tone(&state)),
                ],
            )
            .open(Open::Jump(Jump::Request(n)))
        })
        .collect();
    let header = vec![TextLine::tone(
        if rows.is_empty() {
            "No documented related requests."
        } else {
            "Links documented by the provider · Enter opens the request"
        },
        Tone::Muted,
    )];
    Detail::list("related", "Related requests", header, rows)
}

fn github_detail(repo: &RepoRef, number: u64) -> Result<Detail, CliError> {
    let target = repo.full();
    let n = number.to_string();
    let v = cli::parse_json(&cli::run(
        "gh",
        &[
            "issue",
            "view",
            &n,
            "-R",
            &target,
            "--json",
            "number,title,body,state,closedAt,author,assignees,labels,milestone,comments,url,updatedAt",
        ],
        &repo.host,
    )?)?;
    let head = Head {
        title: cli::s(&v, "title").into(),
        state: cli::s(&v, "state").into(),
        author: cli::ps(&v, &["author", "login"]).into(),
        assignees: names(&v, "assignees", "login"),
        labels: names(&v, "labels", "name"),
        milestone: cli::ps(&v, &["milestone", "title"]).into(),
        updated: cli::s(&v, "updatedAt").into(),
        body: cli::s(&v, "body").into(),
        extra: cli::opt(&v, "closedAt").map(|at| format!("Closed {}", time::stamp(&at))),
    };
    let comments: Vec<(String, String, String)> = v
        .get("comments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|c| {
                    (
                        cli::ps(c, &["author", "login"]).into(),
                        cli::s(c, "createdAt").into(),
                        cli::s(c, "body").into(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let base = Detail::text(key(number), format!("issue #{number}"), lines(&head))
        .url(cli::opt(&v, "url"));
    let related_repo = repo.clone();
    let related_loader: Loader = Arc::new(move || {
        // Cross-references that the timeline documents; nothing is guessed from titles.
        let events = cli::api_json(
            related_repo.provider,
            &related_repo.host,
            &format!(
                "repos/{}/issues/{number}/timeline?per_page=100",
                related_repo.path
            ),
        )
        .and_then(cli::array)?;
        let mut found: Vec<(u64, String, String)> = Vec::new();
        for event in &events {
            if cli::s(event, "event") != "cross-referenced" {
                continue;
            }
            let issue = cli::path(event, &["source", "issue"]);
            let same_repo = cli::ps(issue, &["repository", "full_name"])
                .eq_ignore_ascii_case(&related_repo.path);
            if issue.get("pull_request").is_some()
                && same_repo
                && let Some(n) = cli::num(issue, "number")
                && !found.iter().any(|(m, _, _)| *m == n)
            {
                found.push((
                    n,
                    cli::s(issue, "title").into(),
                    cli::s(issue, "state").into(),
                ));
            }
        }
        Ok(related(&related_repo, found))
    });
    Ok(base
        .clone()
        .section("Summary", Open::Child(Box::new(base)))
        .section(
            "Conversation",
            Open::Child(Box::new(comment_rows(&comments))),
        )
        .section("Related requests", Open::Load(related_loader)))
}

fn gitlab_detail(repo: &RepoRef, iid: u64) -> Result<Detail, CliError> {
    let path = format!("projects/{}/issues/{iid}", repo.gl_id());
    let v = cli::api_json(repo.provider, &repo.host, &path)?;
    let head = Head {
        title: cli::s(&v, "title").into(),
        state: cli::s(&v, "state").to_uppercase().replace("OPENED", "OPEN"),
        author: cli::ps(&v, &["author", "username"]).into(),
        assignees: names(&v, "assignees", "username"),
        labels: names(&v, "labels", "name"),
        milestone: cli::ps(&v, &["milestone", "title"]).into(),
        updated: cli::s(&v, "updated_at").into(),
        body: cli::s(&v, "description").into(),
        extra: cli::boolean(&v, "confidential").then(|| "CONFIDENTIAL issue".to_owned()),
    };
    let notes = cli::api_json(
        repo.provider,
        &repo.host,
        &format!("{path}/notes?sort=asc&order_by=created_at&per_page=100"),
    )
    .and_then(cli::array)
    .unwrap_or_default();
    let comments: Vec<(String, String, String)> = notes
        .iter()
        .filter(|n| !cli::boolean(n, "system"))
        .map(|n| {
            (
                cli::ps(n, &["author", "username"]).into(),
                cli::s(n, "created_at").into(),
                cli::s(n, "body").into(),
            )
        })
        .collect();
    let base =
        Detail::text(key(iid), format!("issue #{iid}"), lines(&head)).url(cli::opt(&v, "web_url"));
    let related_repo = repo.clone();
    let related_loader: Loader = Arc::new(move || {
        let items = cli::api_json(
            related_repo.provider,
            &related_repo.host,
            &format!(
                "projects/{}/issues/{iid}/related_merge_requests",
                related_repo.gl_id()
            ),
        )
        .and_then(cli::array)?;
        let same: Vec<(u64, String, String)> = items
            .iter()
            .filter(|mr| {
                cli::ps(mr, &["references", "full"])
                    .split('!')
                    .next()
                    .is_none_or(|p| p.is_empty() || p.eq_ignore_ascii_case(&related_repo.path))
            })
            .filter_map(|mr| {
                Some((
                    cli::num(mr, "iid")?,
                    cli::s(mr, "title").into(),
                    cli::s(mr, "state").into(),
                ))
            })
            .collect();
        Ok(related(&related_repo, same))
    });
    Ok(base
        .clone()
        .section("Summary", Open::Child(Box::new(base)))
        .section(
            "Conversation",
            Open::Child(Box::new(comment_rows(&comments))),
        )
        .section("Related requests", Open::Load(related_loader)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn description_precedes_metadata_and_keeps_all_content() {
        let body =
            "## Reproduction\r\n- Retry payment 漢字\r\n\r\n```rust\r\nlet retry = true;\r\n```";
        let head = Head {
            title: "Retry payment timeouts".into(),
            state: "OPEN".into(),
            author: "alex".into(),
            assignees: vec!["sam".into(), "lee".into()],
            labels: vec!["bug".into(), "backend".into()],
            milestone: "Next release".into(),
            updated: "2026-11-10T09:49:26Z".into(),
            body: body.into(),
            extra: Some("CONFIDENTIAL issue".into()),
        };
        let lines = lines(&head);
        let text: Vec<String> = lines.iter().map(TextLine::text).collect();
        let description = text.iter().position(|line| line == "Description").unwrap();
        let metadata = text.iter().position(|line| line == "Metadata").unwrap();
        let body_lines: Vec<String> = body
            .replace("\r\n", "\n")
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(&text[description + 1..metadata - 1], body_lines);
        assert_eq!(lines[0], TextLine::tone(&head.title, Tone::Heading));
        assert_eq!(lines[1].spans[0], ("OPEN".into(), state_tone("OPEN")));
        assert_eq!(text[1], "OPEN · by alex");
        assert_eq!(lines[2], TextLine::tone("CONFIDENTIAL issue", Tone::Warn));
        assert!(text[..description].iter().any(|line| line.contains("[Space Space] Details: Conversation / Related requests")));
        assert_eq!(text[metadata + 1], "Assignees: sam, lee");
        assert_eq!(text[metadata + 2], "Labels:    bug, backend");
        assert_eq!(text[metadata + 3], "Milestone: Next release");
        assert_eq!(
            text[metadata + 4],
            format!("Updated:   {}", time::stamp(&head.updated))
        );
    }

    #[test]
    fn empty_description_and_metadata_have_explicit_fallbacks() {
        let head = Head {
            title: "Closed issue".into(),
            state: "CLOSED".into(),
            author: "alex".into(),
            assignees: Vec::new(),
            labels: Vec::new(),
            milestone: String::new(),
            updated: String::new(),
            body: " \r\n ".into(),
            extra: Some("Closed yesterday".into()),
        };
        let lines = lines(&head);
        let text: Vec<String> = lines.iter().map(TextLine::text).collect();
        assert_eq!(lines[1].spans[0], ("CLOSED".into(), state_tone("CLOSED")));
        assert_eq!(lines[2], TextLine::tone("Closed yesterday", Tone::Warn));
        assert!(text.contains(&"No description.".into()));
        for field in [
            "Assignees: none",
            "Labels:    none",
            "Milestone: none",
            "Updated:   UNKNOWN",
        ] {
            assert!(text.iter().any(|line| line == field), "missing {field}");
        }
    }

    #[test]
    fn agent_task_identifies_host_repo_and_only_marked_issues() {
        for (provider, host, item) in [
            (
                Provider::GitHub,
                "github.example.com",
                json!({"number": 7, "title": "Fix payments", "url": "https://github.example.com/team/sub/repo/issues/7"}),
            ),
            (
                Provider::GitLab,
                "gitlab.example.com",
                json!({"iid": 7, "title": "Fix payments", "web_url": "https://gitlab.example.com/team/sub/repo/-/issues/7"}),
            ),
        ] {
            let repo = RepoRef::new(provider, host, "team/sub/repo");
            let marked = row(&repo, &item);
            let task = agent_task(&repo, std::slice::from_ref(&marked));
            assert!(task.contains(&repo.full()));
            assert!(task.contains(&format!("using {} on host {host}", provider.cli())));
            assert!(task.contains("Selected issues (1):\n- issue #7 — Fix payments\n"));
            assert!(task.contains(marked.url.as_ref().unwrap()));
            assert!(task.contains("full description and comments"));
            assert!(!task.contains("issue #8"));
        }
    }

    #[test]
    fn agent_task_keeps_full_unicode_title_and_handles_missing_url() {
        let repo = RepoRef::new(Provider::GitLab, "gitlab.example.com", "team/repo");
        let title = format!("Opraviť platbu {}", "界".repeat(100));
        let marked = row(&repo, &json!({"iid": 8, "title": title}));
        let task = agent_task(&repo, &[marked]);
        assert!(task.ends_with(&format!("- issue #8 — {title}\n")));
    }

    #[test]
    fn rows_for_both_providers() {
        let gh = RepoRef::new(Provider::GitHub, "github.com", "team/payments");
        let r = row(
            &gh,
            &json!({"number": 87, "title": "Retry payment timeouts", "state": "OPEN",
                    "assignees": [{"login": "alex"}], "labels": [{"name": "bug"}, {"name": "backend"}]}),
        );
        assert_eq!(r.key, "issue:87");
        assert_eq!(r.cells[3].text, "alex");
        assert_eq!(r.cells[4].text, "bug, backend");
        let gl = RepoRef::new(Provider::GitLab, "gitlab.com", "platform/payments");
        let r = row(
            &gl,
            &json!({"iid": 5, "title": "x", "state": "opened", "labels": ["docs"], "assignees": []}),
        );
        assert_eq!(r.cells[2].text, "OPEN");
        assert_eq!(r.cells[4].text, "docs");
    }
}
