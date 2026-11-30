//! Review threads of a request: comments anchored to a file and line, with
//! their resolved state. GitHub reads `reviewThreads` (GraphQL), GitLab the
//! resolvable discussions of the merge request.
use std::sync::Arc;

use serde_json::Value;

use crate::shared::cli::{self, CliError};
use crate::shared::doc::{Cell, Detail, Loader, Open, Row, TextLine, Tone, prose};
use crate::shared::identity::{Provider, RepoRef};
use crate::shared::time;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Comment {
    pub author: String,
    pub created: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Thread {
    /// Native id: GraphQL node id (GitHub) or discussion id (GitLab).
    pub id: String,
    pub path: String,
    pub line: Option<u64>,
    pub resolved: bool,
    /// The code the thread points at has changed since.
    pub outdated: bool,
    /// Diff context the reviewer saw (GitHub only).
    pub hunk: String,
    pub url: Option<String>,
    pub comments: Vec<Comment>,
}

impl Thread {
    pub fn location(&self) -> String {
        match self.line {
            Some(line) => format!("{}:{line}", self.path),
            None if self.path.is_empty() => "(no file)".into(),
            None => self.path.clone(),
        }
    }

    pub fn state(&self) -> &'static str {
        match (self.resolved, self.outdated) {
            (true, _) => "RESOLVED",
            (false, true) => "OUTDATED",
            (false, false) => "OPEN",
        }
    }

    /// First line of the first comment, for lists and pickers.
    pub fn headline(&self) -> String {
        self.comments
            .first()
            .and_then(|c| c.body.lines().find(|l| !l.trim().is_empty()))
            .unwrap_or("(empty)")
            .trim()
            .to_owned()
    }
}

const GH_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$cursor:String){\
repository(owner:$owner,name:$name){pullRequest(number:$number){\
reviewThreads(first:100,after:$cursor){pageInfo{hasNextPage endCursor}\
nodes{id isResolved isOutdated path line originalLine \
comments(first:100){nodes{author{login} body createdAt diffHunk url}}}}}}}";

/// Most pages read for one request; a larger review is cut with a note.
const MAX_PAGES: usize = 10;

pub fn load(repo: &RepoRef, number: u64) -> Result<Vec<Thread>, CliError> {
    match repo.provider {
        Provider::GitHub => github(repo, number),
        Provider::GitLab => gitlab(repo, number),
    }
}

fn github(repo: &RepoRef, number: u64) -> Result<Vec<Thread>, CliError> {
    let (owner, name) = repo
        .path
        .split_once('/')
        .ok_or_else(|| CliError::Other(format!("{} is not owner/name", repo.path)))?;
    let mut threads = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let query = format!("query={GH_QUERY}");
        let owner = format!("owner={owner}");
        let name = format!("name={name}");
        let number = format!("number={number}");
        let mut args = vec![
            "api",
            "graphql",
            "--hostname",
            &repo.host,
            "-f",
            &query,
            "-f",
            &owner,
            "-f",
            &name,
            "-F",
            &number,
        ];
        let after = cursor.as_ref().map(|c| format!("cursor={c}"));
        if let Some(after) = &after {
            args.extend(["-f", after]);
        }
        let v = cli::parse_json(&cli::run("gh", &args, &repo.host)?)?;
        let page = cli::path(&v, &["data", "repository", "pullRequest", "reviewThreads"]);
        for node in page
            .get("nodes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let comments: Vec<&Value> = cli::path(node, &["comments", "nodes"])
                .as_array()
                .map(|c| c.iter().collect())
                .unwrap_or_default();
            let first = comments.first().copied();
            threads.push(Thread {
                id: cli::s(node, "id").to_owned(),
                path: cli::s(node, "path").to_owned(),
                line: cli::num(node, "line").or_else(|| cli::num(node, "originalLine")),
                resolved: cli::boolean(node, "isResolved"),
                outdated: cli::boolean(node, "isOutdated"),
                hunk: first.map_or("", |c| cli::s(c, "diffHunk")).to_owned(),
                url: first.and_then(|c| cli::opt(c, "url")),
                comments: comments
                    .iter()
                    .map(|c| Comment {
                        author: cli::ps(c, &["author", "login"]).to_owned(),
                        created: cli::s(c, "createdAt").to_owned(),
                        body: cli::s(c, "body").to_owned(),
                    })
                    .collect(),
            });
        }
        let info = cli::path(page, &["pageInfo"]);
        if !cli::boolean(info, "hasNextPage") {
            break;
        }
        cursor = cli::opt(info, "endCursor");
    }
    Ok(threads)
}

fn gitlab(repo: &RepoRef, number: u64) -> Result<Vec<Thread>, CliError> {
    let mut threads = Vec::new();
    for page in 1..=MAX_PAGES {
        let path = cli::with_query(
            &format!(
                "projects/{}/merge_requests/{number}/discussions",
                repo.gl_id()
            ),
            &[("per_page", "100".into()), ("page", page.to_string())],
        );
        let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
        let count = items.len();
        threads.extend(items.iter().filter_map(|d| gitlab_thread(repo, number, d)));
        if count < 100 {
            break;
        }
    }
    Ok(threads)
}

fn gitlab_thread(repo: &RepoRef, number: u64, discussion: &Value) -> Option<Thread> {
    let notes: Vec<&Value> = discussion
        .get("notes")
        .and_then(Value::as_array)?
        .iter()
        .filter(|n| !cli::boolean(n, "system"))
        .collect();
    let first = *notes.first()?;
    // Only resolvable discussions are review threads; plain notes are Conversation.
    if !cli::boolean(first, "resolvable") {
        return None;
    }
    let position = cli::path(first, &["position"]);
    let new_path = cli::s(position, "new_path");
    let path = if new_path.is_empty() {
        cli::s(position, "old_path")
    } else {
        new_path
    };
    let id = cli::s(discussion, "id").to_owned();
    Some(Thread {
        url: Some(format!(
            "{}/-/merge_requests/{number}#note_{}",
            repo.web_url(),
            cli::num(first, "id").unwrap_or(0)
        )),
        id,
        path: path.to_owned(),
        line: cli::num(position, "new_line").or_else(|| cli::num(position, "old_line")),
        resolved: notes
            .iter()
            .filter(|n| cli::boolean(n, "resolvable"))
            .all(|n| cli::boolean(n, "resolved")),
        // GitLab marks a thread on changed code by leaving its position's
        // line out of the latest diff; that is not in this payload.
        outdated: false,
        hunk: String::new(),
        comments: notes
            .iter()
            .map(|n| Comment {
                author: cli::ps(n, &["author", "username"]).to_owned(),
                created: cli::s(n, "created_at").to_owned(),
                body: cli::s(n, "body").to_owned(),
            })
            .collect(),
    })
}

/// Full text of one thread: location, diff context and every comment.
pub fn thread_lines(thread: &Thread) -> Vec<TextLine> {
    let mut lines = vec![
        TextLine::tone(thread.location(), Tone::Heading),
        TextLine::tone(
            thread.state(),
            crate::shared::doc::state_tone(thread.state()),
        ),
        TextLine::blank(),
    ];
    if !thread.hunk.is_empty() {
        for line in thread.hunk.lines() {
            let tone = match line.chars().next() {
                Some('+') => Tone::Added,
                Some('-') => Tone::Removed,
                _ => Tone::Muted,
            };
            lines.push(TextLine::tone(line, tone));
        }
        lines.push(TextLine::blank());
    }
    for comment in &thread.comments {
        lines.push(TextLine::tone(
            format!("{} · {}", comment.author, time::stamp(&comment.created)),
            Tone::Accent,
        ));
        lines.extend(prose(&comment.body, Tone::Normal));
        lines.push(TextLine::blank());
    }
    lines
}

/// `Details: Review threads`: open threads first, Enter opens the text.
pub fn section(repo: &RepoRef, number: u64) -> Loader {
    let repo = repo.clone();
    Arc::new(move || {
        let mut threads = load(&repo, number)?;
        threads.sort_by_key(|t| t.resolved);
        let open = threads.iter().filter(|t| !t.resolved).count();
        let rows: Vec<Row> = threads
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let state = t.state();
                Row::new(
                    format!("thread:{i}"),
                    format!("thread {}", t.location()),
                    vec![
                        Cell::fixed(state, 9, crate::shared::doc::state_tone(state)),
                        Cell::fixed(t.location(), 28, Tone::Accent),
                        Cell::fixed(
                            t.comments.first().map_or("", |c| c.author.as_str()),
                            12,
                            Tone::Muted,
                        )
                        .optional(2),
                        Cell::flex(t.headline()),
                        Cell::fixed(t.comments.len().to_string(), 3, Tone::Muted).optional(1),
                    ],
                )
                .url(t.url.clone())
                .open(Open::Child(Box::new(Detail::text(
                    format!("thread:{i}"),
                    format!("Thread {}", t.location()),
                    thread_lines(t),
                ))))
            })
            .collect();
        let header = vec![TextLine::tone(
            if rows.is_empty() {
                "No review threads.".to_owned()
            } else {
                format!(
                    "{open} unresolved of {} · Enter opens the thread · Space Space → Prepare agent task",
                    rows.len()
                )
            },
            Tone::Muted,
        )];
        Ok(Detail::list("threads", "Review threads", header, rows))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gitlab_keeps_only_resolvable_discussions() {
        let repo = RepoRef::new(Provider::GitLab, "gitlab.com", "team/app");
        let review = json!({
            "id": "abc",
            "notes": [
                {"id": 7, "system": false, "resolvable": true, "resolved": false,
                 "author": {"username": "rev"}, "created_at": "", "body": "Rename this",
                 "position": {"new_path": "src/a.rs", "new_line": 12}},
                {"id": 8, "system": false, "resolvable": true, "resolved": true,
                 "author": {"username": "me"}, "created_at": "", "body": "ok"}
            ]
        });
        let plain = json!({"id": "x", "notes": [{"id": 1, "resolvable": false, "body": "hi"}]});
        let thread = gitlab_thread(&repo, 3, &review).unwrap();
        assert_eq!(thread.location(), "src/a.rs:12");
        assert!(!thread.resolved);
        assert_eq!(thread.headline(), "Rename this");
        assert_eq!(thread.comments.len(), 2);
        assert!(gitlab_thread(&repo, 3, &plain).is_none());
    }
}
