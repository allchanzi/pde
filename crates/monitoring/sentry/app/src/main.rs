mod ui;

use clap::Parser;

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
    let cli = ui::cli::Cli::parse();
    match cli.command {
        None => {
            let dir = match cli.dir {
                Some(dir) => dir,
                None => std::env::current_dir()?,
            };
            ui::tui::run(&dir)
        }
        Some(command) => ui::cli::run(command, cli.json),
    }
}
