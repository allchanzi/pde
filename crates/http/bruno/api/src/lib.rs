//! HTTP API over rtui-core: JSON for reads, SSE for sending a request.
//!
//! Serve it through `server_kit::protect` on localhost. Secret values never leave: environments, variables
//! and responses are masked, and secrets are listed by reference and status only.
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use bruno_core::workspace::{Selection, Workspace};
use bruno_core::{collections, curl, environments};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::wrappers::ReceiverStream;
use utoipa_axum::{router::OpenApiRouter, routes};

type Shared = Arc<Workspace>;

fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new()
        .routes(routes!(list_collections))
        .routes(routes!(list_requests))
        .routes(routes!(show_request))
        .routes(routes!(list_environments))
        .routes(routes!(list_secrets))
        .routes(routes!(variables))
        .routes(routes!(curl))
        .routes(routes!(send))
}

pub fn router(workspace: Workspace) -> Router {
    routes().with_state(Arc::new(workspace)).split_for_parts().0
}

/// The OpenAPI description of [`router`].
pub fn openapi() -> utoipa::openapi::OpenApi {
    routes().split_for_parts().1
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct Target {
    request: Option<String>,
    env: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
struct SendBody {
    request: String,
    env: Option<String>,
    /// Session values, like TUI prompt answers.
    #[serde(default)]
    vars: HashMap<String, String>,
    /// Required for environments marked `danger`.
    #[serde(default)]
    confirm: bool,
}

/// A core error as `400 {"error": "..."}`.
struct ApiError(String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({ "error": self.0 }))).into_response()
    }
}

/// Core operations block (file reads, helper processes); keep them off the runtime.
async fn blocking<T: Serialize + Send + 'static>(
    job: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<Json<T>, ApiError> {
    match tokio::task::spawn_blocking(job).await {
        Ok(Ok(value)) => Ok(Json(value)),
        Ok(Err(error)) => Err(ApiError(format!("{error:#}"))),
        Err(error) => Err(ApiError(error.to_string())),
    }
}

fn select(workspace: &Workspace, collection: &str, target: &Target) -> anyhow::Result<Selection> {
    workspace.select(collection, target.env.as_deref(), HashMap::new())
}

fn request_id(target: &Target) -> anyhow::Result<&str> {
    target
        .request
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("the `request` query parameter is required"))
}

#[utoipa::path(get, path = "/collections", responses((status = 200, description = "JSON", body = Object)))]
async fn list_collections(
    State(workspace): State<Shared>,
) -> Result<Json<Vec<collections::CollectionInfo>>, ApiError> {
    blocking(move || {
        Ok(workspace
            .collections()?
            .iter()
            .map(collections::info)
            .collect())
    })
    .await
}

#[utoipa::path(get, path = "/collections/{collection}/requests", params(("collection" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn list_requests(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
) -> Result<Json<Vec<collections::RequestInfo>>, ApiError> {
    blocking(move || Ok(collections::requests(&workspace.collection(&collection)?))).await
}

#[utoipa::path(get, path = "/collections/{collection}/request", params(("collection" = String, Path), Target), responses((status = 200, description = "JSON", body = Object)))]
async fn show_request(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
    Query(target): Query<Target>,
) -> Result<Json<bruno_core::bruno::Request>, ApiError> {
    blocking(move || {
        let selection = workspace.select(&collection, None, HashMap::new())?;
        Ok(collections::redact_request(
            &selection.request(request_id(&target)?)?,
        ))
    })
    .await
}

#[utoipa::path(get, path = "/collections/{collection}/environments", params(("collection" = String, Path)), responses((status = 200, description = "JSON", body = Object)))]
async fn list_environments(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
) -> Result<Json<Vec<environments::EnvironmentInfo>>, ApiError> {
    blocking(move || Ok(environments::list(&workspace.collection(&collection)?))).await
}

#[utoipa::path(get, path = "/collections/{collection}/secrets", params(("collection" = String, Path), Target), responses((status = 200, description = "JSON", body = Object)))]
async fn list_secrets(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
    Query(target): Query<Target>,
) -> Result<Json<Vec<environments::SecretInfo>>, ApiError> {
    blocking(move || {
        let selection = select(&workspace, &collection, &target)?;
        Ok(environments::secrets(
            &selection.collection,
            &selection.bindings,
            &selection.overrides,
        ))
    })
    .await
}

#[utoipa::path(get, path = "/collections/{collection}/variables", params(("collection" = String, Path), Target), responses((status = 200, description = "JSON", body = Object)))]
async fn variables(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
    Query(target): Query<Target>,
) -> Result<Json<Vec<bruno_core::variables::Entry>>, ApiError> {
    blocking(move || {
        let selection = select(&workspace, &collection, &target)?;
        Ok(selection.variables(&selection.request(request_id(&target)?)?))
    })
    .await
}

#[utoipa::path(get, path = "/collections/{collection}/curl", params(("collection" = String, Path), Target), responses((status = 200, description = "JSON", body = Object)))]
async fn curl(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
    Query(target): Query<Target>,
) -> Result<Json<curl::Curl>, ApiError> {
    blocking(move || {
        let selection = select(&workspace, &collection, &target)?;
        Ok(curl::for_request(
            &selection.context(),
            &selection.request(request_id(&target)?)?,
        ))
    })
    .await
}

/// `started`, then `response` + `done`, or `error`. Plan errors (unknown request,
/// missing variables, unconfirmed danger environment) are a plain `400` instead.
#[utoipa::path(post, path = "/collections/{collection}/send", params(("collection" = String, Path)), request_body = SendBody, responses((status = 200, description = "Server-Sent Events", content_type = "text/event-stream", body = String)))]
async fn send(
    State(workspace): State<Shared>,
    Path(collection): Path<String>,
    Json(body): Json<SendBody>,
) -> Result<Sse<ReceiverStream<Result<SseEvent, Infallible>>>, ApiError> {
    let planner = workspace.clone();
    let planned = tokio::task::spawn_blocking(move || {
        let selection = planner.select(&collection, body.env.as_deref(), body.vars)?;
        let job = planner.plan_send(&selection, &body.request, body.confirm)?;
        anyhow::Ok((selection.secret_values(), job))
    })
    .await
    .map_err(|error| ApiError(error.to_string()))?;
    let (secrets, job) = planned.map_err(|error| ApiError(format!("{error:#}")))?;

    let (tx, rx) = tokio::sync::mpsc::channel(8);
    tokio::task::spawn_blocking(move || {
        let result = job.stream(&workspace.isolation, |event| {
            let _ = tx.blocking_send(Ok(sse_event(&event.redacted(&secrets))));
        });
        if result.is_ok() {
            let _ = tx.blocking_send(Ok(SseEvent::default().event("done").data("{}")));
        }
    });
    Ok(Sse::new(ReceiverStream::new(rx)))
}

/// Event name = variant name in snake_case, data = the variant's JSON.
fn sse_event(event: &bruno_core::send::Event) -> SseEvent {
    let value = serde_json::to_value(event).unwrap_or(Value::Null);
    let (name, data) = value
        .as_object()
        .and_then(|object| object.iter().next())
        .map(|(name, data)| (name.clone(), data.to_string()))
        .unwrap_or_else(|| ("error".into(), "{}".into()));
    SseEvent::default().event(name).data(data)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;

    use axum::body::Body;
    use axum::http::Request;
    use bruno_core::Runner;
    use bruno_core::isolated::Isolation;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    fn fixture(name: &str, url: &str) -> Workspace {
        let root = std::env::temp_dir().join(format!("rtui-api-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let collection = root.join("shop");
        std::fs::create_dir_all(collection.join("environments")).unwrap();
        std::fs::write(
            collection.join("bruno.json"),
            r#"{"version":"1","name":"shop","type":"collection"}"#,
        )
        .unwrap();
        std::fs::write(
            collection.join("environments/Local.bru"),
            "vars {\n  baseUrl: URL\n  token: envtok\n}\nvars:secret [\n  token\n]\n"
                .replace("URL", url),
        )
        .unwrap();
        std::fs::write(
            collection.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: {{baseUrl}}/ping\n  body: none\n  auth: none\n}\n\nheaders {\n  Authorization: Bearer {{token}}\n}\n",
        )
        .unwrap();
        Workspace {
            root,
            runner: Runner::Native,
            client: None,
            status: "native runner".into(),
            config_path: None,
            isolation: Isolation {
                exe: PathBuf::from("rtui"),
                op: PathBuf::from("op"),
            },
        }
    }

    async fn body(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn lists_collections_and_masks_secret_environment_values() {
        let app = router(fixture("json", "http://127.0.0.1:9"));
        let response = app
            .clone()
            .oneshot(Request::get("/collections").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let collections: Value = serde_json::from_str(&body(response).await).unwrap();
        assert_eq!(collections[0]["name"], "shop");
        assert_eq!(collections[0]["requests"], 1);

        let response = app
            .clone()
            .oneshot(
                Request::get("/collections/shop/environments")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let text = body(response).await;
        assert!(
            text.contains("baseUrl") && !text.contains("envtok"),
            "{text}"
        );

        let response = app
            .oneshot(
                Request::get("/collections/nope/requests")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn send_streams_events_and_masks_the_secret() {
        // A one-shot local server; no network beyond loopback.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let body = r#"{"echo":"s3cret"}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: id=1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        let app = router(fixture("sse", &url));
        let request = Request::post("/collections/shop/send")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"request":"ping.bru","env":"Local","vars":{"token":"s3cret"}}"#,
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let text = body(response).await;
        assert!(text.contains("event: started"), "{text}");
        assert!(text.contains("event: response"), "{text}");
        assert!(text.contains("event: done"), "{text}");
        assert!(!text.contains("s3cret"), "secret leaked: {text}");
        assert!(!text.contains("id=1"), "cookie leaked: {text}");
    }
}
