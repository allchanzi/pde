//! `sentui <command>`: one subcommand per core operation.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde::Serialize;

use sentry_core::config::{self, Auth, Config};
use sentry_core::context::{self, find_org, find_project};
use sentry_core::event::{self, EventView, Locator, Progress};
use sentry_core::issues::{self, Filters};
use sentry_core::logs;
use sentry_core::sentry::Client;

#[derive(Parser, Debug)]
#[command(
    name = "sentui",
    version,
    about = "Sentry issues for the project in DIR (default: current directory)",
    args_conflicts_with_subcommands = true,
    after_help = "Token: SENTRY_AUTH_TOKEN or ~/.sentryclirc ([auth] token). Host: SENTRY_URL (default https://sentry.io).\n\
                  Config: $XDG_CONFIG_HOME/sentui/config.json (path_mappings, editor_command)."
)]
pub struct Cli {
    /// Project directory for the TUI
    pub dir: Option<PathBuf>,
    /// Machine output: JSON, or JSON lines for streams
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// List organizations
    Orgs,
    /// List the projects of an organization
    Projects { org: String },
    /// List the environments of a project
    Environments { org: String, project: String },
    /// One page of issues of a project
    Issues {
        org: String,
        project: String,
        #[arg(long, default_value = "is:unresolved")]
        query: String,
        #[arg(long)]
        environment: Option<String>,
        #[arg(long, default_value = "24h", value_parser = issues::PERIODS)]
        period: String,
        #[arg(long, default_value = "date", value_parser = ["date", "new", "freq", "user", "trends"])]
        sort: String,
        /// Cursor of the next page, as printed by the previous page
        #[arg(long)]
        cursor: Option<String>,
    },
    /// One page of log lines of a project, newest first
    Logs {
        org: String,
        project: String,
        /// Sentry search, e.g. `severity:error payment`
        #[arg(long, default_value = "")]
        query: String,
        /// Text anywhere in the line: message and every text or list attribute (e.g. an e-mail)
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        environment: Option<String>,
        #[arg(long, default_value = "24h", value_parser = issues::PERIODS)]
        period: String,
        /// Cursor of the next page, as printed by the previous page
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Open an issue: its newest event, then its event list (streamed)
    Open { org: String, issue: String },
    /// List the events of an issue, newest first
    Events { org: String, issue: String },
    /// Show one event
    Event {
        org: String,
        project: String,
        id: String,
    },
    /// Resolve an issue
    Resolve { org: String, issue: String },
    /// Unresolve an issue
    Unresolve { org: String, issue: String },
}

/// Auth, client and the frame locator inputs, as the TUI builds them.
struct Ctx {
    client: Client,
    host: String,
    config: Config,
    root: Option<PathBuf>,
}

impl Ctx {
    fn new() -> anyhow::Result<Self> {
        let Auth { token, url, .. } = config::auth()?;
        Ok(Self {
            client: Client::new(token)?,
            host: url,
            config: config::load()?,
            root: config::git_root(&std::env::current_dir()?),
        })
    }

    fn locator(&self) -> Locator<'_> {
        Locator {
            mappings: &self.config.path_mappings,
            root: self.root.as_deref(),
        }
    }
}

fn emit<T: Serialize>(json: bool, value: &T, human: impl FnOnce(&T)) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        human(value);
    }
    Ok(())
}

fn print_event(view: &EventView) {
    println!("{}\n{}", view.title, view.meta);
    for f in &view.frames {
        let line = f.line.map(|l| format!(":{l}")).unwrap_or_default();
        let kind = if f.in_app { "IN APP" } else { "LIB" };
        println!("  {}{line}  {}  {kind}", f.file, f.function);
    }
}

pub fn run(command: Command, json: bool) -> anyhow::Result<()> {
    let s = Ctx::new()?;
    let (c, host) = (&s.client, s.host.as_str());
    match command {
        Command::Orgs => emit(json, &context::orgs(c, host)?, |orgs| {
            orgs.iter().for_each(|o| println!("{}", o.slug))
        }),
        Command::Projects { org } => {
            let org = find_org(c, host, &org)?;
            emit(json, &context::projects(c, host, &org)?, |ps| {
                ps.iter().for_each(|p| println!("{}", p.slug))
            })
        }
        Command::Environments { org, project } => {
            let org = find_org(c, host, &org)?;
            emit(
                json,
                &context::environments(c, host, &org, &project)?,
                |es| es.iter().for_each(|e| println!("{}", e.name)),
            )
        }
        Command::Issues {
            org,
            project,
            query,
            environment,
            period,
            sort,
            cursor,
        } => {
            let org = find_org(c, host, &org)?;
            let project = find_project(c, host, &org, &project)?;
            let filters = Filters {
                query,
                environment,
                period,
                sort,
            };
            let (items, next) = issues::list(c, host, &org, &project, &filters, cursor)?;
            let page = serde_json::json!({ "issues": items, "next": next });
            emit(json, &page, |_| {
                for i in &items {
                    let status = i.substatus.as_deref().unwrap_or(&i.status);
                    println!(
                        "{:<12} {:<7} {:<10} {:>6}  {}",
                        i.short_id,
                        i.level,
                        status,
                        i.count.to_string().trim_matches('"'),
                        i.title
                    );
                }
                if let Some(next) = &next {
                    println!("next page: --cursor {next}");
                }
            })
        }
        Command::Logs {
            org,
            project,
            query,
            text,
            environment,
            period,
            cursor,
        } => {
            let org = find_org(c, host, &org)?;
            let project = find_project(c, host, &org, &project)?;
            let search = match text {
                Some(text) => Some(logs::TextSearch {
                    keys: logs::string_keys(c, host, &org, &project, &period)?,
                    text,
                }),
                None => None,
            };
            let (items, next) = logs::list(
                c,
                host,
                &org,
                &project,
                &Filters {
                    query,
                    environment,
                    period,
                    ..Filters::default()
                },
                search.as_ref(),
                cursor,
            )?;
            let page = serde_json::json!({ "logs": items, "next": next });
            emit(json, &page, |_| {
                for l in &items {
                    println!(
                        "{}  {:<5}  {}",
                        logs::field(l, "timestamp"),
                        logs::field(l, "severity"),
                        logs::field(l, "message")
                    );
                }
                if let Some(next) = &next {
                    println!("next page: --cursor {next}");
                }
            })
        }
        Command::Open { org, issue } => {
            let org = find_org(c, host, &org)?;
            event::open(c, host, &org, &issue, &s.locator(), |p| {
                if json {
                    match serde_json::to_string(&p) {
                        Ok(line) => println!("{line}"),
                        Err(e) => eprintln!("Error: {e}"),
                    }
                } else {
                    match &p {
                        Progress::Event(view) => print_event(view),
                        Progress::EventIds(ids) => println!("{} events loaded", ids.len()),
                    }
                }
            })?;
            if json {
                println!("{}", serde_json::json!({ "done": null }));
            }
            Ok(())
        }
        Command::Events { org, issue } => {
            let org = find_org(c, host, &org)?;
            emit(json, &event::ids(c, host, &org, &issue)?, |ids| {
                ids.iter().for_each(|(id, date)| println!("{date}  {id}"))
            })
        }
        Command::Event { org, project, id } => {
            let org = find_org(c, host, &org)?;
            let value = event::get(c, host, &org, &project, &id)?;
            let view = event::parse(&value, &s.locator(), &|p| p.is_file());
            emit(json, &view, print_event)
        }
        Command::Resolve { org, issue } => set_status(&s, &org, &issue, "resolved", json),
        Command::Unresolve { org, issue } => set_status(&s, &org, &issue, "unresolved", json),
    }
}

fn set_status(s: &Ctx, org: &str, issue: &str, status: &str, json: bool) -> anyhow::Result<()> {
    let org = find_org(&s.client, &s.host, org)?;
    let status = issues::set_status(&s.client, &s.host, &org, issue, status)?;
    emit(json, &serde_json::json!({ "status": status }), |_| {
        println!("{issue}: {status}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subcommands_and_keeps_dir_for_the_tui() {
        let cli = Cli::try_parse_from([
            "sentui", "issues", "acme", "web", "--period", "7d", "--json",
        ])
        .unwrap();
        assert!(cli.json);
        assert!(matches!(cli.command, Some(Command::Issues { ref period, .. }) if period == "7d"));
        let cli = Cli::try_parse_from(["sentui", "some/dir"]).unwrap();
        assert_eq!(cli.dir, Some(PathBuf::from("some/dir")));
        assert!(cli.command.is_none());
        assert!(
            Cli::try_parse_from(["sentui", "issues", "acme", "web", "--period", "2y"]).is_err()
        );
    }
}
