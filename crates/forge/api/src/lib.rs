//! HTTP API over `forge_core::work`: JSON for reads, SSE for executing actions.
//! Every core call blocks (gh/glab processes), so it runs in `spawn_blocking`.
//!
//! Query parameters shared by the `/work/{view}` routes: `repo` (URL; default:
//! the checkout the server started in), `page` (1-based), `filters` (JSON object
//! of key → value) and `path` (JSON array of row keys / section names, as Enter).

use std::convert::Infallible;
use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use forge_core::features::context::{self, HostEntry};
use forge_core::features::repositories;
use forge_core::shared::action::{Action, Values};
use forge_core::shared::cli::CliError;
use forge_core::shared::doc::{Page, WorkView};
use forge_core::shared::identity::RepoRef;
use forge_core::shared::store::Store;
use forge_core::work;
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::ReceiverStream;
use utoipa_axum::{router::OpenApiRouter, routes};

/// Server state: the directory whose checkout is the default repository and
/// the parent for clones, like the directory the TUI starts in.
#[derive(Clone, Debug)]
pub struct ApiState {
    pub dir: PathBuf,
}

fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(hosts))
        .routes(routes!(account))
        .routes(routes!(repos))
        .routes(routes!(list))
        .routes(routes!(filters))
        .routes(routes!(detail))
        .routes(routes!(actions))
        .routes(routes!(prepare, execute))
}

pub fn router(state: ApiState) -> Router {
    routes().with_state(state).split_for_parts().0
}

/// The OpenAPI description of [`router`].
pub fn openapi() -> utoipa::openapi::OpenApi {
    routes().split_for_parts().1
}

/// An error as JSON: `{"error": {"kind": "not_found", "detail": "…"}}`.
struct ApiError(StatusCode, CliError);

impl From<CliError> for ApiError {
    fn from(error: CliError) -> Self {
        let status = match error {
            CliError::NotFound(_) => StatusCode::NOT_FOUND,
            CliError::Unsupported(_) => StatusCode::UNPROCESSABLE_ENTITY,
            CliError::Auth(_) | CliError::Permission(_) => StatusCode::FORBIDDEN,
            _ => StatusCode::BAD_GATEWAY,
        };
        Self(status, error)
    }
}

fn bad_request(text: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, CliError::Other(text.into()))
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                CliError::Other(e.to_string()),
            )
        })?
        .map(Json)
}

fn known_hosts() -> (Store, Vec<HostEntry>) {
    let store = Store::load();
    let hosts = context::discover(&store.host_provider);
    (store, hosts)
}

fn host_entry(hosts: &[HostEntry], host: &str) -> Result<HostEntry, ApiError> {
    hosts
        .iter()
        .find(|h| h.host.host == host)
        .cloned()
        .ok_or_else(|| CliError::NotFound(format!("unknown host {host}")).into())
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct Target {
    /// Repository URL; default: the checkout the server started in.
    repo: Option<String>,
    /// 1-based page.
    page: Option<usize>,
    /// JSON object, e.g. `{"state":"Closed"}`.
    filters: Option<String>,
    /// JSON array, e.g. `["request:42","Diff"]`.
    path: Option<String>,
}

impl Target {
    fn pairs(&self) -> Result<Vec<(String, String)>, ApiError> {
        let Some(text) = &self.filters else {
            return Ok(Vec::new());
        };
        let map: std::collections::BTreeMap<String, String> = serde_json::from_str(text)
            .map_err(|e| bad_request(format!("filters must be a JSON object of strings: {e}")))?;
        Ok(map.into_iter().collect())
    }

    fn path(&self) -> Result<Vec<String>, ApiError> {
        match &self.path {
            Some(text) => serde_json::from_str(text)
                .map_err(|e| bad_request(format!("path must be a JSON array of strings: {e}"))),
            None => Ok(Vec::new()),
        }
    }
}

/// Everything resolved from a `/work/{view}` request.
struct Resolved {
    repo: RepoRef,
    store: Store,
    hosts: Vec<HostEntry>,
    page: Page,
    base: Vec<Action>,
}

fn resolve(state: &ApiState, view: &str, target: &Target) -> Result<Resolved, ApiError> {
    let view = WorkView::parse(view).ok_or_else(|| {
        CliError::NotFound(format!(
            "unknown view {view} (overview, requests, issues, branches, cicd, registry)"
        ))
    })?;
    let (store, hosts) = known_hosts();
    let repo = match &target.repo {
        Some(url) => work::repo_from_url(&hosts, &store, url),
        None => work::checkout_repo(&state.dir, &hosts, &store),
    }
    .map_err(bad_request)?;
    let mut filters = work::view_filters(repo.provider, view);
    work::set_filters(&mut filters, &target.pairs()?).map_err(bad_request)?;
    // Overview lists nothing remote, so it needs no account lookup.
    let me = (view != WorkView::Overview)
        .then(|| context::account(&repo.host_ref()).ok())
        .flatten();
    let checkout = context::checkout(&state.dir);
    let local = work::local_path_of(&store, checkout.as_ref(), &repo);
    let (page, base) = work::list(
        view,
        &repo,
        &filters,
        target.page.unwrap_or(1),
        me.as_deref(),
        local.as_deref(),
    )?;
    Ok(Resolved {
        repo,
        store,
        hosts,
        page,
        base,
    })
}

#[utoipa::path(get, path = "/hosts", responses((status = 200, description = "Known forge hosts and whether their CLI is installed", body = Object)))]
async fn hosts() -> ApiResult<Vec<HostEntry>> {
    blocking(|| Ok(known_hosts().1)).await
}

#[utoipa::path(get, path = "/hosts/{host}/account", params(("host" = String, Path, description = "Host name, e.g. github.com")), responses((status = 200, description = "The signed-in account name", body = String)))]
async fn account(Path(host): Path<String>) -> ApiResult<String> {
    blocking(move || {
        let entry = host_entry(&known_hosts().1, &host)?;
        Ok(context::account(&entry.host)?)
    })
    .await
}

#[derive(Serialize)]
struct Repos {
    repos: Vec<repositories::Listed>,
    more: bool,
}

#[utoipa::path(get, path = "/hosts/{host}/repos", params(("host" = String, Path, description = "Host name, e.g. github.com"), Target), responses((status = 200, description = "One page of repositories and whether more follow", body = Object)))]
async fn repos(Path(host): Path<String>, Query(target): Query<Target>) -> ApiResult<Repos> {
    blocking(move || {
        let entry = host_entry(&known_hosts().1, &host)?;
        let mut filters = repositories::filters();
        work::set_filters(&mut filters, &target.pairs()?).map_err(bad_request)?;
        let (repos, more) =
            repositories::load_page(&entry.host, &filters, target.page.unwrap_or(1))?;
        Ok(Repos { repos, more })
    })
    .await
}

#[utoipa::path(get, path = "/work/{view}", params(("view" = String, Path, description = "overview, requests, issues, branches, cicd or registry"), Target), responses((status = 200, description = "One page of the view, as the TUI lists it", body = Object)))]
async fn list(
    State(state): State<ApiState>,
    Path(view): Path<String>,
    Query(target): Query<Target>,
) -> ApiResult<Page> {
    blocking(move || Ok(resolve(&state, &view, &target)?.page)).await
}

#[utoipa::path(get, path = "/work/{view}/filters", params(("view" = String, Path, description = "overview, requests, issues, branches, cicd or registry"), Target), responses((status = 200, description = "The filters this view offers", body = Object)))]
async fn filters(
    State(state): State<ApiState>,
    Path(view): Path<String>,
    Query(target): Query<Target>,
) -> ApiResult<forge_core::shared::form::Filters> {
    blocking(move || {
        let parsed = WorkView::parse(&view)
            .ok_or_else(|| CliError::NotFound(format!("unknown view {view}")))?;
        let (store, hosts) = known_hosts();
        let repo = match &target.repo {
            Some(url) => work::repo_from_url(&hosts, &store, url),
            None => work::checkout_repo(&state.dir, &hosts, &store),
        }
        .map_err(bad_request)?;
        Ok(work::view_filters(repo.provider, parsed))
    })
    .await
}

#[utoipa::path(get, path = "/work/{view}/detail", params(("view" = String, Path, description = "overview, requests, issues, branches, cicd or registry"), Target), responses((status = 200, description = "The detail opened by `path`, as Enter in the TUI", body = Object)))]
async fn detail(
    State(state): State<ApiState>,
    Path(view): Path<String>,
    Query(target): Query<Target>,
) -> ApiResult<forge_core::shared::doc::Detail> {
    blocking(move || {
        let path = target.path()?;
        if path.is_empty() {
            return Err(bad_request("path must name at least one row"));
        }
        let resolved = resolve(&state, &view, &target)?;
        let walk = work::walk(resolved.page.rows, &path, resolved.base, true)?;
        walk.detail
            .ok_or_else(|| CliError::NotFound("nothing opened".into()).into())
    })
    .await
}

#[utoipa::path(get, path = "/work/{view}/actions", params(("view" = String, Path, description = "overview, requests, issues, branches, cicd or registry"), Target), responses((status = 200, description = "Actions available at `path`", body = Object)))]
async fn actions(
    State(state): State<ApiState>,
    Path(view): Path<String>,
    Query(target): Query<Target>,
) -> ApiResult<Vec<Action>> {
    blocking(move || {
        let resolved = resolve(&state, &view, &target)?;
        Ok(work::walk(resolved.page.rows, &target.path()?, resolved.base, false)?.actions)
    })
    .await
}

/// The prepared action (fields, target, commit button); nothing is sent.
#[utoipa::path(get, path = "/work/{view}/actions/{name}", params(("view" = String, Path, description = "overview, requests, issues, branches, cicd or registry"), ("name" = String, Path, description = "Action name from the actions list"), Target), responses((status = 200, description = "The prepared action (fields, target, commit button); nothing is sent", body = Object)))]
async fn prepare(
    State(state): State<ApiState>,
    Path((view, name)): Path<(String, String)>,
    Query(target): Query<Target>,
) -> ApiResult<forge_core::shared::action::Spec> {
    blocking(move || {
        let r = resolve(&state, &view, &target)?;
        let walk = work::walk(r.page.rows, &target.path()?, r.base, false)?;
        Ok(work::prepare(&walk.actions, &name, || {
            work::ctx(&r.repo, &r.hosts, &r.store, &state.dir)
        })?)
    })
    .await
}

fn sse(name: &str, data: &impl Serialize) -> Result<SseEvent, Infallible> {
    Ok(SseEvent::default()
        .event(name)
        .json_data(data)
        .unwrap_or_else(|e| SseEvent::default().event("error").data(e.to_string())))
}

/// Prepares and executes the action with the JSON body as field values.
/// Streams `log` events with its output, then `done` (outcome) or `error`.
#[utoipa::path(post, path = "/work/{view}/actions/{name}", request_body(content = Object, description = "Field values of the prepared action"), params(("view" = String, Path, description = "overview, requests, issues, branches, cicd or registry"), ("name" = String, Path, description = "Action name from the actions list"), Target), responses((status = 200, description = "Server-Sent Events: `log` lines, then `done` (outcome) or `error`", content_type = "text/event-stream", body = String)))]
async fn execute(
    State(state): State<ApiState>,
    Path((view, name)): Path<(String, String)>,
    Query(target): Query<Target>,
    Json(values): Json<Values>,
) -> impl IntoResponse {
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    tokio::task::spawn_blocking(move || {
        let run = || -> Result<_, ApiError> {
            let r = resolve(&state, &view, &target)?;
            let walk = work::walk(r.page.rows, &target.path()?, r.base, false)?;
            let spec = work::prepare(&walk.actions, &name, || {
                work::ctx(&r.repo, &r.hosts, &r.store, &state.dir)
            })?;
            let (events, received) = std::sync::mpsc::channel();
            let forward_tx = tx.clone();
            let forward = std::thread::spawn(move || {
                for event in received {
                    // The variant name is the single key of the externally tagged JSON.
                    let json = serde_json::to_value(&event).unwrap_or_default();
                    if let Some((name, data)) = json.as_object().and_then(|o| o.iter().next()) {
                        let _ = forward_tx.blocking_send(sse(name, data));
                    }
                }
            });
            let outcome = work::execute(&spec, &values, events);
            let _ = forward.join();
            Ok(outcome?)
        };
        let last = match run() {
            Ok(outcome) => sse("done", &outcome),
            Err(ApiError(_, error)) => sse("error", &error),
        };
        let _ = tx.blocking_send(last);
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    fn app() -> Router {
        router(ApiState {
            dir: std::env::temp_dir(),
        })
    }

    async fn body(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    const REPO: &str = "repo=https%3A%2F%2Fgithub.com%2Fteam%2Fapp";

    #[tokio::test]
    async fn overview_lists_rows_as_json() {
        let uri = format!("/work/overview?{REPO}");
        let response = app()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page: serde_json::Value = serde_json::from_str(&body(response).await).unwrap();
        assert_eq!(page["rows"][0]["key"], "overview:summary");
        assert_eq!(page["more"], false);
    }

    #[tokio::test]
    async fn unknown_view_is_not_found() {
        let response = app()
            .oneshot(Request::get("/work/nope").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn executing_an_unknown_action_streams_an_error_event() {
        let uri = format!("/work/overview/actions/Nope?{REPO}");
        let request = Request::post(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let response = app().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/event-stream"
        );
        let text = body(response).await;
        assert!(text.starts_with("event: error\n"), "{text}");
        assert!(text.contains("\"kind\":\"not_found\""), "{text}");
    }
}
