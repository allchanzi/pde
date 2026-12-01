//! HTTP API over ntui-core: JSON for reads and actions, SSE for streamed listings.
//! Serve it through `server_kit::protect` on localhost. Responses never carry the Notion token.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::wrappers::ReceiverStream;

use notion_core::features::{capture, items, page};
use notion_core::shared::config::{self, Ref};
use notion_core::shared::notion::{ApiError, Client};
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Clone)]
struct Api {
    client: Client,
    /// One read-modify-write of state.json at a time.
    state: Arc<Mutex<()>>,
}

fn routes() -> OpenApiRouter<Api> {
    OpenApiRouter::new()
        .routes(routes!(state))
        .routes(routes!(list))
        .routes(routes!(stream))
        .routes(routes!(resolve))
        .routes(routes!(create))
        .routes(routes!(page_object))
        .routes(routes!(toggle_checkbox))
        .routes(routes!(block))
        .routes(routes!(children))
        .routes(routes!(toggle_todo))
        .routes(routes!(capture_fields))
        .routes(routes!(pin))
        .routes(routes!(set_inbox))
}

pub fn router(client: Client) -> Router {
    routes()
        .with_state(Api {
            client,
            state: Arc::default(),
        })
        .split_for_parts()
        .0
}

/// The OpenAPI description of [`router`].
pub fn openapi() -> utoipa::openapi::OpenApi {
    routes().split_for_parts().1
}

struct Error(StatusCode, String);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<ApiError> for Error {
    fn from(e: ApiError) -> Self {
        let status = match e {
            ApiError::Auth => StatusCode::UNAUTHORIZED,
            ApiError::NotShared => StatusCode::NOT_FOUND,
            ApiError::Conflict => StatusCode::CONFLICT,
            ApiError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::Status(..) | ApiError::Network(_) => StatusCode::BAD_GATEWAY,
        };
        Self(status, e.to_string())
    }
}

fn bad(e: impl ToString) -> Error {
    Error(StatusCode::BAD_REQUEST, e.to_string())
}

fn internal(e: impl ToString) -> Error {
    Error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

type Reply = Result<Json<Value>, Error>;

/// Core is blocking (reqwest blocking, files), so every call leaves the async runtime.
async fn blocking(f: impl FnOnce() -> Result<Value, Error> + Send + 'static) -> Reply {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(internal)?
        .map(Json)
}

fn to_json(v: impl serde::Serialize) -> Result<Value, Error> {
    serde_json::to_value(v).map_err(internal)
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ItemsQuery {
    kind: String,
    arg: Option<String>,
    cursor: Option<String>,
}

#[utoipa::path(get, path = "/state", responses((status = 200, description = "JSON", body = Object)))]
async fn state() -> Reply {
    blocking(|| to_json(config::load().map_err(internal)?)).await
}

#[utoipa::path(get, path = "/items", params(ItemsQuery), responses((status = 200, description = "JSON", body = Object)))]
async fn list(State(api): State<Api>, Query(q): Query<ItemsQuery>) -> Reply {
    let container = items::Container::from_kind(&q.kind, q.arg).map_err(bad)?;
    blocking(move || {
        let want_schema = q.cursor.is_none();
        let (schema, res) = items::load(&api.client, container, q.cursor, json!({}), want_schema);
        let (items, next) = res?;
        Ok(json!({ "schema": schema, "items": to_json(items)?, "next": next }))
    })
    .await
}

/// Every page of a container: one `page` event per Notion page, then `done` or `error`.
#[utoipa::path(get, path = "/items/stream", params(ItemsQuery), responses((status = 200, description = "Server-Sent Events", content_type = "text/event-stream", body = String)))]
async fn stream(
    State(api): State<Api>,
    Query(q): Query<ItemsQuery>,
) -> Result<Sse<ReceiverStream<Result<SseEvent, Infallible>>>, Error> {
    let container = items::Container::from_kind(&q.kind, q.arg).map_err(bad)?;
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    tokio::task::spawn_blocking(move || {
        let send = |name: &str, data: Value| {
            let event = SseEvent::default().event(name).data(data.to_string());
            tx.blocking_send(Ok(event)).is_ok()
        };
        let res = items::load_all(&api.client, container, json!({}), |event| {
            let (name, data) = match serde_json::to_value(&event) {
                // externally tagged: {"page": {...}}
                Ok(Value::Object(map)) => map.into_iter().next().unwrap_or_default(),
                _ => return,
            };
            send(&name, data);
        });
        match res {
            Ok(()) => send("done", json!({})),
            Err(e) => send("error", json!({ "error": e.to_string() })),
        };
    });
    Ok(Sse::new(ReceiverStream::new(rx)))
}

#[utoipa::path(get, path = "/databases/{id}/data_source", params(("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn resolve(State(api): State<Api>, Path(id): Path<String>) -> Reply {
    blocking(move || to_json(items::resolve_database(&api.client, &id, "Untitled")?)).await
}

#[utoipa::path(get, path = "/pages/{id}", params(("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn page_object(State(api): State<Api>, Path(id): Path<String>) -> Reply {
    blocking(move || Ok(page::get(&api.client, &id)?)).await
}

#[utoipa::path(get, path = "/blocks/{id}", params(("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn block(State(api): State<Api>, Path(id): Path<String>) -> Reply {
    blocking(move || to_json(page::block(&api.client, &id)?)).await
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct CursorQuery {
    cursor: Option<String>,
}

#[utoipa::path(get, path = "/blocks/{id}/children", params(("id" = String, Path), CursorQuery), responses((status = 200, description = "JSON", body = Object)))]
async fn children(
    State(api): State<Api>,
    Path(id): Path<String>,
    Query(q): Query<CursorQuery>,
) -> Reply {
    blocking(move || {
        let (blocks, next) = page::children(&api.client, &id, q.cursor)?;
        let blocks: Vec<_> = blocks.iter().map(|b| page::parse_block(b, 0)).collect();
        Ok(json!({ "blocks": to_json(blocks)?, "next": next }))
    })
    .await
}

/// The capture form: writable properties as (name, type) and the ones only the web can edit.
#[utoipa::path(get, path = "/data_sources/{id}/capture", params(("id" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn capture_fields(State(api): State<Api>, Path(id): Path<String>) -> Reply {
    blocking(move || {
        let ds = capture::data_source(&api.client, &id)?;
        let target = Ref {
            id,
            title: notion_core::shared::notion::title(&ds),
            data_source: true,
        };
        let (capture, skipped) = capture::Capture::new(&ds["properties"], target);
        Ok(json!({ "props": capture.props, "skipped": skipped, "schema": ds["properties"] }))
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
struct NewPage {
    /// The Inbox when left out.
    data_source_id: Option<String>,
    #[serde(default)]
    values: BTreeMap<String, String>,
    #[serde(default)]
    body: String,
}

#[utoipa::path(post, path = "/pages", request_body = NewPage, responses((status = 200, description = "JSON", body = Object)))]
async fn create(State(api): State<Api>, Json(new): Json<NewPage>) -> Reply {
    blocking(move || {
        let id = match new.data_source_id {
            Some(id) => id,
            None => config::load()
                .map_err(internal)?
                .inbox
                .map(|r| r.id)
                .ok_or(bad("Inbox not set"))?,
        };
        let ds = capture::data_source(&api.client, &id)?;
        let target = Ref {
            id,
            title: String::new(),
            data_source: true,
        };
        let (capture, _) = capture::Capture::new(&ds["properties"], target);
        let body = capture.payload_named(&new.values, &new.body).map_err(bad)?;
        Ok(capture::create(&api.client, &body)?)
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
struct TodoToggle {
    /// What the caller saw; a different remote state answers 409.
    checked: bool,
    last_edited: String,
}

#[utoipa::path(post, path = "/blocks/{id}/toggle", params(("id" = String, Path)), request_body = TodoToggle, responses((status = 200, description = "JSON", body = Object)))]
async fn toggle_todo(
    State(api): State<Api>,
    Path(id): Path<String>,
    Json(t): Json<TodoToggle>,
) -> Reply {
    blocking(move || {
        let (checked, last_edited) =
            page::toggle_todo(&api.client, &id, &t.last_edited, t.checked)?;
        Ok(json!({ "checked": checked, "last_edited": last_edited }))
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CheckboxToggle {
    property: String,
    checked: bool,
    /// The page's `last_edited_time` the caller saw; a newer one answers 409.
    last_edited: Value,
}

#[utoipa::path(post, path = "/pages/{id}/toggle", params(("id" = String, Path)), request_body = CheckboxToggle, responses((status = 200, description = "JSON", body = Object)))]
async fn toggle_checkbox(
    State(api): State<Api>,
    Path(id): Path<String>,
    Json(t): Json<CheckboxToggle>,
) -> Reply {
    blocking(move || {
        Ok(items::toggle_checkbox(
            &api.client,
            &id,
            &t.property,
            t.checked,
            &t.last_edited,
        )?)
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
struct Target {
    id: String,
    #[serde(default)]
    data_source: bool,
}

#[utoipa::path(post, path = "/pins", request_body = Target, responses((status = 200, description = "JSON", body = Object)))]
async fn pin(State(api): State<Api>, Json(t): Json<Target>) -> Reply {
    blocking(move || {
        let r = items::lookup(&api.client, &t.id, t.data_source)?;
        let _lock = api.state.lock().map_err(internal)?;
        let mut state = config::load().map_err(internal)?;
        let pinned = state.toggle_pin(r);
        config::save(&state).map_err(internal)?;
        Ok(json!({ "pinned": pinned }))
    })
    .await
}

#[utoipa::path(post, path = "/inbox", request_body = Target, responses((status = 200, description = "JSON", body = Object)))]
async fn set_inbox(State(api): State<Api>, Json(t): Json<Target>) -> Reply {
    blocking(move || {
        let r = items::lookup(&api.client, &t.id, true)?;
        let _lock = api.state.lock().map_err(internal)?;
        let mut state = config::load().map_err(internal)?;
        state.inbox = Some(r);
        config::save(&state).map_err(internal)?;
        to_json(state)
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    /// A local stand-in for Notion that answers every request with `body`.
    fn mock(body: &'static str) -> Client {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let client = Client::with_base("secret-token".into(), base).unwrap();
        // reqwest's blocking client panics when its last handle drops inside the runtime; keep one alive.
        std::mem::forget(client.clone());
        client
    }

    const SOURCES: &str = r#"{"results": [{"object": "data_source", "id": "ds1", "url": "", "title": [{"plain_text": "Tasks"}]}], "has_more": false}"#;

    async fn get(client: Client, uri: &str) -> (StatusCode, String) {
        let res = router(client)
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    /// reqwest's blocking client cannot be built inside the runtime, so the client comes first.
    fn get_blocking(uri: &str) -> (StatusCode, String) {
        let client = mock(SOURCES);
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(get(client, uri))
    }

    #[test]
    fn lists_items_as_json() {
        let (status, body) = get_blocking("/items?kind=data-sources");
        assert_eq!(status, StatusCode::OK);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["items"][0]["title"], "Tasks");
        assert_eq!(v["items"][0]["data_source"], true);
        assert!(v["next"].is_null());
        assert!(!body.contains("secret-token"));
        let (status, _) = get_blocking("/items?kind=nope");
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn streams_pages_then_done() {
        let (status, body) = get_blocking("/items/stream?kind=data-sources");
        assert_eq!(status, StatusCode::OK);
        let page = body.find("event: page").unwrap();
        let done = body.find("event: done").unwrap();
        assert!(page < done, "{body}");
        assert!(body.contains(r#""title":"Tasks""#));
    }
}
