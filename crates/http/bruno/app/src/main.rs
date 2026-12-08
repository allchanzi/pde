mod ui;

use anyhow::Result;
use bruno_core::bruno::resolve_root;
use bruno_core::workspace::Workspace;
use clap::Parser;

use crate::ui::cli::Args;
use crate::ui::tui::app::App;

fn main() -> std::process::ExitCode {
    // Internal helpers and `rtui env` are dispatched before clap, which would read
    // their arguments as a collection root.
    let argv = std::env::args().collect::<Vec<_>>();
    match argv.get(1).map(String::as_str) {
        Some("__run") => return bruno_core::isolated::helper_main(&argv[2..]),
        Some("__keys") => return bruno_core::isolated::keys_main(&argv[2..]),
        Some("env") => return bruno_core::isolated::env_main(&argv[2..]),
        _ => {}
    }
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<std::process::ExitCode> {
    let mut args = Args::parse();
    let root = resolve_root(args.root.clone())?;
    let bruno = args.bruno_options();
    match args.command.take() {
        Some(command) => {
            let workspace = Workspace::open(root, args.runner.into(), bruno)?;
            ui::cli::run(workspace, command, args.json)
        }
        None => {
            let mut app = App::new(root, args.runner.into(), bruno)?;
            if let Some(base) = &args.changed {
                app.only_changed(Some(base.as_str()).filter(|b| !b.is_empty()));
            }
            if let Some(request) = &args.request {
                app.open_request(request)?;
            }
            ui::tui::run(app)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
    }
}
