//! Merge requests through the GitLab API (`glab api`).
use std::sync::Arc;

use serde_json::Value;

use super::{Head, Listed, PAGE, comment_row, conversation, diff, head_lines, row};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Jump, Open, Page, Row, TextLine, Tone};
use crate::shared::form::Filters;
use crate::shared::identity::RepoRef;

fn me_or(value: String, me: Option<&str>) -> String {
    if value == "@me" {
        me.unwrap_or("").to_owned()
    } else {
        value
    }
}

pub fn list(
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
) -> Result<Page, CliError> {
    let state = match filters.get("state").as_str() {
        "Open" => "opened",
        "Closed" => "closed",
        "Merged" => "merged",
        _ => "all",
    };
    let path = cli::with_query(
        &format!("projects/{}/merge_requests", repo.gl_id()),
        &[
            ("state", state.into()),
            ("per_page", PAGE.to_string()),
            ("page", page.to_string()),
            ("order_by", "updated_at".into()),
            ("author_username", me_or(filters.get("author"), me)),
            ("assignee_username", me_or(filters.get("assignee"), me)),
            ("reviewer_username", me_or(filters.get("reviewer"), me)),
            ("labels", filters.get("label")),
            ("search", filters.get("query")),
        ],
    );
    let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
    let more = items.len() >= PAGE;
    let rows = items
        .iter()
        .map(|item| {
            row(
                repo,
                Listed {
                    number: cli::num(item, "iid").unwrap_or(0),
                    title: cli::s(item, "title"),
                    state: state_word(item),
                    checks: merge_word(cli::s(item, "detailed_merge_status")).into(),
                    author: cli::ps(item, &["author", "username"]),
                    updated: cli::s(item, "updated_at"),
                    url: cli::opt(item, "web_url"),
                },
            )
        })
        .collect();
    Ok(Page { rows, more })
}

fn state_word(item: &Value) -> String {
    match cli::s(item, "state") {
        "merged" => "MERGED".into(),
        "closed" => "CLOSED".into(),
        "locked" => "LOCKED".into(),
        _ if cli::boolean(item, "draft") || cli::boolean(item, "work_in_progress") => {
            "DRAFT".into()
        }
        _ => "OPEN".into(),
    }
}

/// GitLab's detailed merge status in a few words; unknown stays UNKNOWN.
pub(super) fn merge_word(status: &str) -> &'static str {
    match status {
        "mergeable" => "READY",
        "not_approved" | "requested_changes" => "REVIEW",
        "ci_still_running" | "checking" | "unchecked" | "preparing" | "approvals_syncing" => "WAIT",
        "ci_must_pass" => "CI FAIL",
        "draft_status" => "DRAFT",
        "conflict" | "need_rebase" => "CONFLICT",
        "discussions_not_resolved"
        | "blocked_status"
        | "external_status_checks"
        | "jira_association_missing"
        | "not_open"
        | "merge_request_blocked"
        | "security_policy_violations"
        | "commits_status"
        | "merge_time"
        | "locked_paths"
        | "locked_lfs_files"
        | "title_regex" => "BLOCKED",
        _ => "UNKNOWN",
    }
}

pub fn detail(repo: &RepoRef, iid: u64) -> Result<Detail, CliError> {
    let base_path = format!("projects/{}/merge_requests/{iid}", repo.gl_id());
    let v = cli::api_json(repo.provider, &repo.host, &base_path)?;
    let label = repo.provider.request_label(iid);
    let url = cli::opt(&v, "web_url");
    // Approvals and notes are separate calls; their absence is shown, not hidden.
    let approvals =
        cli::api_json(repo.provider, &repo.host, &format!("{base_path}/approvals")).ok();
    let reviews = match &approvals {
        Some(a) => {
            let n = a
                .get("approved_by")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let left = cli::num(a, "approvals_left").unwrap_or(0);
            format!(
                "{n} approval{} · {left} required left",
                if n == 1 { "" } else { "s" }
            )
        }
        None => "UNKNOWN".into(),
    };
    let pipeline = cli::path(&v, &["head_pipeline"]);
    let pipeline_status = cli::s(pipeline, "status").to_uppercase();
    let head = Head {
        title: cli::s(&v, "title"),
        author: cli::ps(&v, &["author", "username"]),
        source: cli::s(&v, "source_branch"),
        target: cli::s(&v, "target_branch"),
        sha: cli::s(&v, "sha"),
        checks: if pipeline_status.is_empty() {
            "UNKNOWN".into()
        } else {
            format!("{pipeline_status} pipeline")
        },
        reviews,
        merge: merge_word(cli::s(&v, "detailed_merge_status")).into(),
        state: state_word(&v),
        updated: cli::s(&v, "updated_at"),
        body: cli::s(&v, "description"),
    };
    let base = Detail::text(super::key(iid), label.clone(), head_lines(&head)).url(url.clone());

    let notes = cli::api_json(
        repo.provider,
        &repo.host,
        &format!("{base_path}/notes?sort=asc&order_by=created_at&per_page=100"),
    )
    .and_then(cli::array)
    .unwrap_or_default();
    let conversation = conversation(
        notes
            .iter()
            .filter(|n| !cli::boolean(n, "system"))
            .enumerate()
            .map(|(i, n)| {
                comment_row(
                    i,
                    cli::ps(n, &["author", "username"]),
                    cli::s(n, "created_at"),
                    cli::s(n, "body"),
                )
            })
            .collect(),
    );

    let mut check_rows = Vec::new();
    if let Some(id) = cli::num(pipeline, "id") {
        let status = pipeline_status.clone();
        check_rows.push(
            Row::new(
                format!("pipeline:{id}"),
                format!("pipeline #{id}"),
                vec![
                    Cell::fixed(status.clone(), 10, state_tone(&status)),
                    Cell::flex(format!("Pipeline #{id} · {}", cli::s(pipeline, "ref"))),
                ],
            )
            .url(cli::opt(pipeline, "web_url"))
            .open(Open::Jump(Jump::Run(id.to_string()))),
        );
    }
    let checks = Detail::list(
        "checks",
        "Checks",
        vec![TextLine::tone(
            if check_rows.is_empty() {
                "No head pipeline reported."
            } else {
                "Enter opens the pipeline."
            },
            Tone::Muted,
        )],
        check_rows,
    );

    let diff_repo = repo.clone();
    let diff_label = label.clone();
    let diff_url = url.clone().map(|u| format!("{u}/diffs"));
    let diff_loader = Arc::new(move || load_diff(&diff_repo, iid, &diff_label, diff_url.clone()));

    Ok(base
        .clone()
        .section("Summary", Open::Child(Box::new(base)))
        .section("Conversation", Open::Child(Box::new(conversation)))
        .section("Diff files", Open::Load(diff_loader))
        .section("Checks", Open::Child(Box::new(checks)))
        .section(
            "Review threads",
            Open::Load(super::threads::section(repo, iid)),
        ))
}

fn load_diff(
    repo: &RepoRef,
    iid: u64,
    label: &str,
    web: Option<String>,
) -> Result<Detail, CliError> {
    let base = format!("projects/{}/merge_requests/{iid}", repo.gl_id());
    // `diffs` exists since GitLab 15.7; older hosts only have `changes`.
    let changes = match cli::api_json(
        repo.provider,
        &repo.host,
        &format!("{base}/diffs?per_page=100"),
    ) {
        Ok(value) => cli::array(value)?,
        Err(CliError::NotFound(_)) => {
            let v = cli::api_json(repo.provider, &repo.host, &format!("{base}/changes"))?;
            v.get("changes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        }
        Err(error) => return Err(error),
    };
    let files = changes.iter().map(file_diff).collect::<Vec<_>>();
    let partial = changes.len() >= 100;
    Ok(diff::files_detail(label, files, web, partial))
}

fn file_diff(change: &Value) -> diff::FileDiff {
    let path =
        cli::opt(change, "new_path").unwrap_or_else(|| cli::s(change, "old_path").to_owned());
    let text = crate::shared::text::sanitize(cli::s(change, "diff"));
    let partial = cli::boolean(change, "too_large") || cli::boolean(change, "collapsed");
    let mut lines = vec![
        format!("--- {}", cli::s(change, "old_path")),
        format!("+++ {path}"),
    ];
    lines.extend(text.lines().map(str::to_owned));
    diff::FileDiff {
        binary: text.is_empty()
            && !partial
            && !cli::boolean(change, "new_file")
            && !cli::boolean(change, "deleted_file")
            || text.starts_with("Binary files"),
        path,
        lines,
        partial,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_words() {
        assert_eq!(merge_word("mergeable"), "READY");
        assert_eq!(merge_word("ci_still_running"), "WAIT");
        assert_eq!(merge_word("something_new"), "UNKNOWN");
        assert_eq!(
            state_word(&json!({"state": "opened", "draft": true})),
            "DRAFT"
        );
    }

    #[test]
    fn me_is_resolved_for_gitlab() {
        assert_eq!(me_or("@me".into(), Some("alex")), "alex");
        assert_eq!(me_or("nina".into(), Some("alex")), "nina");
    }

    #[test]
    fn file_diffs_mark_partial() {
        let f = file_diff(
            &json!({"new_path": "a.rs", "old_path": "a.rs", "diff": "@@ -1 +1 @@\n-a\n+b\n"}),
        );
        assert!(!f.binary && !f.partial);
        let big = file_diff(
            &json!({"new_path": "b.rs", "old_path": "b.rs", "diff": "", "too_large": true}),
        );
        assert!(big.partial && !big.binary);
    }
}
