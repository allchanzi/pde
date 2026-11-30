mod ui;

use clap::Parser;
use std::process::ExitCode;

use crate::ui::{
    cli::Cli,
    tui::{app::App, event_loop},
};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = cli.root.clone().unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    });
    match cli.command {
        None => match event_loop::run(App::new(root)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                // Same report the old `main() -> AppResult<()>` printed.
                eprintln!("Error: {error:?}");
                ExitCode::FAILURE
            }
        },
        Some(command) => ui::cli::run(root, command, cli.json),
    }
}
