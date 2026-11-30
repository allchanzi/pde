use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::blocking::{Client as Http, RequestBuilder};
use serde_json::{Value, json};

/// Pinned so a Notion API change cannot silently alter what ntui reads or writes.
pub const NOTION_VERSION: &str = "2025-09-03";
const API: &str = "https://api.notion.com/v1";

#[derive(Clone, Debug)]
pub enum ApiError {
    Auth,
    /// Notion answers 404 for pages that exist but are not shared with the integration.
    NotShared,
    RateLimited(Option<u64>),
    Conflict,
    Status(u16, String),
    Network(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth => write!(f, "Authentication required: check NOTION_TOKEN"),
            Self::NotShared => write!(f, "NOT SHARED: add the integration under ••• → Connections"),
            Self::RateLimited(Some(s)) => write!(f, "Rate limited: retry in {s}s"),
            Self::RateLimited(None) => write!(f, "Rate limited: retry later"),
            Self::Conflict => write!(f, "Changed remotely: refresh and try again"),
            Self::Status(code, message) => write!(f, "HTTP {code}: {message}"),
            Self::Network(e) => write!(f, "Network error: {e}"),
        }
    }
}

impl std::error::Error for ApiError {}

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Clone)]
pub struct Client {
    http: Http,
    token: String,
    base: String,
    /// After a 429 every request waits until Notion's `Retry-After` has passed.
    blocked_until: Arc<Mutex<Option<Instant>>>,
}

impl Client {
    pub fn new(token: String) -> anyhow::Result<Self> {
        let base = std::env::var("NTUI_API_URL").unwrap_or_else(|_| API.into()); // tests point this at a mock
        Self::with_base(token, base)
    }

    /// A client for another API root, such as a local mock.
    pub fn with_base(token: String, base: String) -> anyhow::Result<Self> {
        let http = Http::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("ntui/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            http,
            token,
            base,
            blocked_until: Arc::default(),
        })
    }

    fn send(&self, request: RequestBuilder) -> ApiResult<Value> {
        let until = *self.blocked_until.lock().expect("not poisoned");
        if let Some(wait) = until.and_then(|u| u.checked_duration_since(Instant::now())) {
            std::thread::sleep(wait);
        }
        let response = request
            .bearer_auth(&self.token)
            .header("Notion-Version", NOTION_VERSION)
            .send()
            .map_err(|e| ApiError::Network(e.without_url().to_string()))?;
        let status = response.status().as_u16();
        let retry = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse().ok());
        let body: Value = response.json().unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(body);
        }
        if status == 429 {
            let wait = Duration::from_secs(retry.unwrap_or(1).min(60));
            *self.blocked_until.lock().expect("not poisoned") = Some(Instant::now() + wait);
        }
        let message = body["message"].as_str().unwrap_or_default().to_owned();
        Err(match status {
            401 => ApiError::Auth,
            404 => ApiError::NotShared,
            409 => ApiError::Conflict,
            429 => ApiError::RateLimited(retry),
            _ => ApiError::Status(status, message),
        })
    }

    pub fn get(&self, path: &str, query: &[(&str, String)]) -> ApiResult<Value> {
        self.send(self.http.get(format!("{}{path}", self.base)).query(query))
    }

    pub fn post(&self, path: &str, body: &Value) -> ApiResult<Value> {
        self.send(self.http.post(format!("{}{path}", self.base)).json(body))
    }

    pub fn patch(&self, path: &str, body: &Value) -> ApiResult<Value> {
        self.send(self.http.patch(format!("{}{path}", self.base)).json(body))
    }
}

/// One page of a paginated list: `results` and the cursor of the next page.
pub fn page(body: &Value) -> (Vec<Value>, Option<String>) {
    let results = body["results"].as_array().cloned().unwrap_or_default();
    let next = (body["has_more"] == true)
        .then(|| body["next_cursor"].as_str().map(str::to_owned))
        .flatten();
    (results, next)
}

pub fn with_cursor(mut body: Value, cursor: Option<&str>) -> Value {
    if let Some(cursor) = cursor {
        body["start_cursor"] = json!(cursor);
    }
    body
}

/// Concatenated `plain_text` of a rich-text array.
pub fn plain(rich: &Value) -> String {
    rich.as_array()
        .map(|a| a.iter().filter_map(|t| t["plain_text"].as_str()).collect())
        .unwrap_or_default()
}

/// Formatting, links, mentions or equations that a plain-text edit would lose.
pub fn is_rich(rich: &Value) -> bool {
    rich.as_array().is_some_and(|a| {
        a.iter().any(|t| {
            t["type"] != "text"
                || !t["href"].is_null()
                || t["annotations"].as_object().is_some_and(|an| {
                    an.iter().any(|(k, v)| {
                        if k == "color" {
                            v != "default"
                        } else {
                            v == true
                        }
                    })
                })
        })
    })
}

/// Title of a page or data source.
pub fn title(object: &Value) -> String {
    if object["object"] == "data_source" || object["object"] == "database" {
        return plain(&object["title"]);
    }
    object["properties"]
        .as_object()
        .and_then(|p| p.values().find(|v| v["type"] == "title"))
        .map(|t| plain(&t["title"]))
        .unwrap_or_default()
}

/// A property value as text, the same for every property type.
pub fn property_text(prop: &Value) -> String {
    let kind = prop["type"].as_str().unwrap_or_default();
    let v = &prop[kind];
    match kind {
        "title" | "rich_text" => plain(v),
        "select" | "status" => v["name"].as_str().unwrap_or("-").to_owned(),
        "multi_select" => v
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| o["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        "date" => match (v["start"].as_str(), v["end"].as_str()) {
            (Some(s), Some(e)) => format!("{s} → {e}"),
            (Some(s), None) => s.to_owned(),
            _ => "-".into(),
        },
        "checkbox" => if v == true { "[x]" } else { "[ ]" }.into(),
        "people" => v
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or("-".into()),
        "relation" => format!("{} linked", v.as_array().map_or(0, Vec::len)),
        "formula" => {
            let t = v["type"].as_str().unwrap_or_default();
            match &v[t] {
                Value::String(s) => s.clone(),
                Value::Null => "-".into(),
                other => other.to_string(),
            }
        }
        "created_time" | "last_edited_time" => {
            v.as_str().unwrap_or_default().chars().take(10).collect()
        }
        "number" | "url" | "email" | "phone_number" => match v {
            Value::Null => "-".into(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        },
        "unique_id" => format!(
            "{}{}",
            v["prefix"]
                .as_str()
                .map(|p| format!("{p}-"))
                .unwrap_or_default(),
            v["number"]
        ),
        _ => format!("[{kind}]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_titles_and_properties() {
        let page = json!({"object": "page", "properties": {
            "Name": {"type": "title", "title": [{"type": "text", "plain_text": "Write notes", "annotations": {"bold": false, "color": "default"}, "href": null}]},
            "Status": {"type": "status", "status": {"name": "TODO"}},
            "Done": {"type": "checkbox", "checkbox": true},
            "Due": {"type": "date", "date": {"start": "2026-11-24", "end": null}}
        }});
        assert_eq!(title(&page), "Write notes");
        assert_eq!(property_text(&page["properties"]["Status"]), "TODO");
        assert_eq!(property_text(&page["properties"]["Done"]), "[x]");
        assert_eq!(property_text(&page["properties"]["Due"]), "2026-11-24");
        assert!(!is_rich(&page["properties"]["Name"]["title"]));
        let bold = json!([{"type": "text", "plain_text": "x", "annotations": {"bold": true, "color": "default"}, "href": null}]);
        assert!(is_rich(&bold));
        assert!(is_rich(&json!([{"type": "mention", "plain_text": "@A"}])));
    }

    #[test]
    fn paginates_only_with_more() {
        assert_eq!(
            page(&json!({"results": [1], "has_more": true, "next_cursor": "c"}))
                .1
                .as_deref(),
            Some("c")
        );
        assert_eq!(
            page(&json!({"results": [], "has_more": false, "next_cursor": "c"})).1,
            None
        );
    }
}
