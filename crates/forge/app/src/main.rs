//! gtui: one terminal workspace for GitHub and GitLab repositories through
//! the official `gh` and `glab` CLIs.
mod ui;

use std::io::{self, Stdout, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use ui::tui::{App, Start};

type Term = Terminal<CrosstermBackend<Stdout>>;

/// The directory the TUI opens, or the CLI and API work in.
fn start_dir(path: Option<PathBuf>) -> Result<PathBuf> {
    match path {
        Some(dir) => dir
            .canonicalize()
            .with_context(|| format!("cannot open {}", dir.display())),
        None => std::env::current_dir().context("no current directory"),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gtui: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(
        args.first().map(String::as_str),
        Some("--workflow-snapshot" | "--workflow-comment")
    ) {
        return forge_core::features::requests::workflow_cli(&args)
            .map_err(|e| anyhow::anyhow!("{e}"));
    }
    let args = ui::cli::Args::parse();
    let dir = start_dir(args.path.clone())?;
    match args.command {
        None => {}
        Some(ui::cli::Command::Serve { addr }) => return serve(addr, dir),
        Some(_) => return ui::cli::run(args, &dir),
    }
    let app = App::new(Start {
        dir,
        repo_url: args.repo,
    });
    let mut terminal = enter()?;
    let result = event_loop(&mut terminal, app);
    leave(&mut terminal)?;
    result
}

/// `gtui serve`: the HTTP API, on localhost unless `--addr` says otherwise.
fn serve(addr: std::net::SocketAddr, dir: PathBuf) -> Result<()> {
    let runtime = tokio::runtime::Runtime::new().context("failed to start the runtime")?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .with_context(|| format!("cannot listen on {addr}"))?;
        let (token, path) = server_kit::token()?;
        eprintln!("gtui: API on http://{addr}; token in {}", path.display());
        let router = server_kit::protect(forge_api::router(forge_api::ApiState { dir }), &token);
        axum::serve(listener, router).await.context("server failed")
    })
}

fn enter() -> Result<Term> {
    enable_raw_mode().context("failed to enable raw mode")?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        crossterm::event::EnableMouseCapture
    )
    .context("failed to enter alternate screen")?;
    Terminal::new(CrosstermBackend::new(stdout)).context("failed to create terminal")
}

fn leave(terminal: &mut Term) -> Result<()> {
    disable_raw_mode().context("failed to disable raw mode")?;
    execute!(
        terminal.backend_mut(),
        crossterm::event::DisableMouseCapture,
        LeaveAlternateScreen
    )
    .context("failed to leave alternate screen")?;
    terminal.show_cursor().context("failed to show cursor")
}

fn event_loop(terminal: &mut Term, mut app: App) -> Result<()> {
    let mut selection = tuikit::TextSelection::default();
    loop {
        app.tick();
        for escape in app.terminal_out.drain(..) {
            let mut out = io::stdout();
            out.write_all(escape.as_bytes())?;
            out.flush()?;
        }
        terminal.draw(|frame| {
            ui::tui::draw(frame, &mut app);
            selection.capture(frame.buffer_mut(), app.text_area.get());
            selection.paint(
                frame,
                ratatui::style::Style::new().add_modifier(ratatui::style::Modifier::REVERSED),
            );
        })?;
        if app.quit {
            return Ok(());
        }
        if let Some(handoff) = app.handoff.take() {
            // All input belongs to the handed-off process until it exits;
            // gtui keys, Esc included, are not interpreted meanwhile.
            leave(terminal)?;
            println!(
                "gtui: running `{} {}`; gtui returns when it exits.",
                handoff.program,
                handoff.args.join(" ")
            );
            let status = Command::new(&handoff.program)
                .args(&handoff.args)
                .status()
                .map_err(|e| e.to_string());
            *terminal = enter()?;
            terminal.clear()?;
            app.after_handoff(handoff, status);
            continue;
        }
        if app.flush_input {
            // A confirmation just opened: queued keys must not answer it.
            app.flush_input = false;
            while event::poll(Duration::ZERO)? {
                let _ = event::read()?;
            }
        }
        if event::poll(Duration::from_millis(50))? {
            let event = event::read()?;
            if selection.event(&event) {
                continue;
            }
            match event {
                Event::Key(key) => app.key(key),
                Event::Resize(..) => {}
                _ => {}
            }
        }
    }
}
