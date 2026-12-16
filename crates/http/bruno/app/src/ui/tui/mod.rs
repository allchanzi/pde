pub mod app;
pub mod features;
pub mod leader;
pub mod shared;

use std::io::{self, Stdout};
use std::time::Duration;

use anyhow::{Context, Result};
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

use crate::ui::tui::app::{App, Effect, Focus, Overlay};
use crate::ui::tui::features::{
    collections, environments, mappings, prompt, request, response, secret_mapping, secrets,
    value_picker, variables,
};

type AppTerminal = Terminal<CrosstermBackend<Stdout>>;

pub fn run(app: App) -> Result<()> {
    let mut terminal = init_terminal()?;
    let result = event_loop(&mut terminal, app);
    restore_terminal(&mut terminal)?;
    result
}

fn init_terminal() -> Result<AppTerminal> {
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

fn restore_terminal(terminal: &mut AppTerminal) -> Result<()> {
    disable_raw_mode().context("failed to disable raw mode")?;
    execute!(
        terminal.backend_mut(),
        crossterm::event::DisableMouseCapture,
        LeaveAlternateScreen
    )
    .context("failed to leave alternate screen")?;
    terminal.show_cursor().context("failed to show cursor")
}

fn event_loop(terminal: &mut AppTerminal, mut app: App) -> Result<()> {
    let mut selection = tuikit::TextSelection::default();
    loop {
        app.poll_send()?;
        terminal.draw(|frame| {
            render(frame, &mut app);
            selection.capture(frame.buffer_mut(), app.text_area.get());
            selection.paint(
                frame,
                ratatui::style::Style::new().add_modifier(ratatui::style::Modifier::REVERSED),
            );
        })?;

        if let Some(effect) = next_effect(&mut app, &mut selection)?
            && effect == Effect::Quit
        {
            return Ok(());
        }
    }
}

fn next_effect(app: &mut App, selection: &mut tuikit::TextSelection) -> Result<Option<Effect>> {
    if !event::poll(Duration::from_millis(100))? {
        return Ok(None);
    }

    let event = event::read()?;
    if selection.event(&event) {
        return Ok(None);
    }
    let Event::Key(key) = event else {
        return Ok(None);
    };

    // Nothing is visible below the minimum size, so only quitting is safe.
    let (width, height) = crossterm::terminal::size()?;
    if !tuikit::fits(width, height) && key.code != crossterm::event::KeyCode::Char('q') {
        return Ok(None);
    }
    if key.kind != KeyEventKind::Press {
        return Ok(None);
    }
    // A failed save is shown, not fatal: quitting would drop the session's values.
    match app.handle_key(key) {
        Ok(effect) => Ok(Some(effect)),
        Err(error) => {
            app.fail(format!("Error: {error:#}"));
            Ok(None)
        }
    }
}

fn render(frame: &mut Frame<'_>, app: &mut App) {
    app.text_area.set(ratatui::layout::Rect::default());
    if tuikit::too_small(frame, frame.area()) {
        return;
    }
    let [main, hints, footer] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());

    let has_response = app.response.is_some() || app.error.is_some();
    // Two columns when wide; one stacked column (focused pane enlarged) when narrow.
    let focus_index = match app.focus {
        Focus::Environments => 0,
        Focus::Collections => 1,
        Focus::Request => 2,
        Focus::Response => 3,
    };
    let right = if has_response {
        vec![50, 50]
    } else {
        vec![90, 10]
    };
    let [env_area, coll_area, req_area, resp_area] = panels::Flow::new([vec![30, 70], right])
        .column_weights([40, 60])
        .wide_from(100)
        .layout(main, Some(focus_index))[..]
    else {
        return;
    };

    app.message
        .take_if(|message| message.expired(std::time::Instant::now()));
    crate::ui::tui::leader::draw_hints(frame, hints, app);
    crate::ui::tui::leader::draw_status(frame, footer, app);

    let focused_area = match app.focus {
        Focus::Environments => env_area,
        Focus::Collections => coll_area,
        Focus::Request => req_area,
        Focus::Response => resp_area,
    };
    app.pane_rows = usize::from(focused_area.height.saturating_sub(2));
    app.text_area.set(Block::bordered().inner(focused_area));

    let focus = app.focus;
    let sending = app.sending;
    let active_collection = app.active_collection;
    let active_environment = app.active_environment;
    let environments_summary = app.environments_summary();

    let App {
        theme,
        root,
        collections,
        collections_state,
        environments_state,
        request_state,
        response_state,
        response,
        error,
        overlay,
        ..
    } = app;

    let active = active_collection.and_then(|index| collections.get(index));
    environments::view::render(
        frame,
        env_area,
        theme,
        active,
        active_environment,
        &environments_summary,
        environments_state,
        focus == Focus::Environments,
    );
    collections::view::render(
        frame,
        coll_area,
        theme,
        root,
        collections,
        collections_state,
        focus == Focus::Collections,
    );
    let request_text_area = request::view::render(
        frame,
        req_area,
        theme,
        request_state,
        focus == Focus::Request,
        sending,
    );
    let response_text_area = response::view::render(
        frame,
        resp_area,
        theme,
        response.as_ref(),
        error.as_deref(),
        sending,
        response_state,
        focus == Focus::Response,
    );

    app.text_area.set(match focus {
        Focus::Request => request_text_area,
        Focus::Response => response_text_area,
        _ => app.text_area.get(),
    });
    let overlay_area = match overlay {
        Overlay::Help => {
            render_help_popup(frame, main, app);
            app.help_popup.text_area.get()
        }
        Overlay::Prompt(state) => prompt::view::render(frame, theme, state),
        Overlay::Curl(command) => render_curl_popup(frame, theme, command),
        Overlay::Mappings(state) => mappings::view::render(frame, theme, state),
        Overlay::SecretMapping(state) => secret_mapping::view::render(frame, theme, state),
        Overlay::CollectionMappings(state) => mappings::view::render(frame, theme, state),
        Overlay::MappingValuePicker(state) => value_picker::view::render(
            frame,
            "Mapping sources",
            "Source picker  [j/k] move  [Enter/y] insert  [q/Esc] close",
            theme,
            state,
        ),
        Overlay::Secrets(state) => secrets::view::render(frame, theme, state),
        Overlay::Variables(state) => variables::view::render(frame, theme, state),
        Overlay::ValuePicker(state) => {
            let (title, help) = match state.purpose {
                value_picker::Purpose::Copy => (
                    "JSON values".to_string(),
                    "JSON copy • [j/k] move • [Enter/y] copy • [q/Esc] close".to_string(),
                ),
                value_picker::Purpose::Capture => {
                    let key = state
                        .selected()
                        .map(|entry| crate::ui::tui::app::capture_key(&entry.path))
                        .unwrap_or_default();
                    (
                        "Capture as secret".to_string(),
                        format!(
                            "[Enter] save as {key} • [j/k] move • [q/Esc] cancel, nothing saved"
                        ),
                    )
                }
            };
            value_picker::view::render(frame, &title, &help, theme, state)
        }
        Overlay::None => app.text_area.get(),
    };
    app.text_area.set(overlay_area);
    crate::ui::tui::leader::draw_which_key(frame, app);
    if let Some((confirm, _)) = &app.confirm {
        confirm.render(frame, main, tuikit::Theme::get());
        app.text_area.set(Rect::default());
    }
    if app.which_key.is_open() {
        app.text_area.set(Rect::default());
    }
}

fn render_help_popup(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let theme = tuikit::Theme::get();
    let (pane, bindings) = crate::ui::tui::leader::pane_bindings(app);
    let mut lines = vec![Line::from(Span::styled(
        format!("{pane} shortcuts"),
        app.theme.help_title(),
    ))];
    lines.extend(tuikit::help_lines(bindings, theme));
    if app.focus == Focus::Environments {
        lines.push(Line::from(Span::styled(
            format!(
                "  {} = where secrets come from (mapping in ~/.config/rtui/config.yaml); ! = production",
                app.active_mapping().badge()
            ),
            app.theme.muted(),
        )));
    }
    lines.extend([
        Line::from(""),
        Line::from(Span::styled("Everywhere", app.theme.help_title())),
    ]);
    lines.extend(tuikit::help_lines(
        crate::ui::tui::leader::EVERYWHERE,
        theme,
    ));
    app.help_popup
        .render(frame, area, " [?] Help ", lines, app.theme.help_title());
}

fn render_curl_popup(
    frame: &mut Frame<'_>,
    theme: &crate::ui::tui::shared::ui::UiTheme,
    command: &str,
) -> Rect {
    let area = centered_rect(80, 60, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.focused_border())
        .title(" curl  [y]ank  [Esc] close ");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    frame.render_widget(
        Paragraph::new(command.to_string())
            .style(theme.title())
            .wrap(Wrap { trim: false }),
        inner,
    );
    inner
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let [_, vertical, _] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .areas(area);

    let [_, horizontal, _] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .areas(vertical);

    horizontal
}

#[cfg(test)]
mod tests {
    use super::*;
    use bruno_core::{BrunoSandbox, Runner, bruno_cli::Options};
    use ratatui::backend::TestBackend;

    #[test]
    fn every_pane_title_starts_with_its_number_at_any_width() {
        let root = std::env::temp_dir().join(format!("rtui-title-tests-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let options = Options {
            executable: "bru".into(),
            sandbox: BrunoSandbox::Safe,
            global_env: None,
            workspace_path: None,
            secrets_env_file: None,
        };
        let mut app = App::new(root, Runner::Native, options).unwrap();
        for (width, height) in [(120, 30), (60, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    render(frame, &mut app);
                })
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            for title in [
                "[1] Environments",
                "[2] Collections",
                "[3] Request",
                "[4] Response",
            ] {
                assert!(text.contains(title), "{title} in {text}");
            }
            // Focus is shown by shape: the focused pane is rounded and marked.
            assert!(text.contains("╭ ▸ [2] Collections"), "{text}");
            assert!(text.contains("┌   [1] Environments"), "{text}");
            assert!(text.contains("[?] help"), "footer hints: {text}");
        }
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn at_80x24_the_url_stays_visible_whatever_field_is_selected() {
        let root = std::env::temp_dir().join(format!("rtui-url-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("api");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("bruno.json"),
            r#"{"name":"api","version":"1","type":"collection"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("Get.bru"),
            "meta {\n  name: Get\n  type: http\n  seq: 1\n}\n\npost {\n  url: http://127.0.0.1:9/users\n  body: json\n  auth: none\n}\n\nheaders {\n  x-a: 1\n}\n\nbody:json {\n  {\"a\": 1}\n}\n",
        )
        .unwrap();
        let options = Options {
            executable: "bru".into(),
            sandbox: BrunoSandbox::Safe,
            global_env: None,
            workspace_path: None,
            secrets_env_file: None,
        };
        let mut app = App::new(root.clone(), Runner::Native, options).unwrap();
        app.open_request(&dir.join("Get.bru")).unwrap();
        for _ in 0..3 {
            let rows = screen(&mut app, 80, 24);
            let text = rows.join("\n");
            let url_rows: Vec<_> = rows
                .iter()
                .filter(|row| row.contains("127.0.0.1:9/users"))
                .collect();
            assert_eq!(url_rows.len(), 1, "{:?}: {text}", app.request_state.field);
            assert!(text.contains("Headers"), "{text}");
            assert!(text.contains("Body [json]"), "{text}");
            app.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('j'),
                crossterm::event::KeyModifiers::NONE,
            ))
            .unwrap();
        }
        // An edit shows the modified mark in the pane title.
        app.request_state.url.push('x');
        let text = screen(&mut app, 80, 24).join("\n");
        assert!(text.contains("◆ modified"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
