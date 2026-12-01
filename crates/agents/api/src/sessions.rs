//! Live agent sessions: list them, and attach over a WebSocket to the session's
//! supervisor. The supervisor protocol passes through as JSON text frames, except
//! terminal output, which goes as binary frames (raw bytes for a terminal emulator).
//! A client sends keys as binary frames and `{"Resize":[rows,cols]}` or `"Stop"` as text.
use agents_core::{
    contracts::transport::{Control, Event, PROTOCOL},
    features::agent_session,
};
use axum::{
    Json, Router,
    extract::{
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};
use utoipa_axum::{router::OpenApiRouter, routes};

fn api() -> OpenApiRouter<Arc<PathBuf>> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(attach))
}

pub fn routes(directory: PathBuf) -> Router {
    api().with_state(Arc::new(directory)).split_for_parts().0
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    api().split_for_parts().1
}

/// Recorded sessions, newest first, and whether each one still runs.
#[utoipa::path(get, path = "/sessions", responses((status = 200, description = "JSON", body = Object)))]
async fn list(State(directory): State<Arc<PathBuf>>) -> Response {
    Json(agent_session::list(&directory, 100)).into_response()
}

/// WebSocket to a running session. Server → client: terminal output as binary
/// frames, everything else as JSON text frames (`Welcome`, `Snapshot`, `Size`,
/// `Clients`, `Observed`, `End`). Client → server: keys as binary frames,
/// `{"Resize":[rows,cols]}` or `"Stop"` as text. Closing only detaches.
#[utoipa::path(get, path = "/sessions/{id}/attach", params(("id" = String, Path)), responses((status = 101, description = "Switching to the WebSocket protocol"), (status = 404, description = "The session is not running")))]
async fn attach(
    State(directory): State<Arc<PathBuf>>,
    Path(id): Path<String>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let socket = match agent_session::socket(&directory, &id) {
        Ok(socket) => socket,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": error.to_string()})),
            )
                .into_response();
        }
    };
    let stream = match UnixStream::connect(&socket).await {
        Ok(stream) => stream,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "the session is not running"})),
            )
                .into_response();
        }
    };
    upgrade.on_upgrade(move |ws| async move {
        if let Err(error) = bridge(ws, stream).await {
            eprintln!("fleetui: session {id}: {error}");
        }
    })
}

fn line(control: &Control) -> serde_json::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(control)?;
    bytes.push(b'\n');
    Ok(bytes)
}

async fn bridge(
    mut ws: WebSocket,
    stream: UnixStream,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (read, mut write) = stream.into_split();
    write
        .write_all(&line(&Control::Hello { protocol: PROTOCOL })?)
        .await?;
    let mut lines = BufReader::new(read).lines();
    loop {
        tokio::select! {
            supervisor = lines.next_line() => {
                let Some(text) = supervisor? else { break };
                let message = match serde_json::from_str::<Event>(&text) {
                    Ok(Event::Output(bytes)) => Message::Binary(bytes.into()),
                    _ => Message::Text(text.into()),
                };
                if ws.send(message).await.is_err() {
                    break;
                }
            }
            client = ws.recv() => {
                let control = match client {
                    Some(Ok(Message::Binary(bytes))) => Control::Input(bytes.to_vec()),
                    Some(Ok(Message::Text(text))) => match serde_json::from_str::<Control>(&text) {
                        Ok(control @ (Control::Input(_) | Control::Resize(..) | Control::Stop)) => control,
                        _ => {
                            let error = json!({"Error": "send Input, Resize or Stop"}).to_string();
                            ws.send(Message::Text(error.into())).await?;
                            continue;
                        }
                    },
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    // Closing the page only detaches; the session keeps running.
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                };
                write.write_all(&line(&control)?).await?;
            }
        }
    }
    Ok(())
}
