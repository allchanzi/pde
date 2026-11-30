//! Repositories slice: list a host's repositories and show a repository summary.
mod write;

pub use write::{CREATE, object_actions, view_actions};

use std::sync::Arc;

use serde_json::Value;

use serde::Serialize;

use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Loader, Row, RowData, TextLine, Tone, prose};
use crate::shared::form::{Field, Filters};
use crate::shared::identity::{HostRef, Provider, RepoRef};
use crate::shared::time;

pub const PAGE: usize = 30;

pub fn filters() -> Filters {
    Filters::new(vec![
        Field::choice(
            "visibility",
            "Visibility",
            &["All", "Public", "Private", "Internal"],
        ),
        Field::choice("archived", "Archived", &["Exclude", "Include", "Only"]),
        Field::text("name", "Name"),
    ])
}

/// One repository as listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub repo: RepoRef,
    pub visibility: String,
    pub archived: bool,
    pub url: String,
}

/// Page `page` (1-based) of repositories on `host` visible to the CLI account.
pub fn load_page(
    host: &HostRef,
    filters: &Filters,
    page: usize,
) -> Result<(Vec<Listed>, bool), CliError> {
    let visibility = filters.get("visibility").to_lowercase();
    let archived = filters.get("archived");
    let name = filters.get("name");
    let (items, raw_len) = match host.provider {
        Provider::GitHub => {
            let gh_visibility = match visibility.as_str() {
                "public" | "private" => visibility.clone(),
                _ => "all".into(),
            };
            let path = cli::with_query(
                "user/repos",
                &[
                    ("per_page", PAGE.to_string()),
                    ("page", page.to_string()),
                    ("sort", "updated".into()),
                    (
                        "affiliation",
                        "owner,collaborator,organization_member".into(),
                    ),
                    ("visibility", gh_visibility),
                ],
            );
            let items = cli::array(cli::api_json(host.provider, &host.host, &path)?)?;
            let len = items.len();
            (
                items
                    .iter()
                    .map(|v| parse_github(&host.host, v))
                    .collect::<Vec<_>>(),
                len,
            )
        }
        Provider::GitLab => {
            let path = cli::with_query(
                "projects",
                &[
                    ("membership", "true".into()),
                    ("per_page", PAGE.to_string()),
                    ("page", page.to_string()),
                    ("order_by", "last_activity_at".into()),
                    (
                        "visibility",
                        if visibility == "all" {
                            String::new()
                        } else {
                            visibility.clone()
                        },
                    ),
                    (
                        "archived",
                        match archived.as_str() {
                            "Exclude" => "false".into(),
                            "Only" => "true".into(),
                            _ => String::new(),
                        },
                    ),
                    ("search", name.clone()),
                ],
            );
            let items = cli::array(cli::api_json(host.provider, &host.host, &path)?)?;
            let len = items.len();
            (
                items
                    .iter()
                    .map(|v| parse_gitlab(&host.host, v))
                    .collect::<Vec<_>>(),
                len,
            )
        }
    };
    let kept = items
        .into_iter()
        .filter(|item| match archived.as_str() {
            "Exclude" => !item.archived,
            "Only" => item.archived,
            _ => true,
        })
        .filter(|item| visibility == "all" || item.visibility.eq_ignore_ascii_case(&visibility))
        .filter(|item| {
            name.is_empty() || crate::shared::text::smart_contains(&item.repo.path, &name)
        })
        .collect();
    Ok((kept, raw_len >= PAGE))
}

fn parse_github(host: &str, value: &Value) -> Listed {
    Listed {
        repo: RepoRef::new(Provider::GitHub, host, cli::s(value, "full_name")),
        visibility: cli::opt(value, "visibility").unwrap_or_else(|| {
            if cli::boolean(value, "private") {
                "private".into()
            } else {
                "public".into()
            }
        }),
        archived: cli::boolean(value, "archived"),
        url: cli::s(value, "html_url").to_owned(),
    }
}

fn parse_gitlab(host: &str, value: &Value) -> Listed {
    Listed {
        repo: RepoRef::new(Provider::GitLab, host, cli::s(value, "path_with_namespace")),
        visibility: cli::s(value, "visibility").to_owned(),
        archived: cli::boolean(value, "archived"),
        url: cli::s(value, "web_url").to_owned(),
    }
}

/// Key of a repository row; stable across hosts and scopes.
pub fn key(repo: &RepoRef) -> String {
    format!("repo:{}", repo.full())
}

/// A row of `[2]`; `prefix` names the remote in the checkout picker.
pub fn row(listed: &Listed, prefix: Option<&str>, local: Option<&str>) -> Row {
    let state = if listed.archived {
        "ARCHIVED".to_owned()
    } else {
        listed.visibility.to_uppercase()
    };
    let name = match prefix {
        Some(remote) => format!("{remote}: {}", listed.repo.path),
        None => listed.repo.path.clone(),
    };
    let mut cells = vec![
        Cell::fixed(" ", 1, Tone::Accent),
        Cell::fixed(listed.repo.provider.short(), 2, Tone::Accent),
        Cell::middle(name),
        Cell::fixed(state.clone(), 8, state_tone(&state)),
    ];
    if let Some(local) = local {
        cells.push(Cell::fixed(local, 20, Tone::Muted).optional(1));
    }
    let url = if listed.url.is_empty() {
        listed.repo.web_url()
    } else {
        listed.url.clone()
    };
    Row::new(key(&listed.repo), listed.repo.full(), cells)
        .url(Some(url))
        .data(RowData::Repo(listed.repo.clone()))
}

/// Row of a repository known only locally (pinned, recent, checkout remote).
pub fn local_row(repo: &RepoRef, prefix: Option<&str>, local: Option<&str>) -> Row {
    let listed = Listed {
        repo: repo.clone(),
        visibility: "—".into(),
        archived: false,
        url: repo.web_url(),
    };
    let mut row = row(&listed, prefix, local);
    // Visibility is not known without asking the host; leave the column out.
    row.cells.remove(3);
    row
}

/// Repository summary: description, URL, visibility, default branch,
/// permissions and local paths.
pub fn summary(repo: RepoRef, local_paths: Vec<String>) -> Loader {
    Arc::new(move || {
        let (lines, url) = match repo.provider {
            Provider::GitHub => {
                let v = cli::api_json(repo.provider, &repo.host, &format!("repos/{}", repo.path))?;
                let perms = cli::path(&v, &["permissions"]);
                let level = if cli::boolean(perms, "admin") {
                    "admin"
                } else if cli::boolean(perms, "maintain") {
                    "maintain"
                } else if cli::boolean(perms, "push") {
                    "write"
                } else if cli::boolean(perms, "pull") {
                    "read"
                } else {
                    "UNKNOWN"
                };
                (
                    summary_lines(
                        &repo,
                        cli::s(&v, "description"),
                        cli::s(&v, "html_url"),
                        cli::s(&v, "visibility"),
                        cli::boolean(&v, "archived"),
                        cli::s(&v, "default_branch"),
                        level,
                        cli::s(&v, "homepage"),
                        cli::s(&v, "pushed_at"),
                        &local_paths,
                    ),
                    cli::opt(&v, "html_url"),
                )
            }
            Provider::GitLab => {
                let v = cli::api_json(
                    repo.provider,
                    &repo.host,
                    &format!("projects/{}", repo.gl_id()),
                )?;
                let access = [
                    cli::path(&v, &["permissions", "project_access", "access_level"]).as_u64(),
                    cli::path(&v, &["permissions", "group_access", "access_level"]).as_u64(),
                ]
                .into_iter()
                .flatten()
                .max();
                let level = match access {
                    Some(50) => "owner",
                    Some(40) => "maintainer",
                    Some(30) => "developer",
                    Some(20) => "reporter",
                    Some(10) => "guest",
                    _ => "UNKNOWN",
                };
                (
                    summary_lines(
                        &repo,
                        cli::s(&v, "description"),
                        cli::s(&v, "web_url"),
                        cli::s(&v, "visibility"),
                        cli::boolean(&v, "archived"),
                        cli::s(&v, "default_branch"),
                        level,
                        "",
                        cli::s(&v, "last_activity_at"),
                        &local_paths,
                    ),
                    cli::opt(&v, "web_url"),
                )
            }
        };
        Ok(Detail::text(
            format!("summary:{}", repo.full()),
            "Repository summary",
            lines,
        )
        .url(url.or_else(|| Some(repo.web_url()))))
    })
}

#[allow(clippy::too_many_arguments)]
fn summary_lines(
    repo: &RepoRef,
    description: &str,
    url: &str,
    visibility: &str,
    archived: bool,
    default_branch: &str,
    access: &str,
    website: &str,
    activity: &str,
    local_paths: &[String],
) -> Vec<TextLine> {
    let or_unknown = |v: &str| {
        if v.is_empty() {
            "UNKNOWN".to_owned()
        } else {
            v.to_owned()
        }
    };
    let mut lines = vec![
        TextLine::tone(repo.full(), Tone::Heading),
        TextLine::new(format!("{} · {}", repo.provider.name(), or_unknown(url))),
        TextLine::blank(),
        TextLine::new("Visibility: ").push(
            if visibility.is_empty() {
                "UNKNOWN".to_uppercase()
            } else {
                visibility.to_uppercase()
            },
            Tone::Accent,
        ),
        TextLine::new("Archived: ").push(if archived { "YES" } else { "NO" }, Tone::Accent),
        TextLine::new(format!("Default branch: {}", or_unknown(default_branch))),
        TextLine::new(format!("Your access: {access}")),
        TextLine::new(format!("Last activity: {}", time::stamp(activity))),
    ];
    if !website.is_empty() {
        lines.push(TextLine::new(format!("Website: {website}")));
    }
    lines.push(TextLine::blank());
    if local_paths.is_empty() {
        lines.push(TextLine::tone("Local path: not known", Tone::Muted));
    }
    for path in local_paths {
        lines.push(TextLine::new(format!("Local path: {path}")));
    }
    lines.push(TextLine::blank());
    if description.is_empty() {
        lines.push(TextLine::tone("No description.", Tone::Muted));
    } else {
        lines.extend(prose(description, Tone::Normal));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_both_providers() {
        let gh = parse_github(
            "github.com",
            &json!({"full_name": "team/payments", "visibility": "private", "archived": false, "html_url": "https://github.com/team/payments"}),
        );
        assert_eq!(gh.repo.full(), "github.com/team/payments");
        assert_eq!(gh.visibility, "private");
        let gl = parse_gitlab(
            "gitlab.example.com",
            &json!({"path_with_namespace": "platform/sub/payments", "visibility": "internal", "archived": true, "web_url": "u"}),
        );
        assert_eq!(gl.repo.path, "platform/sub/payments");
        let row = row(&gl, None, None);
        assert_eq!(row.cells[3].text, "ARCHIVED");
        assert_eq!(row.key, "repo:gitlab.example.com/platform/sub/payments");
    }
}
