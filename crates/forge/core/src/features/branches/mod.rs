//! Branches slice: remote branches of the active repository with their last
//! commit. GitLab returns the commit with the list; GitHub loads it per branch.
use std::sync::Arc;

use serde_json::Value;

use crate::shared::cli::{self, CliError};
use crate::shared::doc::{Cell, Detail, Loader, Open, Page, Row, TextLine, Tone, prose};
use crate::shared::form::{Field, Filters};
use crate::shared::identity::{Provider, RepoRef, encode};
use crate::shared::time;

pub const PAGE: usize = 30;

pub fn filters(provider: Provider) -> Filters {
    let query = Field::text("query", "Name contains");
    Filters::new(vec![match provider {
        Provider::GitLab => query,
        Provider::GitHub => {
            query.unsupported("GitHub lists branches without a search; use / on loaded rows")
        }
    }])
}

pub fn key(name: &str) -> String {
    format!("branch:{name}")
}

fn tree_url(repo: &RepoRef, name: &str) -> String {
    let separator = match repo.provider {
        Provider::GitHub => "/tree/",
        Provider::GitLab => "/-/tree/",
    };
    format!("{}{separator}{name}", repo.web_url())
}

pub fn load_page(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    match repo.provider {
        Provider::GitHub => {
            // The default branch is not part of the branch list.
            let info = cli::api_json(repo.provider, &repo.host, &format!("repos/{}", repo.path))?;
            let default = cli::s(&info, "default_branch").to_owned();
            let path = cli::with_query(
                &format!("repos/{}/branches", repo.path),
                &[("per_page", PAGE.to_string()), ("page", page.to_string())],
            );
            let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
            let more = items.len() >= PAGE;
            let rows = items
                .iter()
                .map(|item| {
                    let name = cli::s(item, "name");
                    github_row(repo, item, name == default)
                })
                .collect();
            Ok(Page { rows, more })
        }
        Provider::GitLab => {
            let path = cli::with_query(
                &format!("projects/{}/repository/branches", repo.gl_id()),
                &[
                    ("per_page", PAGE.to_string()),
                    ("page", page.to_string()),
                    ("sort", "updated_desc".into()),
                    ("search", filters.get("query")),
                ],
            );
            let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
            let more = items.len() >= PAGE;
            let rows = items.iter().map(|item| gitlab_row(repo, item)).collect();
            Ok(Page { rows, more })
        }
    }
}

fn marks(default: bool, protected: bool, merged: bool) -> String {
    [
        (default, "DEFAULT"),
        (protected, "PROTECTED"),
        (merged, "MERGED"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, word)| *word)
    .collect::<Vec<_>>()
    .join(" ")
}

fn short(sha: &str) -> String {
    sha.chars().take(8).collect()
}

fn github_row(repo: &RepoRef, item: &Value, default: bool) -> Row {
    let name = cli::s(item, "name").to_owned();
    let sha = cli::ps(item, &["commit", "sha"]).to_owned();
    let protected = cli::boolean(item, "protected");
    Row::new(
        key(&name),
        format!("branch {name}"),
        vec![
            Cell::middle(name.clone()),
            Cell::fixed(marks(default, protected, false), 17, Tone::Accent).optional(2),
            Cell::fixed(short(&sha), 8, Tone::Muted).optional(1),
        ],
    )
    .url(Some(tree_url(repo, &name)))
    .copy("branch name", name.clone())
    .copy("commit SHA", sha)
    .open(Open::Load(github_detail(repo, &name, default)))
}

fn gitlab_row(repo: &RepoRef, item: &Value) -> Row {
    let name = cli::s(item, "name").to_owned();
    let commit = cli::path(item, &["commit"]);
    let sha = cli::s(commit, "id").to_owned();
    let date = cli::s(commit, "committed_date").to_owned();
    let flags = marks(
        cli::boolean(item, "default"),
        cli::boolean(item, "protected"),
        cli::boolean(item, "merged"),
    );
    let detail = text(
        &name,
        Head {
            flags: flags.clone(),
            sha: sha.clone(),
            author: cli::s(commit, "author_name").into(),
            date: date.clone(),
            message: cli::s(commit, "message").into(),
        },
    )
    .url(cli::opt(item, "web_url"));
    Row::new(
        key(&name),
        format!("branch {name}"),
        vec![
            Cell::middle(name.clone()),
            Cell::fixed(flags, 17, Tone::Accent).optional(2),
            Cell::fixed(cli::s(commit, "title"), 30, Tone::Muted).optional(3),
            Cell::fixed(time::ago(&date), 5, Tone::Muted).optional(1),
        ],
    )
    .url(cli::opt(item, "web_url").or_else(|| Some(tree_url(repo, &name))))
    .copy("branch name", name.clone())
    .copy("commit SHA", sha)
    .open(Open::Child(Box::new(detail)))
}

struct Head {
    flags: String,
    sha: String,
    author: String,
    date: String,
    message: String,
}

fn text(name: &str, head: Head) -> Detail {
    let mut lines = vec![TextLine::tone(name.to_owned(), Tone::Heading)];
    if !head.flags.is_empty() {
        lines.push(TextLine::tone(head.flags, Tone::Accent));
    }
    lines.push(TextLine::blank());
    lines.push(TextLine::new(format!("Last commit: {}", head.sha)));
    lines.push(TextLine::tone(
        format!("by {} · {}", head.author, time::stamp(&head.date)),
        Tone::Muted,
    ));
    lines.push(TextLine::blank());
    lines.extend(prose(&head.message, Tone::Normal));
    Detail::text(key(name), format!("branch {name}"), lines)
        .copy("branch name", name.to_owned())
        .copy("commit SHA", head.sha)
}

fn github_detail(repo: &RepoRef, name: &str, default: bool) -> Loader {
    let repo = repo.clone();
    let name = name.to_owned();
    Arc::new(move || {
        let v = cli::api_json(
            repo.provider,
            &repo.host,
            &format!("repos/{}/branches/{}", repo.path, encode(&name)),
        )?;
        let commit = cli::path(&v, &["commit"]);
        let head = Head {
            flags: marks(default, cli::boolean(&v, "protected"), false),
            sha: cli::s(commit, "sha").into(),
            author: cli::ps(commit, &["commit", "author", "name"]).into(),
            date: cli::ps(commit, &["commit", "author", "date"]).into(),
            message: cli::ps(commit, &["commit", "message"]).into(),
        };
        Ok(text(&name, head).url(Some(tree_url(&repo, &name))))
    })
}
