use std::fmt;
use std::time::Duration;

use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Why a request failed, kept distinct so the UI never shows a failure as an empty list.
#[derive(Clone, Debug)]
pub enum ApiError {
    Auth,
    Permission(String),
    RateLimited(Option<u64>),
    Status(u16, String),
    Network(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth => write!(f, "Authentication required: check SENTRY_AUTH_TOKEN"),
            Self::Permission(detail) => write!(f, "Permission denied: {detail}"),
            Self::RateLimited(Some(secs)) => write!(f, "Rate limited: retry in {secs}s"),
            Self::RateLimited(None) => write!(f, "Rate limited: retry later"),
            Self::Status(code, detail) => write!(f, "HTTP {code}: {detail}"),
            Self::Network(detail) => write!(f, "Network error: {detail}"),
        }
    }
}

impl std::error::Error for ApiError {}

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Clone)]
pub struct Client {
    http: Http,
    token: String,
}

impl Client {
    pub fn new(token: String) -> anyhow::Result<Self> {
        let http = Http::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("sentui/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http, token })
    }

    fn send(&self, request: RequestBuilder) -> ApiResult<Response> {
        let response = request
            .bearer_auth(&self.token)
            .send()
            .map_err(|e| ApiError::Network(e.without_url().to_string()))?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            return Ok(response);
        }
        let retry = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse().ok());
        let detail = response
            .json::<Value>()
            .ok()
            .and_then(|v| v.get("detail").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        Err(match status {
            401 => ApiError::Auth,
            403 => ApiError::Permission(detail),
            429 => ApiError::RateLimited(retry),
            _ => ApiError::Status(status, detail),
        })
    }

    /// GET returning the body and the cursor of the next page, if Sentry says there are results.
    pub fn get(&self, url: &str, query: &[(&str, String)]) -> ApiResult<(Value, Option<String>)> {
        let response = self.send(self.http.get(url).query(query))?;
        let next = response
            .headers()
            .get("link")
            .and_then(|v| v.to_str().ok())
            .and_then(next_cursor);
        let body = response
            .json()
            .map_err(|e| ApiError::Network(e.without_url().to_string()))?;
        Ok((body, next))
    }

    pub fn put(&self, url: &str, query: &[(&str, String)], body: &Value) -> ApiResult<Value> {
        let response = self.send(self.http.put(url).query(query).json(body))?;
        response
            .json()
            .map_err(|e| ApiError::Network(e.without_url().to_string()))
    }
}

/// The `cursor` of `rel="next"` in a Sentry `Link` header when it has `results="true"`.
pub fn next_cursor(link: &str) -> Option<String> {
    link.split(',').find_map(|part| {
        let attr = |name: &str| {
            part.split(';').map(str::trim).find_map(|kv| {
                kv.strip_prefix(name)?
                    .strip_prefix("=\"")?
                    .strip_suffix('"')
            })
        };
        (attr("rel") == Some("next") && attr("results") == Some("true"))
            .then(|| attr("cursor").map(str::to_owned))
            .flatten()
    })
}

pub fn decode<T: for<'de> Deserialize<'de>>(value: Value) -> ApiResult<T> {
    serde_json::from_value(value)
        .map_err(|e| ApiError::Status(200, format!("unexpected response: {e}")))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Org {
    pub slug: String,
    #[serde(default)]
    pub links: Links,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Links {
    #[serde(default, rename = "regionUrl")]
    pub region_url: Option<String>,
    /// Web address of the org, e.g. `https://acme.sentry.io`.
    #[serde(default, rename = "organizationUrl")]
    pub organization_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub slug: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Environment {
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub id: String,
    #[serde(default)]
    pub short_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub culprit: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub substatus: Option<String>,
    #[serde(default)]
    pub count: Value,
    #[serde(default)]
    pub user_count: Value,
    #[serde(default)]
    pub first_seen: String,
    #[serde(default)]
    pub last_seen: String,
    #[serde(default)]
    pub permalink: String,
    #[serde(default)]
    pub assigned_to: Option<Value>,
}

impl Issue {
    pub fn assignee(&self) -> String {
        self.assigned_to
            .as_ref()
            .and_then(|a| a.get("name").or_else(|| a.get("email")))
            .and_then(Value::as_str)
            .unwrap_or("unassigned")
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_next_cursor_only_with_results() {
        let link = r#"<https://sentry.io/api/0/x/?&cursor=0:0:1>; rel="previous"; results="false"; cursor="0:0:1", <https://sentry.io/api/0/x/?&cursor=0:25:0>; rel="next"; results="true"; cursor="0:25:0""#;
        assert_eq!(next_cursor(link).as_deref(), Some("0:25:0"));
        assert_eq!(
            next_cursor(&link.replace("results=\"true\"", "results=\"false\"")),
            None
        );
    }
}
