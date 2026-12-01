//! Command line: one subcommand per core operation, human output by default, `--json` for machines.

use std::collections::BTreeMap;

use anyhow::Context;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use notion_core::features::{capture, items, page};
use notion_core::shared::config;
use notion_core::shared::notion::Client;

const ABOUT: &str = "Notion in the terminal; no subcommand opens the TUI";
const AFTER: &str = "Token: NOTION_TOKEN, or $XDG_CONFIG_HOME/ntui/token (chmod 600). Share pages with the integration
(••• → Connections) to see them. Inbox, pins and recent: $XDG_CONFIG_HOME/ntui/state.json.";

#[derive(Debug, Parser)]
#[command(name = "ntui", version, about = ABOUT, after_help = AFTER)]
pub struct Cli {
    /// Open quick capture to the Inbox and exit (TUI)
    #[arg(long)]
    pub capture: bool,
    /// Machine output: JSON, or JSON lines for streamed listings
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Inbox, pinned and recent pages
    State,
    /// Every item of a container, printed page by page as Notion returns them
    List {
        /// search, workspace, data-sources, data-source or children
        kind: String,
        /// Search query, data source id (data-source) or page id (children)
        arg: Option<String>,
    },
    /// The data source of a database
    Resolve { database_id: String },
    /// A page's properties and blocks
    Show { page_id: String },
    /// Child blocks of a block, such as a toggle
    Blocks { block_id: String },
    /// Writable properties of a data source, as the capture form shows them
    Fields { data_source_id: String },
    /// Create a page in a data source (the Inbox by default)
    Add {
        /// Data source id; the Inbox when left out
        #[arg(long)]
        to: Option<String>,
        /// Property value, repeatable: --set Name=Write --set Status=TODO
        #[arg(long = "set", value_parser = name_value)]
        set: Vec<(String, String)>,
        /// Page body (one paragraph)
        #[arg(long, default_value = "")]
        body: String,
    },
    /// Toggle a to-do block
    ToggleTodo { block_id: String },
    /// Toggle a checkbox property of a page
    ToggleCheckbox { page_id: String, property: String },
    /// Pin or unpin a page or data source
    Pin {
        id: String,
        #[arg(long)]
        data_source: bool,
    },
    /// Use a data source as the Inbox
    SetInbox { data_source_id: String },
    /// Serve the HTTP API (JSON and SSE) on localhost; needs the token in ~/.local/state/pde/api-token.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7341")]
        addr: std::net::SocketAddr,
    },
}

fn name_value(s: &str) -> Result<(String, String), String> {
    s.split_once('=')
        .map(|(n, v)| (n.trim().to_owned(), v.to_owned()))
        .ok_or_else(|| format!("{s:?}: use Name=value"))
}

fn client() -> anyhow::Result<Client> {
    let (token, _) = config::token()?;
    Client::new(token)
}

fn print(json: bool, value: &Value, human: impl FnOnce() -> String) {
    if json {
        println!("{value}");
    } else {
        println!("{}", human());
    }
}

fn item_line(item: &items::Item) -> String {
    format!("{}  {}  {}", item.kind(), item.title, item.id)
}

fn block_lines(blocks: &[page::Block]) -> String {
    blocks
        .iter()
        .flat_map(|b| {
            std::iter::once(b.text.clone()).chain(b.extra.iter().map(|l| format!("  {l}")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn run(command: Command, json: bool) -> anyhow::Result<()> {
    match command {
        Command::State => {
            let state = config::load()?;
            let refs = |rs: &[config::Ref]| {
                rs.iter()
                    .map(|r| format!("  {}  {}", r.title, r.id))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            print(json, &serde_json::to_value(&state)?, || {
                let inbox = state
                    .inbox
                    .as_ref()
                    .map_or("not set".into(), |r| format!("{}  {}", r.title, r.id));
                format!(
                    "Inbox: {inbox}\nPinned:\n{}\nRecent:\n{}",
                    refs(&state.pinned),
                    refs(&state.recent)
                )
            });
        }
        Command::List { kind, arg } => {
            let container = items::Container::from_kind(&kind, arg).map_err(anyhow::Error::msg)?;
            items::load_all(&client()?, container, json!({}), |event| {
                let items::Event::Page { items, .. } = &event;
                match serde_json::to_value(&event) {
                    Ok(v) if json => println!("{v}"),
                    _ => items.iter().for_each(|i| println!("{}", item_line(i))),
                }
            })?;
        }
        Command::Resolve { database_id } => {
            let r = items::resolve_database(&client()?, &database_id, "Untitled")?;
            print(json, &serde_json::to_value(&r)?, || {
                format!("{}  {}", r.title, r.id)
            });
        }
        Command::Show { page_id } => {
            let c = client()?;
            let object = page::get(&c, &page_id)?;
            let mut blocks = Vec::new();
            let mut cursor = None;
            loop {
                let (list, next) = page::children(&c, &page_id, cursor)?;
                blocks.extend(list.iter().map(|b| page::parse_block(b, 0)));
                match next {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            let value = json!({ "page": object, "blocks": blocks });
            print(json, &value, || {
                let item = items::Item::from_object(object.clone());
                format!(
                    "{}\n{}\n{}\n\n{}",
                    item.title,
                    item.url,
                    page::props_line(&object),
                    block_lines(&blocks)
                )
            });
        }
        Command::Blocks { block_id } => {
            let (list, _) = page::children(&client()?, &block_id, None)?;
            let blocks: Vec<_> = list.iter().map(|b| page::parse_block(b, 0)).collect();
            print(json, &serde_json::to_value(&blocks)?, || {
                block_lines(&blocks)
            });
        }
        Command::Fields { data_source_id } => {
            let ds = capture::data_source(&client()?, &data_source_id)?;
            let target = items::Item::from_object(ds.clone()).as_ref();
            let (capture, skipped) = capture::Capture::new(&ds["properties"], target);
            let value = json!({ "props": capture.props, "skipped": skipped });
            print(json, &value, || {
                let mut lines: Vec<String> = capture
                    .props
                    .iter()
                    .map(|(n, t)| format!("{n} ({t})"))
                    .collect();
                if !skipped.is_empty() {
                    lines.push(format!("Edit on web: {}", skipped.join(", ")));
                }
                lines.join("\n")
            });
        }
        Command::Add { to, set, body } => {
            let target = match to {
                Some(id) => id,
                None => config::load()?
                    .inbox
                    .map(|r| r.id)
                    .context("Inbox not set: ntui set-inbox <data-source-id>")?,
            };
            let c = client()?;
            let ds = capture::data_source(&c, &target)?;
            let (capture, _) = capture::Capture::new(
                &ds["properties"],
                items::Item::from_object(ds.clone()).as_ref(),
            );
            let values: BTreeMap<String, String> = set.into_iter().collect();
            let payload = capture
                .payload_named(&values, &body)
                .map_err(anyhow::Error::msg)?;
            let created = capture::create(&c, &payload)?;
            let item = items::Item::from_object(created.clone());
            print(json, &created, || {
                format!(
                    "Created \"{}\" in {}  {}",
                    item.title, capture.target.title, item.url
                )
            });
        }
        Command::ToggleTodo { block_id } => {
            let c = client()?;
            let block = page::block(&c, &block_id)?;
            let checked = block.checked.context("not a to-do block")?;
            let (checked, edited) = page::toggle_todo(&c, &block.id, &block.last_edited, checked)?;
            let value = json!({ "checked": checked, "last_edited": edited });
            print(json, &value, || {
                if checked { "Checked" } else { "Unchecked" }.into()
            });
        }
        Command::ToggleCheckbox { page_id, property } => {
            let c = client()?;
            let now = page::get(&c, &page_id)?;
            let prop = &now["properties"][property.as_str()];
            anyhow::ensure!(
                prop["type"] == "checkbox",
                "{property} is not a checkbox property"
            );
            let checked = prop["checkbox"] == true;
            let updated =
                items::toggle_checkbox(&c, &page_id, &property, checked, &now["last_edited_time"])?;
            print(json, &updated, || {
                format!("{property}: {}", if checked { "[ ]" } else { "[x]" })
            });
        }
        Command::Pin { id, data_source } => {
            let r = items::lookup(&client()?, &id, data_source)?;
            let mut state = config::load()?;
            let title = r.title.clone();
            let pinned = state.toggle_pin(r);
            config::save(&state)?;
            print(json, &json!({ "pinned": pinned }), || {
                format!("{} {title}", if pinned { "Pinned" } else { "Unpinned" })
            });
        }
        Command::SetInbox { data_source_id } => {
            let r = items::lookup(&client()?, &data_source_id, true)?;
            let mut state = config::load()?;
            state.inbox = Some(r.clone());
            config::save(&state)?;
            print(json, &serde_json::to_value(&r)?, || {
                format!("Inbox is now {}", r.title)
            });
        }
        Command::Serve { addr } => {
            // Built and finally dropped outside the runtime, as reqwest's blocking client requires.
            let client = client()?;
            let (token, path) = server_kit::token()?;
            let app = server_kit::protect(notion_api::router(client.clone()), &token);
            tokio::runtime::Runtime::new()?.block_on(async move {
                let listener = tokio::net::TcpListener::bind(addr).await?;
                eprintln!("ntui API on http://{addr}; token in {}", path.display());
                axum::serve(listener, app).await
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[test]
    fn parses_subcommands_and_tui_flags() {
        let cli =
            Cli::try_parse_from(["ntui", "add", "--set", "Name=Write notes", "--json"]).unwrap();
        assert!(cli.json);
        assert!(
            matches!(cli.command, Some(Command::Add { set, to: None, .. }) if set == [("Name".to_owned(), "Write notes".to_owned())])
        );
        let cli = Cli::try_parse_from(["ntui", "--capture"]).unwrap();
        assert!(cli.capture && cli.command.is_none());
        let cli = Cli::try_parse_from(["ntui", "serve"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Serve { addr }) if addr.ip().is_loopback()));
        assert!(Cli::try_parse_from(["ntui", "add", "--set", "novalue"]).is_err());
    }
}
