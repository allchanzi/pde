//! HTTP API over `workspace_core`: JSON for reads, SSE for operations that stream progress.
//! Every endpoint maps to one core operation; nothing runs an arbitrary command.

mod local;

use std::{
    convert::Infallible,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event as SseEvent, Sse},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::wrappers::ReceiverStream;
use workspace_core::{
    Event,
    create_project::{self, NewProject, PRESETS},
    process::{self, ExternalCommand, check_arg},
    workspace, worktree,
};

type Root = Arc<PathBuf>;
type EventStream = Sse<ReceiverStream<Result<SseEvent, Infallible>>>;

pub fn router(root: PathBuf) -> Router {
    Router::new()
        .route("/projects", get(projects).post(create))
        .route("/projects/{slug}", get(show))
        .route("/projects/{slug}/branches", get(branches))
        .route("/projects/{slug}/delete", post(delete_project))
        .route("/projects/{slug}/worktrees", post(open_worktree))
        .route("/projects/{slug}/worktrees/delete", post(delete_worktree))
        .route("/presets", get(presets))
        .route("/sessions", get(sessions))
        .route("/sessions/kill", post(kill_session))
        .route("/update", post(update))
        .with_state(Arc::new(root))
        .layer(axum::middleware::from_fn(local::only))
}

/// Errors surface as `400 {"error": ...}`; core messages hold no secrets.
struct ApiError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({ "error": format!("{:#}", self.0) }));
        (StatusCode::BAD_REQUEST, body).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> ApiResult<T> {
    Ok(tokio::task::spawn_blocking(work).await??)
}

async fn projects() -> ApiResult<Json<Vec<workspace::Project>>> {
    Ok(Json(blocking(workspace::load_projects).await?))
}

async fn show(
    State(root): State<Root>,
    UrlPath(slug): UrlPath<String>,
) -> ApiResult<Json<workspace::ProjectInspect>> {
    check_arg("Project", &slug)?;
    Ok(Json(
        blocking(move || workspace::inspect_project(&root, &slug)).await?,
    ))
}

async fn branches(UrlPath(slug): UrlPath<String>) -> ApiResult<Json<Vec<String>>> {
    let project = blocking(move || workspace::find_project(&slug)).await?;
    Ok(Json(
        blocking(move || worktree::list_branches(Path::new(&project.path))).await?,
    ))
}

async fn presets() -> Json<[&'static str; 3]> {
    Json(PRESETS)
}

async fn sessions() -> ApiResult<Json<Vec<workspace::SessionRow>>> {
    Ok(Json(
        blocking(|| Ok(workspace::load_global_sessions())).await?,
    ))
}

async fn create(
    State(root): State<Root>,
    Json(project): Json<NewProject>,
) -> ApiResult<EventStream> {
    let spec = blocking(move || create_project::spec_from_preset(project)).await?;
    Ok(stream(move |progress| {
        let slug = create_project::create_project(&root, &spec, progress)?;
        Ok(json!({ "slug": slug }))
    }))
}

async fn delete_project(
    State(root): State<Root>,
    UrlPath(slug): UrlPath<String>,
) -> ApiResult<EventStream> {
    check_arg("Project", &slug)?;
    Ok(run(root, workspace::delete_project_command(&slug)))
}

#[derive(Deserialize)]
struct OpenWorktree {
    branch: String,
    /// Creates this new branch's worktree from `branch` when set.
    #[serde(default)]
    new_branch: Option<String>,
}

/// The multiplexer attach at the end needs a terminal, so over HTTP the
/// worktree is prepared and the stream reports the attach failure.
async fn open_worktree(
    State(root): State<Root>,
    UrlPath(slug): UrlPath<String>,
    Json(request): Json<OpenWorktree>,
) -> ApiResult<EventStream> {
    check_arg("Project", &slug)?;
    let command = blocking(move || {
        let project = workspace::find_project(&slug)?;
        let new_branch = request.new_branch.as_deref();
        worktree::check_open(Path::new(&project.path), &request.branch, new_branch)?;
        Ok(worktree::open_command(&slug, &request.branch, new_branch))
    })
    .await?;
    Ok(run(root, command))
}

#[derive(Deserialize)]
struct DeleteWorktree {
    branch: String,
}

async fn delete_worktree(
    State(root): State<Root>,
    UrlPath(slug): UrlPath<String>,
    Json(request): Json<DeleteWorktree>,
) -> ApiResult<EventStream> {
    check_arg("Project", &slug)?;
    check_arg("Branch", &request.branch)?;
    Ok(run(
        root,
        workspace::delete_worktree_command(&slug, &request.branch),
    ))
}

#[derive(Deserialize)]
struct KillSession {
    session: String,
}

async fn kill_session(
    State(root): State<Root>,
    Json(request): Json<KillSession>,
) -> ApiResult<EventStream> {
    // Only sessions that exist right now can be killed, never an arbitrary target.
    let session = blocking(move || {
        workspace::find_session(&request.session)
            .ok_or_else(|| anyhow::anyhow!("No active session named {}", request.session))
    })
    .await?;
    Ok(run(root, workspace::kill_session_command(&session)))
}

async fn update(State(root): State<Root>) -> EventStream {
    run(root, workspace::update_command())
}

fn run(root: Root, command: ExternalCommand) -> EventStream {
    stream(move |progress| {
        let status = process::run_streaming(&root, &command, progress)?;
        anyhow::ensure!(status.success(), "Command exited with status: {status}");
        Ok(json!({ "success": true }))
    })
}

/// Runs a blocking core operation and streams its events, then `done` or `error`.
fn stream(
    operation: impl FnOnce(&mut dyn FnMut(Event)) -> anyhow::Result<Value> + Send + 'static,
) -> EventStream {
    let (sender, receiver) = tokio::sync::mpsc::channel(64);
    tokio::task::spawn_blocking(move || {
        let send = |name: &str, data: Value| {
            let event = SseEvent::default().event(name).data(data.to_string());
            // A closed stream means the client left; the operation still finishes.
            let _ = sender.blocking_send(Ok(event));
        };
        let result = operation(&mut |event: Event| {
            send(
                event.name(),
                serde_json::to_value(&event).unwrap_or_default(),
            )
        });
        match result {
            Ok(value) => send("done", value),
            Err(error) => send("error", json!({ "message": format!("{error:#}") })),
        }
    });
    Sse::new(ReceiverStream::new(receiver))
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    async fn body(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn presets_are_json() {
        let response = router(PathBuf::from("."))
            .oneshot(Request::get("/presets").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let presets: Vec<String> = serde_json::from_str(&body(response).await).unwrap();
        assert_eq!(presets, PRESETS);
    }

    #[tokio::test]
    async fn delete_project_streams_script_output_then_done() {
        let root = std::env::temp_dir().join(format!("pde-api-test-{}", std::process::id()));
        let script = root.join("bin/core/pde/projects");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "#!/bin/sh\necho \"projects $*\"\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let app = router(root.clone());

        let response = app
            .clone()
            .oneshot(
                Request::post("/projects/demo/delete")
                    .header("content-type", "application/json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let text = body(response).await;
        assert!(text.contains("event: output"), "{text}");
        assert!(text.contains("projects delete demo --yes"), "{text}");
        assert!(text.contains("event: done"), "{text}");

        let response = app
            .oneshot(
                Request::post("/projects/--force/delete")
                    .header("content-type", "application/json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        fs::remove_dir_all(root).unwrap();
    }
}
