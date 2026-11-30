//! Machine-readable review context and inline comments for external tools.
use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{threads, write};
use crate::shared::{
    cli::{self, CliError},
    identity::{Provider, RepoRef, parse_remote},
};

#[derive(Debug, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    pub old: Option<u64>,
    pub new: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct File {
    pub path: String,
    pub old_path: String,
    pub partial: bool,
    pub lines: Vec<Line>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: String,
    pub repository: RepoRef,
    pub number: u64,
    pub title: String,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub base_sha: String,
    pub start_sha: String,
    pub files: Vec<File>,
    pub threads: Vec<threads::Thread>,
}

fn error(message: impl Into<String>) -> CliError {
    CliError::Other(message.into())
}

fn lines(patch: &str) -> Vec<Line> {
    let (mut old, mut new) = (0, 0);
    let mut in_hunk = false;
    patch
        .lines()
        .map(|text| {
            if text.starts_with("@@ ") {
                let mut parts = text.split_whitespace().skip(1);
                let start = |s: &str| s.get(1..)?.split(',').next()?.parse::<u64>().ok();
                if let (Some(a), Some(b)) =
                    (parts.next().and_then(start), parts.next().and_then(start))
                {
                    (old, new) = (a, b);
                    in_hunk = true;
                } else {
                    in_hunk = false;
                }
                return Line {
                    text: text.into(),
                    old: None,
                    new: None,
                };
            }
            let (left, right) = if in_hunk {
                match text.as_bytes().first() {
                    Some(b'+') => {
                        let n = new;
                        new += 1;
                        (None, Some(n))
                    }
                    Some(b'-') => {
                        let n = old;
                        old += 1;
                        (Some(n), None)
                    }
                    Some(b' ') => {
                        let pair = (Some(old), Some(new));
                        old += 1;
                        new += 1;
                        pair
                    }
                    _ => (None, None),
                }
            } else {
                (None, None)
            };
            Line {
                text: text.into(),
                old: left,
                new: right,
            }
        })
        .collect()
}

fn paged(repo: &RepoRef, endpoint: &str) -> Result<Vec<Value>, CliError> {
    let mut all = Vec::new();
    for page in 1..=100 {
        let path = format!("{endpoint}?per_page=100&page={page}");
        let items = cli::array(cli::api_json(repo.provider, &repo.host, &path)?)?;
        let done = items.len() < 100;
        all.extend(items);
        if done {
            return Ok(all);
        }
    }
    Err(error(
        "Review exceeds 10,000 files; use the provider's web review",
    ))
}

fn snapshot(repo: &RepoRef, number: u64) -> Result<Snapshot, CliError> {
    let now = write::current(repo, number)?;
    let endpoint = match repo.provider {
        Provider::GitHub => format!("repos/{}/pulls/{number}", repo.path),
        Provider::GitLab => format!("projects/{}/merge_requests/{number}", repo.gl_id()),
    };
    let detail = cli::api_json(repo.provider, &repo.host, &endpoint)?;
    let (base, start, head) = match repo.provider {
        Provider::GitHub => (
            cli::ps(&detail, &["base", "sha"]),
            "",
            cli::ps(&detail, &["head", "sha"]),
        ),
        Provider::GitLab => (
            cli::ps(&detail, &["diff_refs", "base_sha"]),
            cli::ps(&detail, &["diff_refs", "start_sha"]),
            cli::ps(&detail, &["diff_refs", "head_sha"]),
        ),
    };
    if head != now.sha || base.is_empty() {
        return Err(error(
            "Request changed or diff is not ready; refresh the review",
        ));
    }
    let endpoint = format!(
        "{endpoint}/{}",
        if repo.provider == Provider::GitHub {
            "files"
        } else {
            "diffs"
        }
    );
    let files = paged(repo, &endpoint)?
        .iter()
        .map(|file| {
            let github = repo.provider == Provider::GitHub;
            let path = cli::s(file, if github { "filename" } else { "new_path" });
            let old_path = cli::s(
                file,
                if github {
                    "previous_filename"
                } else {
                    "old_path"
                },
            );
            let patch = cli::s(file, if github { "patch" } else { "diff" });
            File {
                path: path.into(),
                old_path: if old_path.is_empty() { path } else { old_path }.into(),
                partial: patch.is_empty()
                    || cli::boolean(file, "collapsed")
                    || cli::boolean(file, "too_large")
                    || (github
                        && (cli::num(file, "additions").is_some_and(|count| {
                            count
                                != patch.lines().filter(|line| line.starts_with('+')).count() as u64
                        }) || cli::num(file, "deletions").is_some_and(|count| {
                            count
                                != patch.lines().filter(|line| line.starts_with('-')).count() as u64
                        }))),
                lines: lines(patch),
            }
        })
        .collect();
    let threads = threads::load(repo, number)?;
    if write::current(repo, number)?.sha != now.sha {
        return Err(error(
            "New commit arrived while loading; refresh the review",
        ));
    }
    Ok(Snapshot {
        format: "gtui.review/v1".into(),
        repository: repo.clone(),
        number,
        title: now.title,
        head_ref: now.head,
        base_ref: now.base,
        head_sha: now.sha,
        base_sha: base.into(),
        start_sha: start.into(),
        files,
        threads,
    })
}

fn comment_body(
    snapshot: &Snapshot,
    file: usize,
    line: usize,
    body: &str,
) -> Result<(String, Value), CliError> {
    if snapshot.format != "gtui.review/v1" || body.trim().is_empty() {
        return Err(error("Invalid review or empty comment"));
    }
    let file = snapshot
        .files
        .get(file)
        .ok_or_else(|| error("Unknown diff file"))?;
    let line = file
        .lines
        .get(line)
        .ok_or_else(|| error("Unknown diff line"))?;
    if line.new.is_none() && line.old.is_none() {
        return Err(error("Choose a changed or context line inside a diff hunk"));
    }
    let repo = &snapshot.repository;
    Ok(match repo.provider {
        Provider::GitHub => (
            format!("repos/{}/pulls/{}/comments", repo.path, snapshot.number),
            json!({
                "body": body, "commit_id": snapshot.head_sha, "path": file.path,
                "line": line.new.or(line.old), "side": if line.new.is_some() { "RIGHT" } else { "LEFT" },
            }),
        ),
        Provider::GitLab => {
            let mut position = json!({"position_type": "text", "base_sha": snapshot.base_sha,
                "start_sha": snapshot.start_sha, "head_sha": snapshot.head_sha,
                "old_path": file.old_path, "new_path": file.path});
            if let Some(n) = line.old {
                position["old_line"] = n.into();
            }
            if let Some(n) = line.new {
                position["new_line"] = n.into();
            }
            (
                format!(
                    "projects/{}/merge_requests/{}/discussions",
                    repo.gl_id(),
                    snapshot.number
                ),
                json!({"body": body, "position": position}),
            )
        }
    })
}

pub fn cli(args: &[String]) -> Result<(), CliError> {
    let mode = args
        .first()
        .ok_or_else(|| error("Missing workflow operation"))?;
    let mut values = BTreeMap::new();
    let (pairs, remainder) = args[1..].as_chunks::<2>();
    for pair in pairs {
        values.insert(pair[0].as_str(), pair[1].as_str());
    }
    if !remainder.is_empty() {
        return Err(error("Workflow options require values"));
    }
    let get = |name: &str| {
        values
            .get(name)
            .copied()
            .ok_or_else(|| error(format!("Missing {name}")))
    };
    if mode == "--workflow-snapshot" {
        let provider = match get("--provider")?.to_ascii_lowercase().as_str() {
            "github" => Provider::GitHub,
            "gitlab" => Provider::GitLab,
            _ => return Err(error("Provider must be github or gitlab")),
        };
        let (host, path) =
            parse_remote(get("--repository")?).ok_or_else(|| error("Invalid repository URL"))?;
        let repo = RepoRef::new(provider, host, &path);
        let number = get("--request")?
            .parse()
            .map_err(|_| error("Invalid request number"))?;
        let snapshot = snapshot(&repo, number)?;
        println!(
            "{}",
            serde_json::to_string(&snapshot).map_err(|e| error(e.to_string()))?
        );
    } else if mode == "--workflow-comment" {
        let read = |key: &str| {
            std::fs::read_to_string(Path::new(get(key)?)).map_err(|e| error(e.to_string()))
        };
        let snapshot: Snapshot =
            serde_json::from_str(&read("--snapshot")?).map_err(|e| error(e.to_string()))?;
        let file = get("--file")?
            .parse()
            .map_err(|_| error("Invalid file index"))?;
        let line = get("--line")?
            .parse()
            .map_err(|_| error("Invalid line index"))?;
        let body = read("--body-file")?;
        let (endpoint, body) = comment_body(&snapshot, file, line, &body)?;
        let now = write::current(&snapshot.repository, snapshot.number)?;
        if now.sha != snapshot.head_sha || now.state != "OPEN" {
            return Err(error(
                "Request changed or closed; comment kept locally. Refresh before posting",
            ));
        }
        let fresh = self::snapshot(&snapshot.repository, snapshot.number)?;
        if fresh.base_sha != snapshot.base_sha
            || fresh.start_sha != snapshot.start_sha
            || fresh.head_sha != snapshot.head_sha
        {
            return Err(error(
                "Diff revision changed; comment kept locally. Refresh before posting",
            ));
        }
        let result = cli::api_write(
            snapshot.repository.provider,
            &snapshot.repository.host,
            "POST",
            &endpoint,
            &body,
        )?;
        println!("{}", result);
    } else {
        return Err(error("Unknown workflow operation"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn review(provider: Provider) -> Snapshot {
        Snapshot {
            format: "gtui.review/v1".into(),
            repository: RepoRef::new(provider, "host", "a/b/c"),
            number: 7,
            title: "x".into(),
            head_ref: "feat".into(),
            base_ref: "main".into(),
            head_sha: "head".into(),
            base_sha: "base".into(),
            start_sha: "start".into(),
            files: vec![File {
                path: "new.rs".into(),
                old_path: "old.rs".into(),
                partial: false,
                lines: lines(
                    "@@ -4,2 +8,2 @@\n-before\n+after\n context\n\\ No newline at end of file",
                ),
            }],
            threads: vec![],
        }
    }
    #[test]
    fn anchors_deleted_added_and_context_lines_for_both_providers() {
        let gh = review(Provider::GitHub);
        assert!(comment_body(&gh, 0, 0, "x").is_err());
        assert!(comment_body(&gh, 0, 4, "x").is_err());
        assert!(comment_body(&gh, 0, 1, " ").is_err());
        let (_, body) = comment_body(&gh, 0, 1, "x").unwrap();
        assert_eq!(body["line"], 4);
        assert_eq!(body["side"], "LEFT");
        let (_, body) = comment_body(&gh, 0, 2, "x").unwrap();
        assert_eq!(body["line"], 8);
        assert_eq!(body["side"], "RIGHT");
        let gl = review(Provider::GitLab);
        let (url, body) = comment_body(&gl, 0, 3, "x").unwrap();
        assert!(url.contains("a%2Fb%2Fc"));
        assert_eq!(body["position"]["old_line"], 5);
        assert_eq!(body["position"]["new_line"], 9);
        assert_eq!(body["position"]["old_path"], "old.rs");
        let (_, body) = comment_body(&gl, 0, 2, "x").unwrap();
        assert!(body["position"].get("old_line").is_none());
    }

    #[test]
    fn rejects_unknown_snapshot_formats_before_posting() {
        let mut snapshot = review(Provider::GitHub);
        snapshot.format = "unknown.review/v1".into();
        assert!(comment_body(&snapshot, 0, 2, "Review comment").is_err());
    }
}
