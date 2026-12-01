use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use bruno_core::bruno::model::Auth;
use bruno_core::send::Event;
use bruno_core::workspace::{Selection, Workspace};
use bruno_core::{collections, curl, environments};
use clap::{Args as ClapArgs, Parser, Subcommand, ValueEnum};
use serde::Serialize;

/// Backend used to execute a loaded request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Runner {
    /// Prefer Bruno CLI for saved `.bru` requests and fall back to the native runner
    /// for edited, prompt-variable, or OpenAPI requests.
    #[default]
    Auto,
    /// Require Bruno CLI. Requests that cannot safely be represented by `bru run`
    /// are rejected instead of silently using different semantics.
    Bruno,
    /// Always use rtui's built-in reqwest runner.
    Native,
}

impl From<Runner> for bruno_core::Runner {
    fn from(runner: Runner) -> Self {
        match runner {
            Runner::Auto => Self::Auto,
            Runner::Bruno => Self::Bruno,
            Runner::Native => Self::Native,
        }
    }
}

/// JavaScript sandbox passed to Bruno CLI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum BrunoSandbox {
    /// Bruno's restricted sandbox; no filesystem or external npm package access.
    #[default]
    Safe,
    /// Bruno developer sandbox. Only enable for trusted collections.
    Developer,
}

impl From<BrunoSandbox> for bruno_core::BrunoSandbox {
    fn from(sandbox: BrunoSandbox) -> Self {
        match sandbox {
            BrunoSandbox::Safe => Self::Safe,
            BrunoSandbox::Developer => Self::Developer,
        }
    }
}

/// A terminal client for Bruno collections. Without a command it opens the TUI.
#[derive(Debug, Parser)]
#[command(name = "rtui", version, about)]
pub struct Args {
    /// Root directory to scan for Bruno collections (folders containing bruno.json).
    /// Given as a positional argument; defaults to the current directory.
    #[arg(value_name = "ROOT", default_value = ".")]
    pub root: PathBuf,
    /// Load a specific saved request without sending it.
    #[arg(long, value_name = "PATH")]
    pub request: Option<PathBuf>,

    /// Request execution backend.
    #[arg(long, value_enum, default_value_t, global = true)]
    pub runner: Runner,

    /// Bruno CLI executable. Defaults to `bru` resolved from PATH.
    #[arg(long, value_name = "PATH", default_value = "bru", global = true)]
    pub bru_path: PathBuf,

    /// Bruno JavaScript sandbox. Developer mode should only be used for trusted collections.
    #[arg(long, value_enum, default_value_t, global = true)]
    pub bru_sandbox: BrunoSandbox,

    /// Workspace-level environment passed to Bruno CLI.
    #[arg(long, value_name = "NAME", global = true)]
    pub global_env: Option<String>,

    /// Bruno workspace path used with --global-env.
    #[arg(long, value_name = "PATH", global = true)]
    pub workspace_path: Option<PathBuf>,

    /// Dotenv credentials file for Bruno v4 external secret managers.
    #[arg(long, value_name = "PATH", global = true)]
    pub secrets_env_file: Option<PathBuf>,

    /// Print JSON (JSON lines for `send`) instead of text.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List the collections under ROOT.
    Collections,
    /// List the requests of a collection.
    Requests { collection: String },
    /// Show a request; sensitive headers are masked.
    Show {
        collection: String,
        /// Request path relative to the collection (`users/get.bru`) or its name.
        request: String,
    },
    /// List a collection's environments; secret values are masked.
    Environments { collection: String },
    /// List an environment's secret names with reference and status, never values.
    Secrets {
        collection: String,
        #[arg(long, short)]
        env: Option<String>,
    },
    /// Show the variables a request uses; secret values are masked.
    Variables(RequestArgs),
    /// Print a request as curl; secrets are masked.
    Curl(RequestArgs),
    /// Send a request and print the response; secrets are masked.
    Send {
        #[command(flatten)]
        request: RequestArgs,
        /// Confirm a send to an environment marked `danger`.
        #[arg(long, short)]
        yes: bool,
    },
    /// Serve the HTTP API (JSON and SSE) on localhost; needs the token in ~/.local/state/pde/api-token.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7879")]
        addr: SocketAddr,
    },
}

#[derive(Debug, ClapArgs)]
pub struct RequestArgs {
    pub collection: String,
    /// Request path relative to the collection (`users/get.bru`) or its name.
    pub request: String,
    /// Environment to use.
    #[arg(long, short)]
    pub env: Option<String>,
    /// Session value for a variable, like a TUI prompt answer. Repeatable.
    #[arg(long = "var", value_name = "NAME=VALUE", value_parser = parse_var)]
    pub vars: Vec<(String, String)>,
}

fn parse_var(raw: &str) -> Result<(String, String), String> {
    raw.split_once('=')
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .ok_or_else(|| format!("expected NAME=VALUE, got {raw:?}"))
}

impl Args {
    pub fn bruno_options(&self) -> bruno_core::bruno_cli::Options {
        bruno_core::bruno_cli::Options {
            executable: self.bru_path.clone(),
            sandbox: self.bru_sandbox.into(),
            global_env: self.global_env.clone(),
            workspace_path: self.workspace_path.clone(),
            secrets_env_file: self.secrets_env_file.clone(),
        }
    }
}

/// Run one CLI command against `workspace`.
pub fn run(workspace: Workspace, command: Command, json: bool) -> Result<ExitCode> {
    match command {
        Command::Collections => {
            let infos = workspace
                .collections()?
                .iter()
                .map(collections::info)
                .collect::<Vec<_>>();
            print(json, &infos, || {
                for info in &infos {
                    println!(
                        "{}\t{} request(s)\t[{}]\t{}",
                        info.name,
                        info.requests,
                        info.environments.join(", "),
                        info.path
                    );
                }
            })?;
        }
        Command::Requests { collection } => {
            let requests = collections::requests(&workspace.collection(&collection)?);
            print(json, &requests, || {
                for request in &requests {
                    println!("{:<6} {}", request.method.as_str(), request.id);
                }
            })?;
        }
        Command::Show {
            collection,
            request,
        } => {
            let selection = workspace.select(&collection, None, HashMap::new())?;
            let request = collections::redact_request(&selection.request(&request)?);
            print(json, &request, || {
                println!("{} {}", request.method.as_str(), request.url);
                for entry in request.headers.iter().filter(|entry| entry.enabled) {
                    println!("{}: {}", entry.name, entry.value);
                }
                if let Auth::Bearer(token) = &request.auth {
                    println!("auth: bearer {token}");
                }
                if !request.body.is_empty() {
                    println!("\n{}", request.body);
                }
                for mapping in &request.post_response_mappings {
                    println!(
                        "mapping: {:?} {} = {}",
                        mapping.target,
                        mapping.name,
                        bruno_core::bruno::mapping_expr_to_string(&mapping.expr)
                    );
                }
            })?;
        }
        Command::Environments { collection } => {
            let environments = environments::list(&workspace.collection(&collection)?);
            print(json, &environments, || {
                for environment in &environments {
                    let danger = if environment.danger { " danger" } else { "" };
                    println!("{} [{}]{danger}", environment.name, environment.badge);
                    for entry in &environment.vars {
                        println!("  {} = {}", entry.name, entry.value);
                    }
                }
            })?;
        }
        Command::Secrets { collection, env } => {
            let selection = workspace.select(&collection, env.as_deref(), HashMap::new())?;
            warn(&selection);
            let secrets = environments::secrets(
                &selection.collection,
                &selection.bindings,
                &selection.overrides,
            );
            print(json, &secrets, || {
                for secret in &secrets {
                    println!(
                        "{}\t{}\t{}",
                        secret.name,
                        secret.status,
                        secret.reference.as_deref().unwrap_or("")
                    );
                }
            })?;
        }
        Command::Variables(args) => {
            let selection = select(&workspace, &args)?;
            let variables = selection.variables(&selection.request(&args.request)?);
            print(json, &variables, || {
                for variable in &variables {
                    println!(
                        "{} = {}\t({})",
                        variable.name, variable.value, variable.source
                    );
                }
            })?;
        }
        Command::Curl(args) => {
            let selection = select(&workspace, &args)?;
            let curl = curl::for_request(&selection.context(), &selection.request(&args.request)?);
            print(json, &curl, || println!("{}", curl.command))?;
        }
        Command::Send { request: args, yes } => {
            let selection = select(&workspace, &args)?;
            let job = workspace.plan_send(&selection, &args.request, yes)?;
            let secrets = selection.secret_values();
            let result = job.stream(&workspace.isolation, |event| {
                print_event(&event.redacted(&secrets), json);
            });
            if result.is_err() {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Serve { addr } => serve(workspace, addr)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn select(workspace: &Workspace, args: &RequestArgs) -> Result<Selection> {
    let selection = workspace.select(
        &args.collection,
        args.env.as_deref(),
        args.vars.iter().cloned().collect(),
    )?;
    warn(&selection);
    Ok(selection)
}

fn warn(selection: &Selection) {
    for warning in &selection.warnings {
        eprintln!("warning: {warning}");
    }
}

fn print_event(event: &Event, json: bool) {
    if json {
        println!("{}", serde_json::to_string(event).unwrap_or_default());
        return;
    }
    match event {
        Event::Started { message, .. } => eprintln!("{message}"),
        Event::Response(response) => {
            println!(
                "{} {} · {} ms · {} bytes",
                response.status, response.status_text, response.time_ms, response.size
            );
            for (name, value) in &response.headers {
                println!("{name}: {value}");
            }
            println!("\n{}", response.body);
        }
        Event::Error { message } => eprintln!("Request failed: {message}"),
    }
}

fn print<T: Serialize>(json: bool, value: &T, text: impl FnOnce()) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        text();
    }
    Ok(())
}

fn serve(workspace: Workspace, addr: SocketAddr) -> Result<()> {
    let runtime = tokio::runtime::Runtime::new().context("starting the async runtime")?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .with_context(|| format!("binding {addr}"))?;
        let (token, path) = server_kit::token()?;
        eprintln!(
            "rtui API on http://{addr} · {} · token in {}",
            workspace.status,
            path.display()
        );
        axum::serve(
            listener,
            server_kit::protect(bruno_api::router(workspace), &token),
        )
        .await
        .context("serving the API")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subcommands_parse_and_the_old_flags_still_work() {
        let args = Args::try_parse_from([
            "rtui",
            "--runner",
            "native",
            "send",
            "api",
            "users/get.bru",
            "-e",
            "Dev",
            "--var",
            "id=7",
            "--yes",
            "--json",
        ])
        .unwrap();
        assert_eq!(args.runner, Runner::Native);
        assert!(args.json);
        let Some(Command::Send { request, yes }) = args.command else {
            panic!("send expected");
        };
        assert!(yes);
        assert_eq!(request.env.as_deref(), Some("Dev"));
        assert_eq!(request.vars, vec![("id".into(), "7".into())]);

        let tui = Args::try_parse_from(["rtui", "./collections-dir", "--bru-sandbox", "developer"])
            .unwrap();
        assert!(tui.command.is_none());
        assert_eq!(tui.root, PathBuf::from("./collections-dir"));
        assert_eq!(tui.bru_sandbox, BrunoSandbox::Developer);

        let rooted = Args::try_parse_from(["rtui", "some/dir", "collections"]).unwrap();
        assert_eq!(rooted.root, PathBuf::from("some/dir"));
        assert!(matches!(rooted.command, Some(Command::Collections)));

        let serve = Args::try_parse_from(["rtui", "serve"]).unwrap();
        let Some(Command::Serve { addr }) = serve.command else {
            panic!("serve expected");
        };
        assert!(addr.ip().is_loopback());
    }
}
