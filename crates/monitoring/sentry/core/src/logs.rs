//! Sentry Logs: one page of log lines of a project, searched on the server.

use serde_json::{Map, Value};

use crate::context::org_base;
use crate::issues::Filters;
use crate::sentry::{ApiError, ApiResult, Client, Org, Project, decode};

/// Columns requested for every log line; `[3]` shows them until the whole line is loaded.
pub const FIELDS: [&str; 7] = [
    "sentry.item_id",
    "timestamp",
    "severity",
    "message",
    "trace",
    "span_id",
    "environment",
];

/// Sentry rejects a query with about 45 boolean conditions; 40 leaves room for `query`.
const KEYS_PER_QUERY: usize = 40;

/// One log line as Sentry returns it: field name to value.
pub type LogLine = Map<String, Value>;

/// Text looked up in the message and every text attribute of a line.
pub struct TextSearch {
    pub text: String,
    /// `message` first, then the project's text attribute keys, as `string_keys` returns them.
    pub keys: Vec<String>,
}

fn logs_url(org: &Org, host: &str) -> String {
    format!(
        "{}/api/0/organizations/{}/events/",
        org_base(org, host),
        org.slug
    )
}

/// `message` and the text and array attributes logs of the project used in the period.
pub fn string_keys(
    c: &Client,
    host: &str,
    org: &Org,
    project: &Project,
    period: &str,
) -> ApiResult<Vec<String>> {
    let url = format!(
        "{}/api/0/organizations/{}/trace-items/attributes/",
        org_base(org, host),
        org.slug
    );
    let mut keys = vec!["message".to_owned()];
    // Array keys come as `tags[name,array]`, which Sentry searches with the same wildcard.
    for kind in ["string", "array"] {
        let (body, _) = c.get(
            &url,
            &[
                ("itemType", "logs".into()),
                ("attributeType", kind.into()),
                ("project", project.id.clone()),
                ("statsPeriod", period.to_owned()),
            ],
        )?;
        let attrs: Vec<Value> = decode(body)?;
        keys.extend(
            attrs
                .iter()
                .filter_map(|a| a["key"].as_str())
                // Internal `sentry.*` keys are listed as text but some are numbers.
                // `project` is a reserved filter that takes no wildcard.
                .filter(|k| !k.starts_with("sentry.") && !matches!(*k, "message" | "project"))
                .map(str::to_owned),
        );
    }
    Ok(keys)
}

/// `(k1:"*text*" OR k2:"*text*" …)` for one group of keys; `*` inside quotes stays a wildcard.
pub fn any_key_contains(keys: &[String], text: &str) -> String {
    let text = text.replace('\\', "\\\\").replace('"', "\\\"");
    let terms: Vec<String> = keys.iter().map(|k| format!("{k}:\"*{text}*\"")).collect();
    format!("({})", terms.join(" OR "))
}

/// Newest first whatever `filters.sort` says, 50 per page, with the cursor of the next page.
///
/// With `text`, one query runs per group of keys and the pages are merged newest first; the
/// returned cursor then holds one cursor per group, separated by `|` (empty when done).
pub fn list(
    c: &Client,
    host: &str,
    org: &Org,
    project: &Project,
    filters: &Filters,
    text: Option<&TextSearch>,
    cursor: Option<String>,
) -> ApiResult<(Vec<LogLine>, Option<String>)> {
    let Some(search) = text.filter(|t| !t.text.trim().is_empty()) else {
        return page(c, host, org, project, filters, &filters.query, cursor);
    };
    let groups: Vec<&[String]> = search.keys.chunks(KEYS_PER_QUERY).collect();
    let cursors: Vec<Option<String>> = match &cursor {
        None => vec![None; groups.len()],
        Some(joined) => joined
            .split('|')
            .map(|c| (!c.is_empty()).then(|| c.to_owned()))
            .chain(std::iter::repeat(None))
            .take(groups.len())
            .collect(),
    };
    // Groups run in parallel: each is one request of several seconds over long periods.
    let pages: Vec<ApiResult<(Vec<LogLine>, Option<String>)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = groups
            .iter()
            .zip(cursors)
            .map(|(group, group_cursor)| {
                // A later page skips groups that had no more results.
                let done = cursor.is_some() && group_cursor.is_none();
                scope.spawn(move || {
                    if done {
                        return Ok((Vec::new(), None));
                    }
                    group_page(c, host, org, project, filters, group, search, group_cursor)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("log search thread panicked"))
            .collect()
    });
    let mut lines: Vec<LogLine> = Vec::new();
    let mut nexts = Vec::new();
    for page in pages {
        let (found, next) = page?;
        lines.extend(found);
        nexts.push(next.unwrap_or_default());
    }
    Ok((
        merge(lines),
        nexts.iter().any(|n| !n.is_empty()).then(|| nexts.join("|")),
    ))
}

/// One group's page. A key Sentry refuses to search with a wildcard (a reserved filter,
/// a number) is dropped from the group and the page asked again.
#[allow(clippy::too_many_arguments)]
fn group_page(
    c: &Client,
    host: &str,
    org: &Org,
    project: &Project,
    filters: &Filters,
    group: &[String],
    search: &TextSearch,
    cursor: Option<String>,
) -> ApiResult<(Vec<LogLine>, Option<String>)> {
    let mut keys = group.to_vec();
    loop {
        let query = format!(
            "{} {}",
            filters.query,
            any_key_contains(&keys, search.text.trim())
        );
        match page(c, host, org, project, filters, query.trim(), cursor.clone()) {
            Err(ApiError::Status(400, detail)) => {
                let before = keys.len();
                keys.retain(|k| !refused(&detail, k));
                if keys.len() == before || keys.is_empty() {
                    return Err(ApiError::Status(400, detail));
                }
            }
            other => return other,
        }
    }
}

/// Whether Sentry's error names this key: `Cannot use wildcards with project`,
/// `sentry.x: Invalid number: …`.
fn refused(detail: &str, key: &str) -> bool {
    detail.starts_with(&format!("{key}:")) || detail.ends_with(&format!(" with {key}"))
}

/// Newest first, each line once (a line can match in several groups).
fn merge(mut lines: Vec<LogLine>) -> Vec<LogLine> {
    // RFC 3339 times from Sentry share one offset, so text order is time order.
    lines.sort_by_key(|l| std::cmp::Reverse(field(l, "timestamp")));
    let mut seen = std::collections::HashSet::new();
    lines.retain(|l| seen.insert(field(l, "sentry.item_id")));
    lines
}

fn page(
    c: &Client,
    host: &str,
    org: &Org,
    project: &Project,
    filters: &Filters,
    query: &str,
    cursor: Option<String>,
) -> ApiResult<(Vec<LogLine>, Option<String>)> {
    let mut params = vec![
        ("dataset", "logs".to_owned()),
        ("project", project.id.clone()),
        ("query", query.to_owned()),
        ("statsPeriod", filters.period.clone()),
        ("sort", "-timestamp".into()),
        ("per_page", "50".into()),
    ];
    params.extend(FIELDS.iter().map(|f| ("field", f.to_string())));
    if let Some(env) = &filters.environment {
        params.push(("environment", env.clone()));
    }
    if let Some(cursor) = cursor {
        params.push(("cursor", cursor));
    }
    let (body, next) = c.get(&logs_url(org, host), &params)?;
    Ok((decode(body["data"].clone())?, next))
}

/// Pages of 100 lines a trace's log list reads at most.
const TRACE_PAGES: usize = 10;

/// Every log line of `trace` in `period`, oldest first, from every project (a trace crosses
/// services); each line also carries its `project`. The flag: cut at `TRACE_PAGES` pages.
pub fn of_trace(
    c: &Client,
    host: &str,
    org: &Org,
    trace: &str,
    period: &str,
) -> ApiResult<(Vec<LogLine>, bool)> {
    let mut lines = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..TRACE_PAGES {
        let mut params = vec![
            ("dataset", "logs".to_owned()),
            ("project", "-1".into()),
            ("query", format!("trace:{trace}")),
            ("statsPeriod", period.to_owned()),
            ("sort", "timestamp".into()),
            ("per_page", "100".into()),
        ];
        params.extend(
            FIELDS
                .iter()
                .chain(&["project"])
                .map(|f| ("field", f.to_string())),
        );
        if let Some(cursor) = cursor.take() {
            params.push(("cursor", cursor));
        }
        let (body, next) = c.get(&logs_url(org, host), &params)?;
        lines.extend(decode::<Vec<LogLine>>(body["data"].clone())?);
        match next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    // A cursor left over means pages remain.
    Ok((lines, cursor.is_some()))
}

/// Every attribute of one log line, by name, values as text.
pub fn attributes(
    c: &Client,
    host: &str,
    org: &Org,
    project: &str,
    line: &LogLine,
) -> ApiResult<Vec<(String, String)>> {
    item_attributes(
        c,
        host,
        org,
        project,
        "logs",
        &field(line, "sentry.item_id"),
        &field(line, "trace"),
    )
}

/// Every attribute of one trace item (`logs`, `spans`), by name, values as text.
pub fn item_attributes(
    c: &Client,
    host: &str,
    org: &Org,
    project: &str,
    item_type: &str,
    id: &str,
    trace: &str,
) -> ApiResult<Vec<(String, String)>> {
    let url = format!(
        "{}/api/0/projects/{}/{project}/trace-items/{id}/",
        org_base(org, host),
        org.slug,
    );
    let (body, _) = c.get(
        &url,
        &[("item_type", item_type.into()), ("trace_id", trace.into())],
    )?;
    let mut attrs: Vec<(String, String)> = body["attributes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let value = match &a["value"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            (a["name"].as_str().unwrap_or_default().to_owned(), value)
        })
        .collect();
    attrs.sort();
    Ok(attrs)
}

/// A field as display text: strings bare, everything else as JSON.
pub fn field(line: &LogLine, name: &str) -> String {
    match line.get(name) {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_query_quotes_and_escapes() {
        let keys = vec!["message".to_owned(), "user.email".to_owned()];
        assert_eq!(
            any_key_contains(&keys, r#"a "b""#),
            r#"(message:"*a \"b\"*" OR user.email:"*a \"b\"*")"#
        );
    }

    #[test]
    fn reads_the_refused_key_from_sentry_errors() {
        assert!(refused("Cannot use wildcards with project", "project"));
        assert!(refused("sentry.n: Invalid number: *x*.", "sentry.n"));
        assert!(!refused("Cannot use wildcards with project", "project.id"));
    }

    #[test]
    fn merge_sorts_newest_first_without_duplicates() {
        let line = |id: &str, t: &str| -> LogLine {
            serde_json::from_value(serde_json::json!({"sentry.item_id": id, "timestamp": t}))
                .unwrap()
        };
        let merged = merge(vec![
            line("a", "2026-12-07T10:00:00+00:00"),
            line("b", "2026-12-07T12:00:00+00:00"),
            line("a", "2026-12-07T10:00:00+00:00"),
        ]);
        let ids: Vec<String> = merged.iter().map(|l| field(l, "sentry.item_id")).collect();
        assert_eq!(ids, ["b", "a"]);
    }
}
