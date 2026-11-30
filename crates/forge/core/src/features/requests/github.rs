//! Pull requests through `gh pr`.
use std::sync::Arc;

use serde_json::Value;

use super::{Head, Listed, PAGE, comment_row, conversation, diff, head_lines, row};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Jump, Open, Page, Row, TextLine, Tone};
use crate::shared::form::Filters;
use crate::shared::identity::RepoRef;

const LIST_FIELDS: &str =
    "number,title,state,author,updatedAt,isDraft,reviewDecision,statusCheckRollup,url";
const VIEW_FIELDS: &str = "number,title,body,author,state,isDraft,headRefName,baseRefName,headRefOid,mergeStateStatus,reviewDecision,statusCheckRollup,comments,latestReviews,url,updatedAt";

pub fn list(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    // gh pr list has no cursor: ask for more and keep the order it returns.
    let limit = (PAGE * page).to_string();
    let target = repo.full();
    let state = filters.get("state").to_lowercase();
    let mut args = vec![
        "pr",
        "list",
        "-R",
        &target,
        "--limit",
        &limit,
        "--state",
        &state,
        "--json",
        LIST_FIELDS,
    ];
    let author = filters.get("author");
    let assignee = filters.get("assignee");
    let label = filters.get("label");
    let mut search: Vec<String> = Vec::new();
    let reviewer = filters.get("reviewer");
    if !reviewer.is_empty() {
        search.push(format!("review-requested:{reviewer}"));
    }
    let query = filters.get("query");
    if !query.is_empty() {
        search.push(query);
    }
    let search = search.join(" ");
    for (flag, value) in [
        ("--author", &author),
        ("--assignee", &assignee),
        ("--label", &label),
        ("--search", &search),
    ] {
        if !value.is_empty() {
            args.push(flag);
            args.push(value);
        }
    }
    let items = cli::array(cli::parse_json(&cli::run("gh", &args, &repo.host)?)?)?;
    let more = items.len() >= PAGE * page;
    let rows = items.iter().map(|item| list_row(repo, item)).collect();
    Ok(Page { rows, more })
}

fn list_row(repo: &RepoRef, item: &Value) -> Row {
    let rollup = item
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    row(
        repo,
        Listed {
            number: cli::num(item, "number").unwrap_or(0),
            title: cli::s(item, "title"),
            state: review_state(item),
            checks: checks(&rollup).0,
            author: cli::ps(item, &["author", "login"]),
            updated: cli::s(item, "updatedAt"),
            url: cli::opt(item, "url"),
        },
    )
}

/// `DRAFT`, `REVIEW`, `APPROVED`, `CHANGES`, `MERGED`, `CLOSED` or `OPEN`.
fn review_state(item: &Value) -> String {
    match cli::s(item, "state") {
        "MERGED" => return "MERGED".into(),
        "CLOSED" => return "CLOSED".into(),
        _ => {}
    }
    if cli::boolean(item, "isDraft") {
        return "DRAFT".into();
    }
    match cli::s(item, "reviewDecision") {
        "APPROVED" => "APPROVED",
        "CHANGES_REQUESTED" => "CHANGES",
        "REVIEW_REQUIRED" => "REVIEW",
        _ => "OPEN",
    }
    .into()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Pass,
    Fail,
    Wait,
}

fn check_outcome(check: &Value) -> Outcome {
    let value = |k| cli::s(check, k).to_ascii_uppercase();
    if cli::s(check, "__typename") == "StatusContext" {
        return match value("state").as_str() {
            "SUCCESS" => Outcome::Pass,
            "FAILURE" | "ERROR" => Outcome::Fail,
            _ => Outcome::Wait,
        };
    }
    if value("status") != "COMPLETED" {
        return Outcome::Wait;
    }
    match value("conclusion").as_str() {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => Outcome::Pass,
        "" => Outcome::Wait,
        _ => Outcome::Fail,
    }
}

/// Overall state (`PASS`, `FAIL`, `WAIT`, `—` without checks) and `passed/total`.
pub(super) fn checks(rollup: &[Value]) -> (String, usize, usize) {
    let outcomes: Vec<Outcome> = rollup.iter().map(check_outcome).collect();
    let passed = outcomes.iter().filter(|o| **o == Outcome::Pass).count();
    let state = if outcomes.is_empty() {
        "—"
    } else if outcomes.contains(&Outcome::Fail) {
        "FAIL"
    } else if outcomes.contains(&Outcome::Wait) {
        "WAIT"
    } else {
        "PASS"
    };
    (state.into(), passed, outcomes.len())
}

pub(super) fn merge_state(value: &str) -> &'static str {
    match value {
        "CLEAN" | "HAS_HOOKS" => "READY",
        "BLOCKED" => "BLOCKED",
        "BEHIND" => "BEHIND",
        "DIRTY" => "CONFLICT",
        "UNSTABLE" => "UNSTABLE",
        "DRAFT" => "DRAFT",
        _ => "UNKNOWN",
    }
}

pub fn detail(repo: &RepoRef, number: u64) -> Result<Detail, CliError> {
    let target = repo.full();
    let n = number.to_string();
    let v = cli::parse_json(&cli::run(
        "gh",
        &["pr", "view", &n, "-R", &target, "--json", VIEW_FIELDS],
        &repo.host,
    )?)?;
    let label = repo.provider.request_label(number);
    let url = cli::opt(&v, "url");
    let rollup = v
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let (check_state, passed, total) = checks(&rollup);
    let reviews = v
        .get("latestReviews")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let approvals = reviews
        .iter()
        .filter(|r| cli::s(r, "state") == "APPROVED")
        .count();
    let changes = reviews
        .iter()
        .any(|r| cli::s(r, "state") == "CHANGES_REQUESTED");
    let reviews_text = match (approvals, changes) {
        (_, true) => format!("changes requested · {approvals} approvals"),
        (0, false) => "none".into(),
        (1, false) => "1 approval".into(),
        (n, false) => format!("{n} approvals"),
    };
    let head = Head {
        title: cli::s(&v, "title"),
        author: cli::ps(&v, &["author", "login"]),
        source: cli::s(&v, "headRefName"),
        target: cli::s(&v, "baseRefName"),
        sha: cli::s(&v, "headRefOid"),
        checks: if total == 0 {
            "—".into()
        } else {
            format!("{check_state} {passed}/{total}")
        },
        reviews: reviews_text,
        merge: merge_state(cli::s(&v, "mergeStateStatus")).into(),
        state: review_state(&v),
        updated: cli::s(&v, "updatedAt"),
        body: cli::s(&v, "body"),
    };
    let base = Detail::text(super::key(number), label.clone(), head_lines(&head)).url(url.clone());

    let comments = v
        .get("comments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let conversation = conversation(
        comments
            .iter()
            .enumerate()
            .map(|(i, c)| {
                comment_row(
                    i,
                    cli::ps(c, &["author", "login"]),
                    cli::s(c, "createdAt"),
                    cli::s(c, "body"),
                )
            })
            .collect(),
    );

    let checks_detail = checks_detail(&rollup);
    let diff_repo = repo.clone();
    let diff_label = label.clone();
    let diff_url = url.clone().map(|u| format!("{u}/files"));
    let diff_loader =
        Arc::new(move || load_diff(&diff_repo, number, &diff_label, diff_url.clone()));

    Ok(base
        .clone()
        .section("Summary", Open::Child(Box::new(base)))
        .section("Conversation", Open::Child(Box::new(conversation)))
        .section("Diff files", Open::Load(diff_loader))
        .section("Checks", Open::Child(Box::new(checks_detail)))
        .section(
            "Review threads",
            Open::Load(super::threads::section(repo, number)),
        ))
}

fn checks_detail(rollup: &[Value]) -> Detail {
    let rows: Vec<Row> = rollup
        .iter()
        .enumerate()
        .map(|(i, check)| {
            let name = if cli::s(check, "__typename") == "StatusContext" {
                cli::s(check, "context")
            } else {
                cli::s(check, "name")
            };
            let state = match check_outcome(check) {
                Outcome::Pass if cli::s(check, "conclusion") == "SKIPPED" => "SKIPPED",
                Outcome::Pass => "PASS",
                Outcome::Fail => "FAIL",
                Outcome::Wait => "WAIT",
            };
            let url = cli::opt(check, "detailsUrl").or_else(|| cli::opt(check, "targetUrl"));
            let run = url.as_deref().and_then(actions_run_id);
            let (open, source) = match (&run, &url) {
                (Some(id), _) => (Open::Jump(Jump::Run(id.clone())), "Actions run".to_owned()),
                (None, Some(url)) => (Open::Web(url.clone()), "External · Open web".to_owned()),
                (None, None) => (Open::Nothing, "External · no link".to_owned()),
            };
            Row::new(
                format!("check:{i}:{name}"),
                format!("check {name}"),
                vec![
                    Cell::fixed(state, 8, state_tone(state)),
                    Cell::flex(name),
                    Cell::fixed(cli::s(check, "workflowName"), 16, Tone::Muted).optional(2),
                    Cell::fixed(source, 20, Tone::Muted).optional(1),
                ],
            )
            .url(url)
            .open(open)
        })
        .collect();
    let header = if rows.is_empty() {
        vec![TextLine::tone(
            "No checks reported for the head commit.",
            Tone::Muted,
        )]
    } else {
        vec![TextLine::tone(
            "Enter opens the Actions run, or the web for external checks.",
            Tone::Muted,
        )]
    };
    Detail::list("checks", "Checks", header, rows)
}

/// The run id in `https://github.com/o/r/actions/runs/123/job/456`.
fn actions_run_id(url: &str) -> Option<String> {
    let rest = url.split("/actions/runs/").nth(1)?;
    let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!id.is_empty()).then_some(id)
}

fn load_diff(
    repo: &RepoRef,
    number: u64,
    label: &str,
    web: Option<String>,
) -> Result<Detail, CliError> {
    let target = repo.full();
    let n = number.to_string();
    match cli::run(
        "gh",
        &["pr", "diff", &n, "-R", &target, "--color", "never"],
        &repo.host,
    ) {
        Ok(text) => Ok(diff::files_detail(
            label,
            diff::parse_unified(&text),
            web,
            false,
        )),
        // Too large for the API: say so and offer the web.
        Err(CliError::Other(msg))
            if msg.contains("406") || msg.to_lowercase().contains("too large") =>
        {
            Ok(diff::files_detail(label, Vec::new(), web, true))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn check_rollup_states() {
        let pass =
            json!({"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SUCCESS"});
        let skip =
            json!({"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SKIPPED"});
        let wait = json!({"__typename": "CheckRun", "status": "IN_PROGRESS", "conclusion": ""});
        let fail = json!({"__typename": "StatusContext", "state": "ERROR"});
        assert_eq!(checks(&[]).0, "—");
        assert_eq!(checks(&[pass.clone(), skip.clone()]), ("PASS".into(), 2, 2));
        assert_eq!(checks(&[pass.clone(), wait]).0, "WAIT");
        assert_eq!(checks(&[pass, fail]).0, "FAIL");
    }

    #[test]
    fn review_states() {
        assert_eq!(
            review_state(&json!({"state": "OPEN", "isDraft": true})),
            "DRAFT"
        );
        assert_eq!(
            review_state(&json!({"state": "OPEN", "reviewDecision": "REVIEW_REQUIRED"})),
            "REVIEW"
        );
        assert_eq!(
            review_state(&json!({"state": "MERGED", "isDraft": true})),
            "MERGED"
        );
    }

    #[test]
    fn finds_actions_run() {
        assert_eq!(
            actions_run_id("https://github.example.com/owner/repo/actions/runs/123/job/456"),
            Some("123".into())
        );
        assert_eq!(actions_run_id("https://ci.example.com/build/1"), None);
    }
}
