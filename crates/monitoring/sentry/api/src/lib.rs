//! HTTP API over sentui-core: JSON for reads and actions, SSE for opening an issue.
//! The Sentry token stays inside the core client; no response carries it.

use std::convert::Infallible;
use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::wrappers::ReceiverStream;

use sentry_core::config::Config;
use sentry_core::context::{self, find_org, find_project};
use sentry_core::event::{self, Locator};
use sentry_core::issues::{self, Filters};
use sentry_core::sentry::{ApiError, ApiResult, Client};
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Clone)]
pub struct AppState {
    pub client: Client,
    /// Sentry host, e.g. `https://sentry.io`.
    pub host: String,
    pub config: Config,
    /// Git root used to find event frames on disk.
    pub root: Option<PathBuf>,
}

fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(orgs))
        .routes(routes!(projects))
        .routes(routes!(environments))
        .routes(routes!(issue_list))
        .routes(routes!(event_get))
        .routes(routes!(event_ids))
        .routes(routes!(open))
        .routes(routes!(status))
}

pub fn router(state: AppState) -> Router {
    routes().with_state(state).split_for_parts().0
}

/// The OpenAPI description of [`router`].
pub fn openapi() -> utoipa::openapi::OpenApi {
    routes().split_for_parts().1
}

struct Fail(ApiError);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let code = match &self.0 {
            ApiError::Auth => StatusCode::UNAUTHORIZED,
            ApiError::Permission(_) => StatusCode::FORBIDDEN,
            ApiError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::Status(code, _) => {
                StatusCode::from_u16(*code).unwrap_or(StatusCode::BAD_GATEWAY)
            }
            ApiError::Network(_) => StatusCode::BAD_GATEWAY,
        };
        (code, Json(json!({ "error": self.0.to_string() }))).into_response()
    }
}

/// Core is blocking (reqwest::blocking), so every call runs off the async workers.
async fn blocking<T: Serialize + Send + 'static>(
    state: AppState,
    job: impl FnOnce(&AppState) -> ApiResult<T> + Send + 'static,
) -> Result<Json<T>, Fail> {
    tokio::task::spawn_blocking(move || job(&state))
        .await
        .map_err(|e| Fail(ApiError::Status(500, e.to_string())))?
        .map(Json)
        .map_err(Fail)
}

fn locator(s: &AppState) -> Locator<'_> {
    Locator {
        mappings: &s.config.path_mappings,
        root: s.root.as_deref(),
    }
}

#[utoipa::path(get, path = "/orgs", responses((status = 200, description = "JSON", body = Object)))]
async fn orgs(State(s): State<AppState>) -> impl IntoResponse {
    blocking(s, |s| context::orgs(&s.client, &s.host)).await
}

#[utoipa::path(get, path = "/orgs/{org}/projects", params(("org" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn projects(State(s): State<AppState>, Path(org): Path<String>) -> impl IntoResponse {
    blocking(s, move |s| {
        let org = find_org(&s.client, &s.host, &org)?;
        context::projects(&s.client, &s.host, &org)
    })
    .await
}

#[utoipa::path(get, path = "/orgs/{org}/projects/{project}/environments", params(("org" = String, Path), ("project" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn environments(
    State(s): State<AppState>,
    Path((org, project)): Path<(String, String)>,
) -> impl IntoResponse {
    blocking(s, move |s| {
        let org = find_org(&s.client, &s.host, &org)?;
        context::environments(&s.client, &s.host, &org, &project)
    })
    .await
}

#[derive(Deserialize)]
struct IssueQuery {
    #[serde(flatten)]
    filters: Filters,
    cursor: Option<String>,
}

#[derive(Serialize)]
struct Page {
    issues: Vec<sentry_core::sentry::Issue>,
    next: Option<String>,
}

#[utoipa::path(get, path = "/orgs/{org}/projects/{project}/issues", params(("org" = String, Path), ("project" = String, Path), ("query" = Option<String>, Query, description = "Sentry search, default `is:unresolved`"), ("environment" = Option<String>, Query), ("period" = Option<String>, Query, description = "e.g. 24h, 7d"), ("sort" = Option<String>, Query), ("cursor" = Option<String>, Query, description = "`next` of the previous page")), responses((status = 200, description = "JSON", body = Object)))]
async fn issue_list(
    State(s): State<AppState>,
    Path((org, project)): Path<(String, String)>,
    Query(q): Query<IssueQuery>,
) -> impl IntoResponse {
    blocking(s, move |s| {
        let org = find_org(&s.client, &s.host, &org)?;
        let project = find_project(&s.client, &s.host, &org, &project)?;
        let (issues, next) =
            issues::list(&s.client, &s.host, &org, &project, &q.filters, q.cursor)?;
        Ok(Page { issues, next })
    })
    .await
}

#[utoipa::path(get, path = "/orgs/{org}/projects/{project}/events/{id}", params(("org" = String, Path), ("project" = String, Path), ("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn event_get(
    State(s): State<AppState>,
    Path((org, project, id)): Path<(String, String, String)>,
) -> impl IntoResponse {
    blocking(s, move |s| {
        let org = find_org(&s.client, &s.host, &org)?;
        let value = event::get(&s.client, &s.host, &org, &project, &id)?;
        Ok(event::parse(&value, &locator(s), &|p| p.is_file()))
    })
    .await
}

#[utoipa::path(get, path = "/orgs/{org}/issues/{id}/events", params(("org" = String, Path), ("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn event_ids(
    State(s): State<AppState>,
    Path((org, id)): Path<(String, String)>,
) -> impl IntoResponse {
    blocking(s, move |s| {
        let org = find_org(&s.client, &s.host, &org)?;
        event::ids(&s.client, &s.host, &org, &id)
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
struct StatusBody {
    status: String,
}

#[utoipa::path(post, path = "/orgs/{org}/issues/{id}/status", params(("org" = String, Path), ("id" = String, Path)), request_body = StatusBody, responses((status = 200, description = "JSON", body = Object)))]
async fn status(
    State(s): State<AppState>,
    Path((org, id)): Path<(String, String)>,
    Json(body): Json<StatusBody>,
) -> impl IntoResponse {
    blocking(s, move |s| {
        let org = find_org(&s.client, &s.host, &org)?;
        let status = issues::set_status(&s.client, &s.host, &org, &id, &body.status)?;
        Ok(json!({ "status": status }))
    })
    .await
}

/// An externally tagged enum value `{"variant": data}` as an SSE event named `variant`.
fn sse(value: impl Serialize) -> Event {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) if map.len() == 1 => {
            let (name, data) = map.into_iter().next().expect("one entry");
            Event::default().event(name).data(data.to_string())
        }
        other => Event::default()
            .event("error")
            .data(json!({ "error": format!("unserializable event: {other:?}") }).to_string()),
    }
}

/// SSE: `event` (parsed newest event), `event_ids`, then `done` or `error`.
#[utoipa::path(get, path = "/orgs/{org}/issues/{id}/open", params(("org" = String, Path), ("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn open(
    State(s): State<AppState>,
    Path((org, id)): Path<(String, String)>,
) -> Sse<ReceiverStream<Result<Event, Infallible>>> {
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    tokio::task::spawn_blocking(move || {
        let send = |e: Event| {
            let _ = tx.blocking_send(Ok(e));
        };
        let res = find_org(&s.client, &s.host, &org).and_then(|org| {
            event::open(&s.client, &s.host, &org, &id, &locator(&s), |p| {
                send(sse(p))
            })
        });
        send(match res {
            Ok(()) => Event::default().event("done").data("null"),
            Err(e) => Event::default()
                .event("error")
                .data(json!({ "error": e.to_string() }).to_string()),
        });
    });
    Sse::new(ReceiverStream::new(rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use tower::ServiceExt;

    const TOKEN: &str = "sntrys_test_token_never_shown";

    /// A local stand-in for Sentry: answers by path, one connection per request.
    fn fake_sentry() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                }
                let body = if path.starts_with("/api/0/organizations/?")
                    || path == "/api/0/organizations/"
                {
                    json!([{ "slug": "acme" }])
                } else if path.contains("/events/latest/") {
                    json!({ "eventID": "e1", "title": "boom", "entries": [] })
                } else if path.contains("/issues/7/events/") {
                    json!([{ "eventID": "e1", "dateCreated": "2026-11-23T14:30:12Z" }])
                } else {
                    json!({ "detail": "not found" })
                };
                let code = if body.get("detail").is_some() {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let body = body.to_string();
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{addr}")
    }

    /// One request through the router. The blocking client is built and dropped outside
    /// the runtime, as reqwest::blocking requires.
    fn get(host: &str, uri: &str) -> (StatusCode, String) {
        let client = Client::new(TOKEN.into()).unwrap();
        let app = router(AppState {
            client: client.clone(),
            host: host.to_owned(),
            config: Config::default(),
            root: None,
        });
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(async {
            let res = app
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let code = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (code, String::from_utf8(bytes.to_vec()).unwrap())
        });
        drop(rt);
        out
    }

    #[test]
    fn lists_orgs_as_json_without_the_token() {
        let host = fake_sentry();
        let (code, text) = get(&host, "/orgs");
        assert_eq!(code, StatusCode::OK);
        let orgs: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(orgs[0]["slug"], "acme");
        assert!(!text.contains(TOKEN));
        let (code, text) = get(&host, "/orgs/nope/projects");
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert!(text.contains("no organization nope"));
    }

    #[test]
    fn open_streams_event_then_ids_then_done() {
        let (code, text) = get(&fake_sentry(), "/orgs/acme/issues/7/open");
        assert_eq!(code, StatusCode::OK);
        let names: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("event: "))
            .collect();
        assert_eq!(names, ["event", "event_ids", "done"]);
        assert!(text.contains("\"title\":\"boom\""));
        assert!(!text.contains(TOKEN));
    }
}
