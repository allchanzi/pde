//! HTTP front end over `pantsui-core`: JSON for reads, SSE for runs.
//!
//! Only Pants goals reported by `pants help-all` and target addresses are accepted;
//! nothing here runs any other command.

use std::{convert::Infallible, sync::Arc};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
};
use pants_core::{
    features::{goal::model::GoalKind, run::model::RunEvent, version::data},
    shared::pants::{
        client::PantsClient,
        commands::check_specs,
        errors::{PantsCommandError, PantsResult},
    },
};
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::ReceiverStream;
use utoipa_axum::{router::OpenApiRouter, routes};

type AppState = Arc<PantsClient>;
type EventStream = Sse<ReceiverStream<Result<Event, Infallible>>>;

fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(goals))
        .routes(routes!(run_goal))
        .routes(routes!(version))
        .routes(routes!(targets))
        .routes(routes!(refresh_targets))
        .routes(routes!(affected))
        .routes(routes!(dependencies))
        .routes(routes!(test_target))
        .routes(routes!(sub_projects))
}

pub fn router(client: PantsClient) -> Router {
    routes().with_state(Arc::new(client)).split_for_parts().0
}

/// The OpenAPI description of [`router`].
pub fn openapi() -> utoipa::openapi::OpenApi {
    routes().split_for_parts().1
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct SpecQuery {
    spec: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct TestRequest {
    spec: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct GoalRequest {
    goal: String,
    #[serde(default)]
    specs: Vec<String>,
    /// Mutating goals (fmt, tailor, …) need this, as the TUI asks before running them.
    #[serde(default)]
    confirm: bool,
}

#[utoipa::path(get, path = "/goals", responses((status = 200, description = "JSON", body = Object)))]
async fn goals(State(client): State<AppState>) -> Response {
    Json(client.goals()).into_response()
}

#[utoipa::path(get, path = "/version", responses((status = 200, description = "JSON", body = Object)))]
async fn version(State(client): State<AppState>) -> Response {
    blocking(move || {
        client
            .version_string()
            .map(|version| version.trim().to_string())
    })
    .await
}

#[utoipa::path(get, path = "/targets", responses((status = 200, description = "JSON", body = Object)))]
async fn targets(State(client): State<AppState>) -> Response {
    blocking(move || client.load_targets()).await
}

#[utoipa::path(post, path = "/targets/refresh", responses((status = 200, description = "JSON", body = Object)))]
async fn refresh_targets(State(client): State<AppState>) -> Response {
    blocking(move || client.refresh_targets()).await
}

#[utoipa::path(get, path = "/targets/affected", params(SpecQuery), responses((status = 200, description = "JSON", body = Object)))]
async fn affected(State(client): State<AppState>, Query(query): Query<SpecQuery>) -> Response {
    blocking(move || client.affected_python_tests(&query.spec)).await
}

/// Like the TUI's Dependencies section: a folder's own targets are left out.
#[utoipa::path(get, path = "/targets/dependencies", params(SpecQuery), responses((status = 200, description = "JSON", body = Object)))]
async fn dependencies(State(client): State<AppState>, Query(query): Query<SpecQuery>) -> Response {
    blocking(move || {
        client
            .dependencies(&query.spec)
            .map(|addresses| data::outside_scope(&query.spec, addresses))
    })
    .await
}

#[utoipa::path(get, path = "/sub-projects", responses((status = 200, description = "JSON", body = Object)))]
async fn sub_projects(State(client): State<AppState>) -> Response {
    blocking(move || {
        client.load_targets().map(|targets| {
            data::sub_projects(
                targets
                    .iter()
                    .map(|target| (target.address_path(), target.is_test)),
            )
        })
    })
    .await
}

#[utoipa::path(post, path = "/targets/test", request_body = TestRequest, responses((status = 200, description = "Server-Sent Events", content_type = "text/event-stream", body = String)))]
async fn test_target(State(client): State<AppState>, Json(request): Json<TestRequest>) -> Response {
    if let Err(error) = check_specs(&[&request.spec]) {
        return error_response(error);
    }
    stream(move |on_event| client.run_python_test_target_streaming(&request.spec, on_event))
        .into_response()
}

#[utoipa::path(post, path = "/goals/run", request_body = GoalRequest, responses((status = 200, description = "Server-Sent Events", content_type = "text/event-stream", body = String)))]
async fn run_goal(State(client): State<AppState>, Json(request): Json<GoalRequest>) -> Response {
    if let Err(error) = check_specs(&request.specs) {
        return error_response(error);
    }
    if !client.goals().iter().any(|goal| goal.name == request.goal) {
        return bad_request(format!(
            "`{}` is not a Pants goal of this repository",
            request.goal
        ));
    }
    match GoalKind::for_name(&request.goal) {
        GoalKind::Interactive => {
            return bad_request(format!(
                "`{}` needs a terminal; run it from the TUI or CLI",
                request.goal
            ));
        }
        GoalKind::Mutating if !request.confirm => {
            return bad_request(format!(
                "`{}` changes files; send \"confirm\": true",
                request.goal
            ));
        }
        _ => {}
    }
    stream(move |on_event| client.run_goal_streaming(&request.goal, &request.specs, on_event))
        .into_response()
}

/// Core is blocking (it runs `pants`), so it never runs on the async workers.
async fn blocking<T: Serialize + Send + 'static>(
    operation: impl FnOnce() -> PantsResult<T> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(operation).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => error_response(error),
        Err(error) => message(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

/// Forwards each `RunEvent` as an SSE event named after its variant; a failure to run ends
/// the stream with an `error` event, otherwise core's own `done` event ends it.
fn stream(
    operation: impl FnOnce(&mut dyn FnMut(RunEvent)) -> PantsResult<(bool, String, String)>
    + Send
    + 'static,
) -> EventStream {
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    tokio::task::spawn_blocking(move || {
        let send = |name: &'static str, data: String| {
            // A closed stream means the client left; the run still finishes and is cached.
            let _ = tx.blocking_send(Ok(Event::default().event(name).data(data)));
        };
        let result = operation(&mut |event| {
            send(
                event.name(),
                serde_json::to_string(&event).unwrap_or_default(),
            )
        });
        if let Err(error) = result {
            send(
                "error",
                serde_json::json!({ "message": error.to_string() }).to_string(),
            );
        }
    });
    Sse::new(ReceiverStream::new(rx))
}

fn error_response(error: PantsCommandError) -> Response {
    let status = match error {
        PantsCommandError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    message(status, error.to_string())
}

fn bad_request(text: String) -> Response {
    message(StatusCode::BAD_REQUEST, text)
}

fn message(status: StatusCode, text: String) -> Response {
    (status, Json(serde_json::json!({ "error": text }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use pants_core::shared::pants::models::PantsGoal;
    use tower::ServiceExt;

    fn app() -> Router {
        let goal = |name: &str| PantsGoal {
            name: name.into(),
            description: format!("{name} things"),
            flags: Vec::new(),
        };
        // The root does not exist, so any run fails at once without starting Pants.
        router(PantsClient::for_tests(
            "/nonexistent".into(),
            vec![goal("lint"), goal("fmt")],
        ))
    }

    async fn body(response: Response) -> String {
        String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap()
    }

    fn post(uri: &str, json: &str) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/json")
            .body(Body::from(json.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn goals_are_listed_as_json() {
        let response = app()
            .oneshot(Request::get("/goals").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let goals: serde_json::Value = serde_json::from_str(&body(response).await).unwrap();
        assert_eq!(goals[0]["name"], "lint");
        assert_eq!(goals[1]["description"], "fmt things");
    }

    #[tokio::test]
    async fn a_goal_run_streams_until_an_error_event() {
        let response = app()
            .oneshot(post("/goals/run", r#"{"goal":"lint","specs":["src::"]}"#))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let text = body(response).await;
        assert!(
            text.starts_with("event: error\ndata: {\"message\":"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn only_known_goals_addresses_and_confirmed_mutations_run() {
        for request in [
            r#"{"goal":"sh"}"#,
            r#"{"goal":"lint","specs":["--pants-config-files=x"]}"#,
            r#"{"goal":"fmt","specs":["src::"]}"#,
        ] {
            let response = app().oneshot(post("/goals/run", request)).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{request}");
        }
    }
}
