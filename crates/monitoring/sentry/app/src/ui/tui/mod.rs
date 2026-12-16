//! The terminal UI: screen state, keys and drawing on top of sentui-core.

mod app;
mod draw;
mod features;
mod shared;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};

use self::app::{App, Effect};

pub fn run(dir: &Path) -> anyhow::Result<()> {
    let app = App::new(
        sentry_core::config::auth()?,
        sentry_core::config::load()?,
        dir,
    )?;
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
        app.tick();
        terminal.draw(|frame| {
            draw::draw(frame, &app);
            selection.capture(frame.buffer_mut(), app.text_area.get());
            selection.paint(
                frame,
                ratatui::style::Style::new().add_modifier(ratatui::style::Modifier::REVERSED),
            );
        })?;
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        // Only presses: a held key's repeats and releases never act.
        let event = event::read()?;
        if selection.event(&event) {
            continue;
        }
        let Event::Key(key) = event else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        let size = terminal.size()?;
        match app.key(key, tuikit::fits(size.width, size.height)) {
            Some(Effect::Quit) => return Ok(()),
            Some(Effect::Editor(program, args)) => {
                crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture)?;
                ratatui::restore();
                let status = Command::new(&program).args(&args).status();
                *terminal = ratatui::init();
                crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
                terminal.clear()?;
                match status {
                    Ok(s) if s.success() => {}
                    Ok(s) => {
                        app.message = Some(tuikit::Message::new(
                            tuikit::Status::Warning,
                            format!("{program} exited with {s}"),
                        ))
                    }
                    Err(e) => {
                        app.message = Some(tuikit::Message::new(
                            tuikit::Status::Error,
                            format!("Cannot start {program}: {e}"),
                        ))
                    }
                }
            }
            None => {}
        }
    }
}
