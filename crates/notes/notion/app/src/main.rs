mod ui;

use clap::Parser;

use crate::ui::cli::Cli;

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => ui::tui::run(cli.capture),
        Some(command) => ui::cli::run(command, cli.json),
    }
}
