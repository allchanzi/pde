//! A live terminal over a WebSocket: what the TUI runs on your terminal to open a
//! project or worktree (`projects open`) or attach a tmux/zellij session, run here
//! in a PTY. Server → client: terminal output as binary frames, `{"End":null}` when
//! it exits. Client → server: keys as binary frames, `{"Resize":[rows,cols]}` as text.
//! Closing the socket ends only the attached client: the session keeps running.

use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::Arc,
};

use anyhow::Context;
use axum::{
    extract::{
        Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::Deserialize;
use workspace_core::{
    process::{ExternalCommand, check_arg},
    workspace,
};

use crate::{ApiResult, blocking};

#[derive(Deserialize)]
pub(crate) struct Target {
    project: Option<String>,
    branch: Option<String>,
    session: Option<String>,
}

#[derive(Deserialize)]
enum Control {
    Resize(u16, u16),
}

/// The command for `target`: only an existing session or a registered project.
fn command(target: Target) -> anyhow::Result<ExternalCommand> {
    if let Some(name) = target.session {
        let session =
            workspace::find_session(&name).with_context(|| format!("no session {name}"))?;
        return Ok(workspace::attach_session_command(&session));
    }
    let slug = target.project.context("send project or session")?;
    workspace::find_project(check_arg("Project", &slug)?)?;
    let branch = target
        .branch
        .as_deref()
        .map(|b| check_arg("Branch", b))
        .transpose()?;
    Ok(workspace::open_project_command(&slug, branch))
}

/// WebSocket to a terminal opening `project` (with `branch`: its worktree) or attaching `session`.
#[utoipa::path(get, path = "/terminal", params(
    ("project" = Option<String>, Query), ("branch" = Option<String>, Query), ("session" = Option<String>, Query),
), responses((status = 101, description = "Switching to the WebSocket protocol"), (status = 400, description = "Unknown project or session")))]
pub(crate) async fn terminal(
    State(root): State<Arc<PathBuf>>,
    Query(target): Query<Target>,
    upgrade: WebSocketUpgrade,
) -> ApiResult<Response> {
    let command = blocking(move || command(target)).await?;
    let mut builder = CommandBuilder::new(command.script_path(&root));
    builder.args(command.args());
    builder.env("TERM", "xterm-256color");
    // A server started inside a multiplexer must not make the client think it is nested.
    for name in [
        "ZELLIJ",
        "ZELLIJ_SESSION_NAME",
        "ZELLIJ_PANE_ID",
        "TMUX",
        "TMUX_PANE",
    ] {
        builder.env_remove(name);
    }
    if let Some(home) = std::env::var_os("HOME") {
        builder.cwd(home);
    }
    Ok(upgrade.on_upgrade(move |ws| async move {
        if let Err(error) = bridge(ws, builder).await {
            eprintln!("workspace terminal: {error:#}");
        }
    }))
}

async fn bridge(mut ws: WebSocket, command: CommandBuilder) -> anyhow::Result<()> {
    let size = PtySize {
        rows: 24,
        cols: 80,
        ..Default::default()
    };
    let pair = native_pty_system().openpty(size)?;
    let mut child = pair.slave.spawn_command(command)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let (sender, mut output) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buffer = [0; 16384];
        while let Ok(n @ 1..) = reader.read(&mut buffer) {
            if sender.blocking_send(buffer[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    loop {
        tokio::select! {
            bytes = output.recv() => {
                let Some(bytes) = bytes else {
                    let _ = ws.send(Message::Text(r#"{"End":null}"#.into())).await;
                    break;
                };
                if ws.send(Message::Binary(bytes.into())).await.is_err() {
                    break;
                }
            }
            message = ws.recv() => match message {
                Some(Ok(Message::Binary(keys))) => writer.write_all(&keys)?,
                Some(Ok(Message::Text(text))) => {
                    if let Ok(Control::Resize(rows, cols)) = serde_json::from_str(&text) {
                        pair.master.resize(PtySize { rows, cols, ..Default::default() })?;
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => break,
            }
        }
    }
    // Ending the client detaches it; tmux and zellij keep the session.
    let _ = child.kill();
    drop(pair.master);
    tokio::task::spawn_blocking(move || child.wait()).await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_targets_and_no_option_like_values() {
        let target = |project: &str, branch: Option<&str>| Target {
            project: Some(project.into()),
            branch: branch.map(Into::into),
            session: None,
        };
        assert!(
            command(Target {
                project: None,
                branch: None,
                session: None
            })
            .is_err()
        );
        assert!(command(target("-x", None)).is_err());
        assert!(
            command(Target {
                project: None,
                branch: None,
                session: Some("no-such-session-here".into())
            })
            .is_err()
        );
        assert_eq!(
            serde_json::from_str::<Control>(r#"{"Resize":[30,100]}"#)
                .ok()
                .map(|Control::Resize(r, c)| (r, c)),
            Some((30, 100))
        );
    }
}
