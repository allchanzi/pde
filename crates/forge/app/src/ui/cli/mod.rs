//! Command line: one subcommand per operation the TUI offers, on top of
//! `forge_core::work`. Human-readable output by default, JSON with `--json`.
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::thread;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand, ValueEnum};
use forge_core::features::context::{self, HostEntry};
use forge_core::features::repositories;
use forge_core::shared::action::{Event, Spec, Values};
use forge_core::shared::doc::{Body, Detail, Page, Row, TextLine, WorkView};
use forge_core::shared::identity::RepoRef;
use forge_core::shared::store::Store;
use forge_core::work;
use serde::Serialize;

const KEYS: &str = "Without a command gtui opens the TUI.
Keys: j/k move, Tab or 1-4 change panel, Enter opens, Esc goes back,
/ searches, F filters, Space opens the menu, ? shows help, q quits.";

#[derive(Debug, Parser)]
#[command(
    name = "gtui",
    version,
    about = "gtui — GitHub and GitLab workspace through gh and glab",
    after_help = KEYS
)]
pub struct Args {
    /// Git checkout to open (default: current directory)
    pub path: Option<PathBuf>,
    /// Repository by URL, e.g. https://github.com/team/app (default: the checkout's remote)
    #[arg(short = 'R', long = "repo", global = true)]
    pub repo: Option<String>,
    /// Machine output: JSON, or JSON lines for streamed events
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum View {
    Overview,
    Requests,
    Issues,
    Branches,
    Cicd,
    Registry,
}

impl From<View> for WorkView {
    fn from(view: View) -> Self {
        match view {
            View::Overview => Self::Overview,
            View::Requests => Self::Requests,
            View::Issues => Self::Issues,
            View::Branches => Self::Branches,
            View::Cicd => Self::Cicd,
            View::Registry => Self::Registry,
        }
    }
}

/// Which list, and which page of it with which filters.
#[derive(Debug, clap::Args)]
pub struct ListArgs {
    pub view: View,
    /// Page (1-based)
    #[arg(long, default_value_t = 1)]
    pub page: usize,
    /// Filter KEY=VALUE (see `gtui filters VIEW`), repeatable
    #[arg(short = 'f', long = "filter", value_parser = pair)]
    pub filters: Vec<(String, String)>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Hosts gtui knows (gh/glab configuration, assigned hosts, defaults)
    Hosts,
    /// Login of the account the CLI uses for HOST
    Account { host: String },
    /// Repositories on a host
    Repos {
        /// Host name (default: github.com)
        #[arg(long, default_value = "github.com")]
        host: String,
        #[arg(long, default_value_t = 1)]
        page: usize,
        #[arg(short = 'f', long = "filter", value_parser = pair)]
        filters: Vec<(String, String)>,
    },
    /// One page of a work view (requests, issues, branches, cicd, registry, overview)
    List(ListArgs),
    /// Filters a view accepts and their defaults
    Filters { view: View },
    /// Open rows like Enter: each KEY picks a row of the list or a section of the detail
    Show {
        #[command(flatten)]
        list: ListArgs,
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Named actions offered on the view, or on the row/detail KEYS lead to
    Actions {
        #[command(flatten)]
        list: ListArgs,
        keys: Vec<String>,
    },
    /// Prepare an action and show it; with --yes execute it, streaming its output
    Run {
        #[command(flatten)]
        list: ListArgs,
        keys: Vec<String>,
        /// Action name as `actions` lists it, e.g. "Comment"
        #[arg(short = 'a', long)]
        action: String,
        /// Field KEY=VALUE, repeatable (unset fields keep their prepared value)
        #[arg(long = "set", value_parser = pair)]
        set: Vec<(String, String)>,
        /// Send it. Without --yes nothing is written.
        #[arg(long)]
        yes: bool,
    },
    /// Serve the HTTP API (JSON and SSE) on localhost; needs the token in ~/.local/state/pde/api-token.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7880")]
        addr: SocketAddr,
    },
}

fn pair(text: &str) -> Result<(String, String), String> {
    text.split_once('=')
        .map(|(k, v)| (k.trim().to_owned(), v.to_owned()))
        .filter(|(k, _)| !k.is_empty())
        .ok_or_else(|| format!("expected KEY=VALUE, got {text}"))
}

/// Everything a command needs about the environment.
struct Env {
    dir: PathBuf,
    store: Store,
    hosts: Vec<HostEntry>,
    repo: Option<String>,
    json: bool,
}

impl Env {
    fn repo(&self) -> Result<RepoRef> {
        match &self.repo {
            Some(url) => work::repo_from_url(&self.hosts, &self.store, url),
            None => work::checkout_repo(&self.dir, &self.hosts, &self.store),
        }
        .map_err(|e| anyhow!(e))
    }

    fn print<T: Serialize>(&self, value: &T, human: impl FnOnce(&T)) -> Result<()> {
        if self.json {
            println!("{}", serde_json::to_string_pretty(value)?);
        } else {
            human(value);
        }
        Ok(())
    }

    /// Rows and list actions of `list` in `repo`.
    fn list(
        &self,
        repo: &RepoRef,
        list: &ListArgs,
    ) -> Result<(Page, Vec<forge_core::shared::action::Action>)> {
        let view = WorkView::from(list.view);
        let mut filters = work::view_filters(repo.provider, view);
        work::set_filters(&mut filters, &list.filters).map_err(|e| anyhow!(e))?;
        // Overview lists nothing remote, so it needs no account lookup.
        let me = (view != WorkView::Overview)
            .then(|| context::account(&repo.host_ref()).ok())
            .flatten();
        let checkout = context::checkout(&self.dir);
        let local = work::local_path_of(&self.store, checkout.as_ref(), repo);
        Ok(work::list(
            view,
            repo,
            &filters,
            list.page,
            me.as_deref(),
            local.as_deref(),
        )?)
    }
}

pub fn run(args: Args, dir: &Path) -> Result<()> {
    let store = Store::load();
    let hosts = context::discover(&store.host_provider);
    let env = Env {
        dir: dir.to_owned(),
        store,
        hosts,
        repo: args.repo,
        json: args.json,
    };
    let Some(command) = args.command else {
        bail!("no command");
    };
    match command {
        Command::Hosts => env.print(&env.hosts, |hosts| {
            for h in hosts {
                let cli = if h.cli_installed {
                    ""
                } else {
                    "  (CLI missing)"
                };
                println!("{}\t{}{cli}", h.host.provider.name(), h.host.host);
            }
        }),
        Command::Account { host } => {
            let entry = env
                .hosts
                .iter()
                .find(|h| h.host.host == host)
                .with_context(|| format!("unknown host {host} (see `gtui hosts`)"))?;
            let login = context::account(&entry.host)?;
            env.print(&login, |l| println!("{l}"))
        }
        Command::Repos {
            host,
            page,
            filters: pairs,
        } => {
            let entry = env
                .hosts
                .iter()
                .find(|h| h.host.host == host)
                .with_context(|| format!("unknown host {host} (see `gtui hosts`)"))?;
            let mut filters = repositories::filters();
            work::set_filters(&mut filters, &pairs).map_err(|e| anyhow!(e))?;
            let (listed, more) = repositories::load_page(&entry.host, &filters, page)?;
            #[derive(Serialize)]
            struct Repos {
                repos: Vec<repositories::Listed>,
                more: bool,
            }
            env.print(
                &Repos {
                    repos: listed,
                    more,
                },
                |r| {
                    for l in &r.repos {
                        let state = if l.archived {
                            "archived"
                        } else {
                            &l.visibility
                        };
                        println!("{}\t{state}\t{}", l.repo.full(), l.url);
                    }
                    if r.more {
                        println!("… more on page {}", page + 1);
                    }
                },
            )
        }
        Command::List(list) => {
            let repo = env.repo()?;
            let (page, _) = env.list(&repo, &list)?;
            env.print(&page, |p| {
                print_rows(&p.rows);
                if p.more {
                    println!("… more on page {}", list.page + 1);
                }
            })
        }
        Command::Filters { view } => {
            let repo = env.repo()?;
            let filters = work::view_filters(repo.provider, view.into());
            env.print(&filters, |f| {
                for field in &f.fields {
                    let note = field
                        .unsupported
                        .as_deref()
                        .map(|r| format!("  (unsupported: {r})"))
                        .unwrap_or_default();
                    match &field.kind {
                        forge_core::shared::form::FieldKind::Choice { options, .. } => {
                            println!(
                                "{}\t{}: {}{note}",
                                field.key,
                                field.label,
                                options.join(" | ")
                            )
                        }
                        forge_core::shared::form::FieldKind::Text(_) => {
                            println!("{}\t{}: text{note}", field.key, field.label)
                        }
                    }
                }
            })
        }
        Command::Show { list, keys } => {
            let repo = env.repo()?;
            let (page, base) = env.list(&repo, &list)?;
            let walk = work::walk(page.rows, &keys, base, true)?;
            let detail = walk.detail.context("nothing opened")?;
            env.print(&detail, print_detail)
        }
        Command::Actions { list, keys } => {
            let repo = env.repo()?;
            let (page, base) = env.list(&repo, &list)?;
            let walk = work::walk(page.rows, &keys, base, false)?;
            env.print(&walk.actions, |actions| {
                for a in actions {
                    match &a.blocked {
                        Some(reason) => println!("{}\t(blocked: {reason})", a.name),
                        None => println!("{}", a.name),
                    }
                }
            })
        }
        Command::Run {
            list,
            keys,
            action,
            set,
            yes,
        } => {
            let repo = env.repo()?;
            let (page, base) = env.list(&repo, &list)?;
            let walk = work::walk(page.rows, &keys, base, false)?;
            let spec = work::prepare(&walk.actions, &action, || {
                work::ctx(&repo, &env.hosts, &env.store, &env.dir)
            })?;
            let values = Values(set.into_iter().collect());
            if !yes {
                return preview(&env, &spec, &values);
            }
            execute(&env, spec, values)
        }
        Command::Serve { .. } => unreachable!("serve is handled in main"),
    }
}

/// Without --yes: the prepared action and its Review page; nothing is sent.
fn preview(env: &Env, spec: &Spec, values: &Values) -> Result<()> {
    let mut filled = spec.values();
    filled.0.extend(values.0.clone());
    let review = match &spec.review {
        Some(review) => review(&filled).map_err(|e| anyhow!(e))?,
        None => Vec::new(),
    };
    #[derive(Serialize)]
    struct Preview<'a> {
        spec: &'a Spec,
        review: Vec<TextLine>,
        problem: Option<String>,
    }
    let problem = spec.validate(&filled).err();
    env.print(
        &Preview {
            spec,
            review,
            problem,
        },
        |p| {
            println!("{}", p.spec.title);
            p.spec.target.iter().for_each(|t| println!("{t}"));
            print_lines(&p.spec.summary);
            for f in p.spec.fields.iter().filter(|f| !f.key.is_empty()) {
                let required = if f.required { " (required)" } else { "" };
                println!(
                    "  {} [{}]{required} = {}",
                    f.label,
                    f.key,
                    filled.get(f.key)
                );
            }
            if !p.review.is_empty() {
                println!("Review:");
                print_lines(&p.review);
            }
            if let Some(problem) = &p.problem {
                println!("Not ready: {problem}");
            }
            println!("Nothing was sent. Add --yes to {}.", p.spec.commit);
        },
    )
}

/// Executes in a thread and prints its output as it arrives.
fn execute(env: &Env, spec: Spec, values: Values) -> Result<()> {
    let (tx, rx) = channel::<Event>();
    let worker = thread::spawn(move || work::execute(&spec, &values, tx));
    for event in rx {
        match (&event, env.json) {
            (_, true) => println!("{}", serde_json::to_string(&event)?),
            (Event::Log { text }, false) => println!("{text}"),
        }
    }
    let result = worker
        .join()
        .map_err(|_| anyhow!("the operation panicked"))?;
    match result {
        Ok(outcome) if env.json => {
            println!("{}", serde_json::json!({ "done": outcome }));
            Ok(())
        }
        Ok(outcome) => {
            println!("{} · {}", outcome.state.word(), outcome.message);
            Ok(())
        }
        Err(error) if env.json => {
            println!("{}", serde_json::json!({ "error": error }));
            bail!("{error}")
        }
        Err(error) => bail!("{error}"),
    }
}

fn print_rows(rows: &[Row]) {
    for row in rows {
        let cells: Vec<&str> = row.cells.iter().map(|c| c.text.as_str()).collect();
        println!("{}\t{}", row.key, cells.join("  "));
    }
}

fn print_lines(lines: &[TextLine]) {
    lines.iter().for_each(|l| println!("{}", l.text()));
}

fn print_detail(detail: &Detail) {
    println!("{}", detail.title);
    if let Some(url) = &detail.url {
        println!("{url}");
    }
    if let Some(notice) = &detail.notice {
        println!("{notice}");
    }
    match &detail.body {
        Body::Text { lines, .. } => print_lines(lines),
        Body::List {
            header,
            rows,
            footer,
        } => {
            print_lines(header);
            print_rows(rows);
            print_lines(footer);
        }
    }
    if !detail.sections.is_empty() {
        let names: Vec<&str> = detail.sections.iter().map(|s| s.name).collect();
        println!("Sections: {}", names.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subcommands_and_tui_flags() {
        let args = Args::try_parse_from([
            "gtui",
            "run",
            "requests",
            "request:42",
            "-a",
            "Comment",
            "--set",
            "body=hi",
            "--json",
        ])
        .unwrap();
        assert!(args.json);
        let Some(Command::Run {
            list,
            keys,
            set,
            yes,
            ..
        }) = args.command
        else {
            panic!("expected run");
        };
        assert_eq!(list.view, View::Requests);
        assert_eq!(keys, ["request:42"]);
        assert_eq!(set, [("body".to_owned(), "hi".to_owned())]);
        assert!(!yes);

        let tui = Args::try_parse_from(["gtui", "--repo", "https://github.com/team/app"]).unwrap();
        assert!(tui.command.is_none() && tui.repo.is_some());
        let tui = Args::try_parse_from(["gtui", "."]).unwrap();
        assert_eq!(tui.path, Some(PathBuf::from(".")));
        assert!(Args::try_parse_from(["gtui", "list", "issues", "-f", "nokey"]).is_err());
        let Some(Command::Serve { addr }) =
            Args::try_parse_from(["gtui", "serve"]).unwrap().command
        else {
            panic!("expected serve");
        };
        assert_eq!(addr.to_string(), "127.0.0.1:7880");
    }
}
