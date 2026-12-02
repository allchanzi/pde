//! A live terminal over a WebSocket: what the TUI runs on your terminal to open a
//! project or worktree (`projects open`) or attach a tmux/zellij session, or one tab
//! of the project's layout (`nvim .`, `lazygit`) in its directory, run here in a PTY.
//! Server → client: terminal output as binary frames, `{"End":null}` when it exits.
//! Client → server: keys as binary frames, `{"Resize":[rows,cols]}` as text.
//! Closing the socket ends only the attached client: a tmux/zellij session keeps running.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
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
    tab: Option<String>,
}

#[derive(Deserialize)]
enum Control {
    Resize(u16, u16),
}

/// The command for `target`: only an existing session, a registered project or one of its layout's tabs.
fn command(root: &Path, target: Target) -> anyhow::Result<CommandBuilder> {
    let external = |command: ExternalCommand| {
        let mut builder = CommandBuilder::new(command.script_path(root));
        builder.args(command.args());
        if let Some(home) = std::env::var_os("HOME") {
            builder.cwd(home);
        }
        builder
    };
    if let Some(name) = target.session {
        let session =
            workspace::find_session(&name).with_context(|| format!("no session {name}"))?;
        return Ok(external(workspace::attach_session_command(&session)));
    }
    let slug = target.project.context("send project or session")?;
    let project = workspace::find_project(check_arg("Project", &slug)?)?;
    if let Some(name) = target.tab {
        let tab = workspace::project_tabs(root, &slug)?
            .into_iter()
            .find(|t| t.name == name)
            .with_context(|| format!("no tab {name} in {slug}"))?;
        let mut builder = match tab.argv.as_deref() {
            Some([program, args @ ..]) => {
                let mut builder = CommandBuilder::new(program);
                builder.args(args);
                builder
            }
            _ => {
                let mut shell =
                    CommandBuilder::new(std::env::var_os("SHELL").unwrap_or("sh".into()));
                shell.arg("-l");
                shell
            }
        };
        builder.cwd(&project.path);
        return Ok(builder);
    }
    let branch = target
        .branch
        .as_deref()
        .map(|b| check_arg("Branch", b))
        .transpose()?;
    Ok(external(workspace::open_project_command(&slug, branch)))
}

/// WebSocket to a terminal opening `project` (with `branch`: its worktree; with `tab`: that tab
/// of its layout in its directory) or attaching `session`.
#[utoipa::path(get, path = "/terminal", params(
    ("project" = Option<String>, Query), ("branch" = Option<String>, Query), ("session" = Option<String>, Query),
    ("tab" = Option<String>, Query),
), responses((status = 101, description = "Switching to the WebSocket protocol"), (status = 400, description = "Unknown project, tab or session")))]
pub(crate) async fn terminal(
    State(root): State<Arc<PathBuf>>,
    Query(target): Query<Target>,
    upgrade: WebSocketUpgrade,
) -> ApiResult<Response> {
    let mut builder = blocking(move || command(&root, target)).await?;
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
        let root = Path::new("/nonexistent");
        let target = |project: Option<&str>, session: Option<&str>| Target {
            project: project.map(Into::into),
            branch: None,
            session: session.map(Into::into),
            tab: None,
        };
        assert!(command(root, target(None, None)).is_err());
        assert!(command(root, target(Some("-x"), None)).is_err());
        assert!(command(root, target(None, Some("no-such-session-here"))).is_err());
        let resize = serde_json::from_str::<Control>(r#"{"Resize":[30,100]}"#);
        assert!(matches!(resize, Ok(Control::Resize(30, 100))));
    }
}
