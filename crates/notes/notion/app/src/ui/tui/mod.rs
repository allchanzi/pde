//! The terminal UI: `App` state, key routing and drawing.

mod app;
mod features;
mod shared;
mod ui;

use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};

use self::app::{App, Effect};
use self::shared::config;

/// Opens the TUI; with `capture`, quick capture to the Inbox and exit.
pub fn run(capture: bool) -> anyhow::Result<()> {
    let state = config::load()?;
    if capture && state.inbox.is_none() {
        anyhow::bail!("Inbox not set: run ntui, open a data source and press Space ,");
    }
    let (token, source) = config::token()?;
    let mut app = App::new(token, source, state)?;
    if capture {
        app.capture_only = true;
        let _ = app.run(app::Action::NewInbox);
    }
    let mut terminal = ratatui::init();
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
    let result = event_loop(&mut terminal, app);
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    ratatui::restore();
    result
}

fn event_loop(terminal: &mut ratatui::DefaultTerminal, mut app: App) -> anyhow::Result<()> {
    let mut selection = tuikit::TextSelection::default();
    loop {
        while let Ok(msg) = app.rx.try_recv() {
            app.receive(msg);
        }
        if app.quit {
            return Ok(());
        }
        app.tick();
        terminal.draw(|frame| {
            ui::draw(frame, &app);
            selection.capture(frame.buffer_mut(), app.text_area.get());
            selection.paint(
                frame,
                ratatui::style::Style::new().add_modifier(ratatui::style::Modifier::REVERSED),
            );
        })?;
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        let event = event::read()?;
        if selection.event(&event) {
            continue;
        }
        let Event::Key(key) = event else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue; // repeats and releases never act
        }
        let size = terminal.size()?;
        app.message = None;
        if let Some(Effect::Quit) = app.key(key, tuikit::fits(size.width, size.height)) {
            return Ok(());
        }
    }
}
