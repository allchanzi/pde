//! HTTP API: live agent sessions (list, attach over a WebSocket) and the design
//! workflow stored on disk (JSON reads and actions, Server-Sent Events for job
//! and task progress).
//!
//! Serve it wrapped in `server_kit::protect`, which requires the PDE API token. Every workflow action that
//! uses provider allowance or changes files takes `"confirm": true`, like the
//! TUI asks before it.
mod sessions;

use agents_core::{
    contracts::workflow::JobEvent,
    workflow::{FindingChange, Runner, roles},
};
use axum::{
    Json, Router,
    extract::{Path, State as Extract},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

const TICK: Duration = Duration::from_millis(100);

/// The open workflow and every job event of this process.
#[derive(Clone)]
pub struct State {
    pub runner: Arc<Mutex<Runner>>,
    events: broadcast::Sender<JobEvent>,
}

impl State {
    /// Own `runner` and record its jobs in the background, streamed or not.
    pub fn new(runner: Runner) -> Self {
        let state = Self {
            runner: Arc::new(Mutex::new(runner)),
            events: broadcast::channel(1024).0,
        };
        let runner = Arc::downgrade(&state.runner);
        let events = state.events.clone();
        std::thread::spawn(move || {
            while let Some(runner) = runner.upgrade() {
                let result = lock(&runner).step(|event| {
                    let _ = events.send(event.clone());
                });
                if let Err(error) = result {
                    eprintln!("fleetui: {error}");
                }
                drop(runner);
                std::thread::sleep(TICK);
            }
        });
        state
    }
    fn lock(&self) -> MutexGuard<'_, Runner> {
        lock(&self.runner)
    }
}

fn lock(runner: &Mutex<Runner>) -> MutexGuard<'_, Runner> {
    runner.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sessions from the journals in `sessions`; the workflow routes only with `workflow`,
/// which is absent while another Fleetui has the project open.
pub fn router(workflow: Option<State>, sessions: std::path::PathBuf) -> Router {
    let mut app = sessions::routes(sessions);
    if let Some(state) = workflow {
        app = app.merge(workflow_routes(state));
    }
    app
}

/// Sessions always, and the workflow of `project` unless another Fleetui has it
/// open. Ctrl+C or SIGTERM then stops this process's jobs and records how they ended.
pub fn for_project(project: &std::path::Path) -> agents_core::Result<Router> {
    let sessions = agents_core::features::agent_session::state_directory()?;
    let workflow = match Runner::open(project) {
        Ok(runner) => {
            let state = State::new(runner);
            let runner = Arc::clone(&state.runner);
            let mut signals = signal_hook::iterator::Signals::new([
                signal_hook::consts::SIGINT,
                signal_hook::consts::SIGTERM,
            ])?;
            std::thread::spawn(move || {
                if signals.forever().next().is_some() {
                    lock(&runner).shutdown();
                    std::process::exit(130);
                }
            });
            Some(state)
        }
        Err(error) => {
            eprintln!("fleetui: workflow routes unavailable ({error}); serving sessions only");
            None
        }
    };
    Ok(router(workflow, sessions))
}

fn workflow_routes(state: State) -> Router {
    Router::new()
        .route("/workflow", get(show))
        .route("/workflow/revisions/{number}", get(revision))
        .route("/workflow/events", get(observe))
        .route("/roles", get(list_roles))
        .route("/workflow/brief", post(brief))
        .route("/workflow/import", post(import))
        .route("/workflow/draft", post(draft))
        .route("/workflow/answers", post(answers))
        .route("/workflow/review", post(review))
        .route("/workflow/retry", post(retry))
        .route("/workflow/stop", post(stop))
        .route("/workflow/findings/{id}", post(finding))
        .route("/workflow/revise", post(revise))
        .route("/workflow/feedback/export", post(export_feedback))
        .route("/workflow/write", post(write))
        .route("/workflow/accept-risks", post(accept_risks))
        .route("/workflow/approve", post(approve))
        .route("/workflow/plan", post(plan))
        .route("/workflow/tasks/{number}/{action}", post(task))
        .with_state(state)
}

type Reply = Result<Response, (StatusCode, Json<Value>)>;

fn fail(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": error.to_string() })),
    )
}

fn ok(value: impl Serialize) -> Reply {
    Ok(Json(value).into_response())
}

fn confirmed(confirm: bool, what: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if confirm {
        Ok(())
    } else {
        Err(fail(format!("Send \"confirm\": true: {what}.")))
    }
}

const ALLOWANCE: &str = "this starts provider jobs that use your allowance";

#[derive(Deserialize)]
struct Confirm {
    #[serde(default)]
    confirm: bool,
}

/// Name and JSON of an externally tagged event: `{"started": {...}}`.
fn sse(event: &impl Serialize) -> Event {
    let value = serde_json::to_value(event).unwrap_or(Value::Null);
    let (name, data) = match value {
        Value::Object(map) if map.len() == 1 => map.into_iter().next().unwrap(),
        other => ("event".to_owned(), other),
    };
    Event::default().event(name).data(data.to_string())
}

/// Run `op`, then stream job events until this process has no active job.
/// Ends with `done` (the saved workflow) or `error`.
fn stream(
    state: State,
    op: impl FnOnce(&mut Runner) -> Result<(), String> + Send + 'static,
) -> Response {
    let (sender, receiver) = mpsc::channel::<Result<Event, std::convert::Infallible>>(64);
    tokio::task::spawn_blocking(move || {
        let send = |event: Event| sender.blocking_send(Ok(event)).is_ok();
        let mut events = state.events.subscribe();
        let started = {
            let mut runner = state.lock();
            op(&mut runner).and_then(|()| {
                runner.step(|event| {
                    let _ = state.events.send(event.clone());
                })
            })
        };
        if let Err(error) = started {
            send(sse(&json!({ "error": { "error": error } })));
            return;
        }
        loop {
            let active = state.lock().active();
            loop {
                match events.try_recv() {
                    Ok(event) if !send(sse(&event)) => return,
                    Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
            if !active {
                let workflow = state.lock().engine.workflow.clone();
                send(sse(&json!({ "done": { "workflow": workflow } })));
                return;
            }
            if sender.is_closed() {
                return;
            }
            std::thread::sleep(TICK);
        }
    });
    Sse::new(ReceiverStream::new(receiver))
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn show(Extract(state): Extract<State>) -> Reply {
    let runner = state.lock();
    let engine = &runner.engine;
    ok(json!({
        "workflow": engine.workflow,
        "load_error": engine.load_error,
        "active": runner.active(),
    }))
}

async fn revision(Extract(state): Extract<State>, Path(number): Path<u32>) -> Reply {
    let text = state.lock().engine.revision_text(number).map_err(fail)?;
    ok(json!({ "number": number, "text": text }))
}

async fn list_roles(Extract(state): Extract<State>) -> Reply {
    let project = state.lock().engine.store.project().to_path_buf();
    ok(roles::load(&project).map_err(fail)?)
}

async fn observe(Extract(state): Extract<State>) -> impl IntoResponse {
    stream(state, |_| Ok(()))
}

#[derive(Deserialize)]
struct Brief {
    brief: String,
    #[serde(default)]
    document: String,
    #[serde(default)]
    evidence: String,
    #[serde(default)]
    confirm: bool,
}

/// Save a brief; it creates the document skeleton in the project.
async fn brief(Extract(state): Extract<State>, Json(body): Json<Brief>) -> Reply {
    confirmed(body.confirm, "this creates the document in the project")?;
    let mut runner = state.lock();
    let engine = &mut runner.engine;
    engine
        .create_brief(&body.brief, &body.document, &body.evidence)
        .map_err(fail)?;
    ok(json!({ "workflow": engine.workflow }))
}

#[derive(Deserialize)]
struct Import {
    document: String,
    #[serde(default)]
    evidence: String,
}

/// Import an existing document as v1; the original file is not changed.
async fn import(Extract(state): Extract<State>, Json(body): Json<Import>) -> Reply {
    let mut runner = state.lock();
    let engine = &mut runner.engine;
    engine
        .import(&body.document, &body.evidence)
        .map_err(fail)?;
    ok(json!({ "workflow": engine.workflow }))
}

async fn draft(Extract(state): Extract<State>, Json(body): Json<Confirm>) -> Reply {
    confirmed(body.confirm, ALLOWANCE)?;
    Ok(stream(state, |r| r.engine.start_author(None)).into_response())
}

#[derive(Deserialize)]
struct Answers {
    answers: Vec<String>,
    #[serde(default)]
    confirm: bool,
}

async fn answers(Extract(state): Extract<State>, Json(body): Json<Answers>) -> Reply {
    confirmed(body.confirm, ALLOWANCE)?;
    Ok(stream(state, move |r| r.answer(&body.answers)).into_response())
}

async fn review(Extract(state): Extract<State>, Json(body): Json<Confirm>) -> Reply {
    confirmed(body.confirm, ALLOWANCE)?;
    Ok(stream(state, |r| r.engine.start_review()).into_response())
}

#[derive(Deserialize)]
struct Retry {
    attempt: String,
    #[serde(default)]
    confirm: bool,
}

async fn retry(Extract(state): Extract<State>, Json(body): Json<Retry>) -> Reply {
    confirmed(body.confirm, ALLOWANCE)?;
    Ok(stream(state, move |r| r.engine.retry(&body.attempt)).into_response())
}

/// Stop the running author job, else the running review.
async fn stop(Extract(state): Extract<State>) -> Reply {
    let mut runner = state.lock();
    runner.stop().map_err(fail)?;
    runner.step(|_| {}).map_err(fail)?;
    ok(json!({ "stopping": true }))
}

async fn finding(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
    Json(change): Json<FindingChange>,
) -> Reply {
    let mut runner = state.lock();
    runner.change_finding(&id, &change).map_err(fail)?;
    let workflow = runner.engine.wf().map_err(fail)?;
    ok(workflow.findings.iter().find(|f| f.id == id))
}

#[derive(Deserialize)]
struct Request {
    request: String,
    #[serde(default)]
    confirm: bool,
}

/// Send the decided findings and `request` to the author for a revision.
async fn revise(Extract(state): Extract<State>, Json(body): Json<Request>) -> Reply {
    confirmed(body.confirm, ALLOWANCE)?;
    Ok(stream(state, move |r| r.engine.submit_feedback(&body.request)).into_response())
}

/// Save the feedback without sending it; the reply names the file.
async fn export_feedback(Extract(state): Extract<State>, Json(body): Json<Request>) -> Reply {
    let path = state
        .lock()
        .engine
        .export_feedback(&body.request)
        .map_err(fail)?;
    ok(json!({ "path": path }))
}

async fn write(Extract(state): Extract<State>, Json(body): Json<Confirm>) -> Reply {
    confirmed(body.confirm, "this writes the working document")?;
    state.lock().engine.write_latest().map_err(fail)?;
    ok(json!({ "written": true }))
}

async fn accept_risks(Extract(state): Extract<State>, Json(body): Json<Confirm>) -> Reply {
    confirmed(body.confirm, "this accepts the blocking findings as risks")?;
    state.lock().engine.accept_risks().map_err(fail)?;
    ok(json!({ "accepted": true }))
}

async fn approve(Extract(state): Extract<State>, Json(body): Json<Confirm>) -> Reply {
    confirmed(body.confirm, "this approves the latest revision")?;
    let revision = state.lock().engine.approve().map_err(fail)?;
    ok(json!({ "revision": revision }))
}

async fn plan(Extract(state): Extract<State>, Json(body): Json<Confirm>) -> Reply {
    confirmed(body.confirm, ALLOWANCE)?;
    Ok(stream(state, |r| r.engine.plan_tasks()).into_response())
}

/// `run`, `merge` and `discard` stream the task's progress; `stop` replies at once.
async fn task(
    Extract(state): Extract<State>,
    Path((number, action)): Path<(u32, String)>,
    Json(body): Json<Confirm>,
) -> Reply {
    let op: fn(&mut Runner, u32) -> Result<(), String> = match action.as_str() {
        "stop" => {
            let mut runner = state.lock();
            runner.engine.stop_task(number).map_err(fail)?;
            runner.step(|_| {}).map_err(fail)?;
            return ok(json!({ "stopping": number }));
        }
        "run" => {
            confirmed(
                body.confirm,
                "this runs an agent and the task's checks in a worktree",
            )?;
            |r, n| r.engine.run_task(n)
        }
        "merge" => {
            confirmed(body.confirm, "this merges the task into your checkout")?;
            |r, n| r.engine.merge_task(n)
        }
        "discard" => {
            confirmed(body.confirm, "this deletes the task's worktree and branch")?;
            |r, n| r.engine.discard_task(n)
        }
        _ => return Err(fail(format!("Unknown task action {action}."))),
    };
    Ok(stream(state, move |r| op(r, number)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agents_core::features::design_workflow::store::Temp;
    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn app() -> (Router, Temp, Temp) {
        let (state, project) = (Temp::new("api-state"), Temp::new("api-project"));
        std::fs::write(project.0.join("plan.md"), "# Plan\n").unwrap();
        let runner = Runner::open_in(&state.0, &project.0, "fake-codex".into()).unwrap();
        let app = server_kit::protect(router(Some(State::new(runner)), state.0.clone()), TOKEN);
        (app, state, project)
    }

    async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (u16, String) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let body = body.map_or(Body::empty(), |b| Body::from(b.to_string()));
        let response = app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn json_reads_actions_and_confirmation() {
        let (app, _state, _project) = app();
        let (status, body) = call(&app, "GET", "/workflow", None).await;
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["workflow"],
            Value::Null
        );
        let (status, body) = call(
            &app,
            "POST",
            "/workflow/import",
            Some(json!({"document": "plan.md"})),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let (_, body) = call(&app, "GET", "/workflow/revisions/1", None).await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["text"],
            "# Plan\n"
        );
        let (status, body) = call(&app, "POST", "/workflow/review", Some(json!({}))).await;
        assert_eq!(status, 400);
        assert!(body.contains("confirm"), "{body}");
        let (status, _) = call(&app, "POST", "/workflow/tasks/1/merge", Some(json!({}))).await;
        assert_eq!(status, 400);
        // Writes without a JSON body are refused by the local guard.
        let (status, _) = call(&app, "POST", "/workflow/stop", None).await;
        assert_eq!(status, 415);
        let (status, body) = call(&app, "GET", "/roles", None).await;
        assert_eq!(status, 200);
        assert!(body.contains("reviewers"), "{body}");
    }

    #[tokio::test]
    async fn events_end_with_done_when_no_job_runs() {
        let (app, _state, _project) = app();
        let (status, body) = call(&app, "GET", "/workflow/events", None).await;
        assert_eq!(status, 200);
        assert!(
            body.starts_with("event: done\ndata: {\"workflow\":null}"),
            "{body}"
        );
    }
}
