//! Subcommands: one per operation the TUI offers, printed for people or as JSON.

use std::{net::SocketAddr, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use pants_core::{
    features::{goal::model::GoalKind, run::model::RunEvent, version::data},
    shared::pants::{client::PantsClient, errors::PantsResult},
};
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(
    name = "pantsui",
    version,
    about = "Explore and run a Pants repository: TUI, CLI and HTTP API"
)]
pub struct Cli {
    /// Repository root; defaults to the current directory. Without a command, opens the TUI.
    pub root: Option<PathBuf>,
    /// Print JSON (one object per line while a run streams) instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List the goals `pants help-all` reports.
    Goals,
    /// Print the Pants version.
    Version,
    /// List all targets with their cached test status.
    Targets {
        /// Drop the target cache and list again.
        #[arg(long)]
        refresh: bool,
    },
    /// Tests affected by a target or folder (`dir::`).
    Affected { spec: String },
    /// What a target or folder depends on, without the folder's own targets.
    Deps { spec: String },
    /// The folders holding the targets, with target and test counts.
    SubProjects,
    /// Run `pants test <spec>` and stream its output.
    Test { spec: String },
    /// Run a goal on targets and stream its output.
    Goal {
        goal: String,
        specs: Vec<String>,
        /// Run a mutating goal (fmt, tailor, …) without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Serve the HTTP API (JSON and SSE) on localhost; needs the token in ~/.local/state/pde/api-token.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8484")]
        addr: SocketAddr,
    },
}

pub fn run(root: PathBuf, command: Command, json: bool) -> ExitCode {
    let client = PantsClient::new(root);
    let result = match command {
        Command::Goals => {
            let goals = client.goals();
            print(json, &goals, || {
                for goal in goals {
                    let summary = goal.description.lines().next().unwrap_or_default();
                    println!(
                        "{:<24} {:<11} {summary}",
                        goal.name,
                        GoalKind::for_name(&goal.name).label()
                    );
                }
            });
            Ok(true)
        }
        Command::Version => client.version_string().map(|version| {
            let version = version.trim();
            print(json, &version, || println!("{version}"));
            true
        }),
        Command::Targets { refresh } => if refresh {
            client.refresh_targets()
        } else {
            client.load_targets()
        }
        .map(|targets| {
            print(json, &targets, || {
                targets
                    .iter()
                    .for_each(|target| println!("{}", target.display_label()))
            });
            true
        }),
        Command::Affected { spec } => client.affected_python_tests(&spec).map(|targets| {
            print(json, &targets, || {
                targets
                    .iter()
                    .for_each(|target| println!("{}", target.spec))
            });
            true
        }),
        Command::Deps { spec } => client.dependencies(&spec).map(|addresses| {
            let addresses = data::outside_scope(&spec, addresses);
            print(json, &addresses, || {
                addresses.iter().for_each(|address| println!("{address}"))
            });
            true
        }),
        Command::SubProjects => client.load_targets().map(|targets| {
            let projects = data::sub_projects(
                targets
                    .iter()
                    .map(|target| (target.address_path(), target.is_test)),
            );
            print(json, &projects, || {
                for project in &projects {
                    println!(
                        "{:<40} {} targets, {} tests",
                        project.path, project.targets, project.tests
                    );
                }
            });
            true
        }),
        Command::Test { spec } => client
            .run_python_test_target_streaming(&spec, |event| print_event(json, event))
            .map(|(success, _, _)| success),
        Command::Goal { goal, specs, yes } => match GoalKind::for_name(&goal) {
            GoalKind::Mutating if !yes => {
                eprintln!("`pants {goal}` changes files; pass --yes to run it");
                return ExitCode::FAILURE;
            }
            GoalKind::Interactive => client.run_interactive_goal(&goal, &specs),
            _ => client
                .run_goal_streaming(&goal, &specs, |event| print_event(json, event))
                .map(|(success, _, _)| success),
        },
        Command::Serve { addr } => return serve(client, addr),
    };
    finish(result)
}

fn serve(client: PantsClient, addr: SocketAddr) -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => return fail(error),
    };
    runtime.block_on(async {
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => listener,
            Err(error) => return fail(error),
        };
        let (token, path) = match server_kit::token() {
            Ok(token) => token,
            Err(error) => return fail(error),
        };
        eprintln!("pantsui API on http://{addr}; token in {}", path.display());
        match axum::serve(
            listener,
            server_kit::protect(pants_api::router(client), &token),
        )
        .await
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(error),
        }
    })
}

fn print<T: Serialize + ?Sized>(json: bool, value: &T, human: impl FnOnce()) {
    if json {
        println!("{}", serde_json::to_string(value).unwrap_or_default());
    } else {
        human();
    }
}

/// Output lines go where pants sent them; JSON mode prints every event as one line.
fn print_event(json: bool, event: RunEvent) {
    match event {
        _ if json => println!("{}", serde_json::to_string(&event).unwrap_or_default()),
        RunEvent::Stdout { line } => print!("{line}"),
        RunEvent::Stderr { line } => eprint!("{line}"),
        RunEvent::Done { .. } => {}
    }
}

fn finish(result: PantsResult<bool>) -> ExitCode {
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => fail(error),
    }
}

fn fail(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("Error: {error}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_command_opens_the_tui_and_commands_parse() {
        let cli = Cli::parse_from(["pantsui"]);
        assert!(cli.command.is_none() && cli.root.is_none());
        let cli = Cli::parse_from(["pantsui", "some/repo"]);
        assert_eq!(cli.root, Some(PathBuf::from("some/repo")));
        assert!(cli.command.is_none());

        let cli = Cli::parse_from(["pantsui", "goal", "lint", "src::", "--json"]);
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Some(Command::Goal { goal, specs, yes: false }) if goal == "lint" && specs == ["src::"]
        ));
        let cli = Cli::parse_from(["pantsui", "some/repo", "targets", "--refresh"]);
        assert_eq!(cli.root, Some(PathBuf::from("some/repo")));
        assert!(matches!(
            cli.command,
            Some(Command::Targets { refresh: true })
        ));
        let cli = Cli::parse_from(["pantsui", "serve"]);
        assert!(matches!(
            cli.command,
            Some(Command::Serve { addr }) if addr.ip().is_loopback()
        ));
    }
}
