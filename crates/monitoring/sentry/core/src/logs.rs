//! Sentry Logs: one page of log lines of a project, searched on the server.

use serde_json::{Map, Value};

use crate::context::org_base;
use crate::issues::Filters;
use crate::sentry::{ApiResult, Client, Org, Project, decode};

/// Columns requested for every log line; `[3]` shows them all.
pub const FIELDS: [&str; 6] = [
    "sentry.item_id",
    "timestamp",
    "severity",
    "message",
    "trace",
    "environment",
];

/// One log line as Sentry returns it: field name to value.
pub type LogLine = Map<String, Value>;

/// Newest first whatever `filters.sort` says, 50 per page, with the cursor of the next page.
pub fn list(
    c: &Client,
    host: &str,
    org: &Org,
    project: &Project,
    filters: &Filters,
    cursor: Option<String>,
) -> ApiResult<(Vec<LogLine>, Option<String>)> {
    let url = format!(
        "{}/api/0/organizations/{}/events/",
        org_base(org, host),
        org.slug
    );
    let mut params = vec![
        ("dataset", "logs".to_owned()),
        ("project", project.id.clone()),
        ("query", filters.query.clone()),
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
    let (body, next) = c.get(&url, &params)?;
    Ok((decode(body["data"].clone())?, next))
}

/// A field as display text: strings bare, everything else as JSON.
pub fn field(line: &LogLine, name: &str) -> String {
    match line.get(name) {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}
