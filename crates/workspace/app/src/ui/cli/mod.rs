use std::{net::SocketAddr, path::Path, path::PathBuf};

use anyhow::{Result, anyhow};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use workspace_core::{
    Event,
    create_project::{self, NewProject, PRESETS},
    process::{self, ExternalCommand, check_arg},
    workspace, worktree,
};

#[derive(Parser, Debug)]
#[command(name = "pde-tui", version, about = "Terminal UI for PDE")]
pub struct Args {
    /// PDE repository root. Defaults to $PDE_ROOT or auto-detection.
    #[arg(long, env = "PDE_ROOT", global = true)]
    pub root: Option<PathBuf>,
    /// Print JSON (JSON lines for commands that stream progress).
    #[arg(long, global = true)]
    pub json: bool,
    /// Without a command the terminal UI opens.
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum Command {
    /// List registered projects
    Projects,
    /// Show a project with its workspaces and sessions
    Show { slug: String },
    /// List active tmux and zellij sessions
    Sessions,
    /// List the branches of a project's repository
    Branches { slug: String },
    /// List the layout presets a project can be created from
    Presets,
    /// Register a new project from a layout preset
    Create {
        #[arg(long)]
        name: String,
        /// Defaults to $PDE_PROJECTS_DIR/<slug>
        #[arg(long)]
        path: Option<String>,
        /// Defaults to main
        #[arg(long)]
        base_branch: Option<String>,
        /// tmux or zellij; defaults to the first installed
        #[arg(long)]
        multiplexer: Option<String>,
        #[arg(long = "capability")]
        capabilities: Vec<String>,
        #[arg(long, default_value = PRESETS[0])]
        preset: String,
    },
    /// Open a project, a branch's worktree, or create a worktree with --new
    Open {
        slug: String,
        #[arg(short, long)]
        branch: Option<String>,
        /// Name of a new branch whose worktree is created from --branch
        #[arg(long, requires = "branch")]
        new: Option<String>,
    },
    /// Attach to an active tmux or zellij session
    Attach { session: String },
    /// Remove a project from the registry; its files stay on disk
    DeleteProject { slug: String },
    /// Delete a project's worktree; uncommitted changes are lost
    DeleteWorktree { slug: String, branch: String },
    /// Kill an active tmux or zellij session
    KillSession { session: String },
    /// Update PDE, rtui and pantsui
    Update,
    /// Serve the HTTP API (JSON and SSE) on localhost; needs the token in ~/.local/state/pde/api-token.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7878")]
        addr: SocketAddr,
    },
}

pub fn run(root: &Path, command: Command, json: bool) -> Result<()> {
    match command {
        Command::Projects => {
            let projects = workspace::load_projects()?;
            print(json, &projects, || {
                for project in &projects {
                    println!("{}\t{}\t{}", project.slug, project.name, project.path);
                }
            })
        }
        Command::Show { slug } => {
            let detail = workspace::inspect_project(root, check_arg("Project", &slug)?)?;
            print(json, &detail, || {
                let project = &detail.project;
                println!(
                    "Name: {}\nSlug: {}\nPath: {}",
                    project.name, project.slug, project.path
                );
                println!(
                    "Base branch: {}",
                    project.base_branch.as_deref().unwrap_or("main")
                );
                println!(
                    "Layout: {}",
                    project.layout_variant.as_deref().unwrap_or("default")
                );
                for row in &detail.rows {
                    println!(
                        "{} ({})\t{}\t{}",
                        row.label,
                        row.kind,
                        row.branch.as_deref().unwrap_or("-"),
                        row.path
                    );
                }
            })
        }
        Command::Sessions => {
            let sessions = workspace::load_global_sessions();
            print(json, &sessions, || {
                for session in &sessions {
                    println!("{:?}\t{}", session.backend, session.session);
                }
            })
        }
        Command::Branches { slug } => {
            let project = workspace::find_project(&slug)?;
            let branches = worktree::list_branches(Path::new(&project.path))?;
            print(json, &branches, || {
                branches.iter().for_each(|branch| println!("{branch}"))
            })
        }
        Command::Presets => print(json, &PRESETS, || {
            PRESETS.iter().for_each(|preset| println!("{preset}"))
        }),
        Command::Create {
            name,
            path,
            base_branch,
            multiplexer,
            capabilities,
            preset,
        } => {
            let spec = create_project::spec_from_preset(NewProject {
                name,
                path,
                base_branch,
                multiplexer,
                capabilities,
                preset,
            })?;
            let slug =
                create_project::create_project(root, &spec, |event| print_event(json, &event));
            finish(json, slug.map(|slug| json!({ "slug": slug })))
        }
        Command::Open { slug, branch, new } => {
            check_arg("Project", &slug)?;
            let command = match branch {
                Some(branch) => {
                    let project = workspace::find_project(&slug)?;
                    worktree::check_open(Path::new(&project.path), &branch, new.as_deref())?;
                    worktree::open_command(&slug, &branch, new.as_deref())
                }
                None => workspace::open_project_command(&slug, None),
            };
            interactive(root, &command)
        }
        Command::Attach { session } => {
            let session = workspace::find_session(&session)
                .ok_or_else(|| anyhow!("No active session named {session}"))?;
            interactive(root, &workspace::attach_session_command(&session))
        }
        Command::DeleteProject { slug } => streamed(
            root,
            &workspace::delete_project_command(check_arg("Project", &slug)?),
            json,
        ),
        Command::DeleteWorktree { slug, branch } => streamed(
            root,
            &workspace::delete_worktree_command(
                check_arg("Project", &slug)?,
                check_arg("Branch", &branch)?,
            ),
            json,
        ),
        Command::KillSession { session } => {
            let session = workspace::find_session(&session)
                .ok_or_else(|| anyhow!("No active session named {session}"))?;
            streamed(root, &workspace::kill_session_command(&session), json)
        }
        Command::Update => streamed(root, &workspace::update_command(), json),
        Command::Serve { addr } => tokio::runtime::Runtime::new()?.block_on(async {
            let listener = tokio::net::TcpListener::bind(addr).await?;
            let (token, path) = server_kit::token()?;
            eprintln!(
                "Serving the PDE API on http://{addr}; token in {}",
                path.display()
            );
            let app = workspace_api::router(root.to_path_buf());
            axum::serve(listener, server_kit::protect(app, &token)).await?;
            Ok(())
        }),
    }
}

fn print<T: serde::Serialize>(json: bool, value: &T, human: impl FnOnce()) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        human();
    }
    Ok(())
}

/// Opening and attaching take over the terminal, as they do from the TUI.
fn interactive(root: &Path, command: &ExternalCommand) -> Result<()> {
    let status = process::run(root, command)?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("Command exited with status: {status}"))
    }
}

fn streamed(root: &Path, command: &ExternalCommand, json: bool) -> Result<()> {
    let status = process::run_streaming(root, command, |event| print_event(json, &event))?;
    finish(
        json,
        if status.success() {
            Ok(json!({ "success": true }))
        } else {
            Err(anyhow!("Command exited with status: {status}"))
        },
    )
}

fn print_event(json: bool, event: &Event) {
    match event {
        _ if json => println!("{}", serde_json::to_string(event).unwrap_or_default()),
        Event::Step { message } => println!("==> {message}"),
        Event::Output {
            line,
            stderr: false,
        } => println!("{line}"),
        Event::Output { line, stderr: true } => eprintln!("{line}"),
    }
}

fn finish(json: bool, result: Result<Value>) -> Result<()> {
    match result {
        Ok(value) if json => {
            println!("{}", json!({ "event": "done", "data": value }));
            Ok(())
        }
        Ok(Value::Object(fields)) if fields.contains_key("slug") => {
            println!("Done: {}", fields["slug"].as_str().unwrap_or_default());
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(error) => {
            if json {
                println!(
                    "{}",
                    json!({ "event": "error", "message": format!("{error:#}") })
                );
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_arguments_open_the_tui_and_subcommands_parse() {
        let args = Args::try_parse_from(["pde-tui", "--root", "/srv/pde"]).unwrap();
        assert_eq!(args.command, None);
        assert_eq!(args.root, Some(PathBuf::from("/srv/pde")));
        let args = Args::try_parse_from([
            "pde-tui",
            "create",
            "--name",
            "Demo",
            "--capability",
            "rtui",
            "--preset",
            "full-development",
            "--json",
        ])
        .unwrap();
        assert!(args.json);
        assert_eq!(
            args.command,
            Some(Command::Create {
                name: "Demo".into(),
                path: None,
                base_branch: None,
                multiplexer: None,
                capabilities: vec!["rtui".into()],
                preset: "full-development".into(),
            })
        );
        assert!(Args::try_parse_from(["pde-tui", "open", "demo", "--new", "x"]).is_err());
        let Some(Command::Serve { addr }) =
            Args::try_parse_from(["pde-tui", "serve"]).unwrap().command
        else {
            panic!("expected serve");
        };
        assert!(addr.ip().is_loopback());
    }
}
