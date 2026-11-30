//! Requests slice: GitHub pull requests and GitLab merge requests, with their
//! conversation, checks and read-only diff. Native names and IDs are kept.
mod agent;
mod diff;
mod github;
mod gitlab;
mod threads;
mod workflow;
mod write;
pub use workflow::cli as workflow_cli;

pub use write::{create_name, view_actions};

use std::sync::Arc;

use crate::shared::cli::CliError;
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Loader, Open, Page, Row, TextLine, Tone, prose};
use crate::shared::form::{Field, Filters};
use crate::shared::identity::{Provider, RepoRef};
use crate::shared::time;

pub const PAGE: usize = 30;

pub fn filters(provider: Provider) -> Filters {
    let mut fields = vec![
        Field::choice("state", "State", &["Open", "Closed", "Merged", "All"]).shown(),
        Field::text("author", "Author"),
        Field::text("assignee", "Assignee"),
        Field::text("reviewer", "Reviewer"),
        Field::text("label", "Labels"),
        Field::text("query", "Query"),
    ];
    if provider == Provider::GitLab {
        // GitHub search syntax is never sent to GitLab; this is GitLab's own search.
        fields[5] = Field::text("query", "Search title/description");
    }
    Filters::new(fields)
}

/// Page `page` of requests; `me` replaces `@me` where the provider needs a name.
pub fn load_page(
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
) -> Result<Page, CliError> {
    match repo.provider {
        Provider::GitHub => github::list(repo, filters, page),
        Provider::GitLab => gitlab::list(repo, filters, page, me),
    }
}

/// Loader of the full detail of request `number`.
pub fn detail(repo: &RepoRef, number: u64) -> Loader {
    let repo = repo.clone();
    Arc::new(move || {
        match repo.provider {
            Provider::GitHub => github::detail(&repo, number),
            Provider::GitLab => gitlab::detail(&repo, number),
        }
        .map(|d| d.actions(write::object_actions(&repo, number)))
    })
}

pub fn key(number: u64) -> String {
    format!("request:{number}")
}

/// A list row shared by both providers.
struct Listed<'a> {
    number: u64,
    title: &'a str,
    state: String,
    checks: String,
    author: &'a str,
    updated: &'a str,
    url: Option<String>,
}

fn row(repo: &RepoRef, item: Listed<'_>) -> Row {
    let id = match repo.provider {
        Provider::GitHub => format!("#{}", item.number),
        Provider::GitLab => format!("!{}", item.number),
    };
    Row::new(
        key(item.number),
        repo.provider.request_label(item.number),
        vec![
            Cell::fixed(id, 7, Tone::Accent),
            Cell::flex(item.title),
            Cell::fixed(item.state.clone(), 9, state_tone(&item.state)),
            Cell::fixed(item.checks.clone(), 8, state_tone(&item.checks)).optional(3),
            Cell::fixed(item.author, 12, Tone::Muted).optional(2),
            Cell::fixed(time::ago(item.updated), 5, Tone::Muted).optional(1),
        ],
    )
    .url(item.url)
    .actions(write::object_actions(repo, item.number))
    .open(Open::Load(detail(repo, item.number)))
}

/// Header block of a request detail.
struct Head<'a> {
    title: &'a str,
    author: &'a str,
    source: &'a str,
    target: &'a str,
    sha: &'a str,
    checks: String,
    reviews: String,
    merge: String,
    state: String,
    updated: &'a str,
    body: &'a str,
}

fn head_lines(head: &Head<'_>) -> Vec<TextLine> {
    let sha: String = head.sha.chars().take(7).collect();
    let mut lines = vec![
        TextLine::tone(head.title, Tone::Heading),
        TextLine::new(format!(
            "{} · {} -> {} · head {}",
            head.author,
            head.source,
            head.target,
            if sha.is_empty() {
                "UNKNOWN".into()
            } else {
                sha
            }
        )),
        TextLine::blank(),
        TextLine::new("State: ")
            .push(head.state.clone(), state_tone(&head.state))
            .push("    Checks: ", Tone::Normal)
            .push(
                head.checks.clone(),
                state_tone(head.checks.split(' ').next().unwrap_or("")),
            ),
        TextLine::new(format!("Reviews: {}", head.reviews)),
        TextLine::new("Merge status: ")
            .push(head.merge.clone(), state_tone(&head.merge))
            .push(
                format!("    Updated: {}", time::stamp(head.updated)),
                Tone::Muted,
            ),
        TextLine::blank(),
    ];
    if head.body.trim().is_empty() {
        lines.push(TextLine::tone("No description.", Tone::Muted));
    } else {
        lines.extend(prose(head.body, Tone::Normal));
    }
    lines.push(TextLine::blank());
    lines.push(TextLine::tone(
        "[d]iff · Space Space → Details: Conversation / Review threads / Checks · [o]pen web",
        Tone::Muted,
    ));
    lines
}

/// One comment of the conversation as a row that opens its full text.
fn comment_row(index: usize, author: &str, created: &str, body: &str) -> Row {
    let first = body
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("(empty)");
    let mut lines = vec![
        TextLine::tone(
            format!("{author} · {}", time::stamp(created)),
            Tone::Heading,
        ),
        TextLine::blank(),
    ];
    lines.extend(prose(body, Tone::Normal));
    Row::new(
        format!("comment:{index}"),
        format!("comment by {author}"),
        vec![
            Cell::fixed(author, 14, Tone::Accent),
            Cell::fixed(time::ago(created), 5, Tone::Muted),
            Cell::flex(first),
        ],
    )
    .open(Open::Child(Box::new(Detail::text(
        format!("comment:{index}"),
        format!("Comment by {author}"),
        lines,
    ))))
}

fn conversation(rows: Vec<Row>) -> Detail {
    let header = if rows.is_empty() {
        vec![TextLine::tone("No comments yet.", Tone::Muted)]
    } else {
        vec![TextLine::tone(
            format!("{} comments · Enter opens the text", rows.len()),
            Tone::Muted,
        )]
    };
    Detail::list("conversation", "Conversation", header, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_use_native_labels() {
        let gh = RepoRef::new(Provider::GitHub, "github.com", "team/payments");
        let row = row(
            &gh,
            Listed {
                number: 42,
                title: "Retry failed payments",
                state: "REVIEW".into(),
                checks: "PASS".into(),
                author: "alex",
                updated: "",
                url: None,
            },
        );
        assert_eq!(row.label, "PR #42");
        assert_eq!(row.cells[0].text, "#42");
        let gl = RepoRef::new(Provider::GitLab, "gitlab.com", "platform/payments");
        assert_eq!(gl.provider.request_label(42), "MR !42");
    }
}
