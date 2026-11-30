//! Issue lists with server-side filters, and resolving.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::context::org_base;
use crate::sentry::{ApiError, ApiResult, Client, Issue, Org, Project, decode};

pub const PERIODS: [&str; 5] = ["1h", "24h", "7d", "14d", "30d"];
pub const SORTS: [(&str, &str); 5] = [
    ("Last seen", "date"),
    ("First seen", "new"),
    ("Events", "freq"),
    ("Users", "user"),
    ("Trends", "trends"),
];

/// Server-side filters; the composed query is exactly what is sent.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub query: String,
    pub environment: Option<String>,
    pub period: String,
    pub sort: String,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            query: "is:unresolved".into(),
            environment: None,
            period: "24h".into(),
            sort: "date".into(),
        }
    }
}

/// One page of 25 issues and the cursor of the next page.
pub fn list(
    c: &Client,
    host: &str,
    org: &Org,
    project: &Project,
    filters: &Filters,
    cursor: Option<String>,
) -> ApiResult<(Vec<Issue>, Option<String>)> {
    let url = format!(
        "{}/api/0/organizations/{}/issues/",
        org_base(org, host),
        org.slug
    );
    let mut query = vec![
        ("project", project.id.clone()),
        ("query", filters.query.clone()),
        ("statsPeriod", filters.period.clone()),
        ("sort", filters.sort.clone()),
        ("limit", "25".into()),
    ];
    if let Some(env) = &filters.environment {
        query.push(("environment", env.clone()));
    }
    if let Some(cursor) = cursor {
        query.push(("cursor", cursor));
    }
    c.get(&url, &query)
        .and_then(|(v, next)| Ok((decode(v)?, next)))
}

/// Set `resolved` or `unresolved`; returns the status Sentry reports.
pub fn set_status(c: &Client, host: &str, org: &Org, id: &str, status: &str) -> ApiResult<String> {
    if !matches!(status, "resolved" | "unresolved") {
        return Err(ApiError::Status(
            400,
            format!("status must be resolved or unresolved, not {status}"),
        ));
    }
    let url = format!(
        "{}/api/0/organizations/{}/issues/",
        org_base(org, host),
        org.slug
    );
    c.put(&url, &[("id", id.to_owned())], &json!({ "status": status }))
        .map(|v| v["status"].as_str().unwrap_or(status).to_owned())
}
