mod actions;
mod dispatch;
mod guidance;
mod host_terminal;
mod input;
mod keymap;
mod navigation;
mod notify;
mod render;
mod ui;
mod ux;
mod vim;
mod windows;
mod workflow;
use crate::contracts::{config, provider};
use crate::features::agent_session;
use crate::features::terminal_workspace as terminal;
use crate::features::terminal_workspace as selection;
use crate::features::{agent_observability as observation, communication_map as map};
use crate::presentation::{shortcuts, theme, vim_text};
use config::Config;
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use host_terminal::HostTerminal;
use input::{Action, Navigation};
use provider::Provider;
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use theme::Theme;
use ui::Mode;

use crate::Result;

pub(crate) fn run() -> Result<()> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err("fleetui supports Linux and macOS only".into());
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--internal-observe-mcp" {
        observation::mcp_hook();
        return Ok(());
    }
    if args.len() == 1 && args[0] == "--internal-observe-hook" {
        observation::hook();
        return Ok(());
    }
    if args.len() == 1 && args[0] == "--internal-supervisor" {
        return agent_session::run_supervisor();
    }
    if let [flag, socket_flag, socket, journal_flag, journal] = args.as_slice()
        && flag == "--internal-supervisor"
        && socket_flag == "--socket"
        && journal_flag == "--journal"
    {
        return agent_session::run_detached_supervisor(
            std::path::Path::new(socket),
            std::path::Path::new(journal),
        );
    }
    if args.len() == 1 && matches!(args[0].to_str(), Some("--help" | "-h")) {
        print!("{}", crate::features::session_setup::help());
        return Ok(());
    }
    if args.len() == 1 && args[0] == "--version" {
        println!("fleetui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut config = Config::parse(args)?;
    config.launch.provider.get_or_insert_default();
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("an interactive terminal is required; use --help for usage".into());
    }
    let directory = agent_session::state_directory()?;
    let recovered = agent_session::recover(&directory)?;
    // Run CLI discovery before taking over the host terminal.
    let versions = Provider::ALL.map(|p| p.version().map_err(|e| e.to_string()));
    dispatch::run(config, versions, recovered)
}

#[cfg(test)]
mod shortcut_tests;
