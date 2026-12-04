mod ui;

// The TUI names core modules and its own modules from the crate root.
use agents_core::{Result, clients, contracts};
use ui::tui::{app, features, presentation};

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // No subcommand: the TUI with its options, exactly as before.
    let result = if ui::cli::is_command(&args) {
        ui::cli::run(clap::Parser::parse())
    } else {
        app::run()
    };
    if let Err(error) = result {
        eprintln!("factory: {error}");
        std::process::exit(1);
    }
}
