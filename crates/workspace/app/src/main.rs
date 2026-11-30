mod ui;

use anyhow::Result;
use clap::Parser;
use workspace_core::root::resolve_root;

use crate::ui::{cli::Args, tui::app::App};

fn main() -> Result<()> {
    let args = Args::parse();
    let root = args.root.clone().unwrap_or(resolve_root()?);
    match args.command {
        None => ui::tui::run(App::new(root)?),
        Some(command) => ui::cli::run(&root, command, args.json),
    }
}
