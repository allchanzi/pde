use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use std::ops::Range;

use ratatui::style::Style;

use crate::ui::tui::features::response::{SEPARATOR, State, find, header_text};
use crate::ui::tui::shared::ui::UiTheme;
use bruno_core::http::Response;
use tuikit::Status;

#[allow(clippy::too_many_arguments)]
pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &UiTheme,
    response: Option<&Response>,
    error: Option<&str>,
    sending: bool,
    state: &mut State,
    focused: bool,
) -> Rect {
    let outer = panels::frame("[4] Response", focused, area.width, theme.kit());
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if let Some(error) = error {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    format!("{} Request failed", Status::Error.glyph(theme.kit().ascii)),
                    theme.status_style(599),
                )),
                Line::from(error.to_string()),
            ])
            .wrap(Wrap { trim: true }),
            inner,
        );
        return inner;
    }

    let Some(response) = response else {
        let text = if sending {
            format!("{} sending…", Status::Loading.glyph(theme.kit().ascii))
        } else {
            "No response yet. [s]end runs the loaded request.".to_string()
        };
        frame.render_widget(Paragraph::new(text).style(theme.muted()), inner);
        return inner;
    };

    let [status_area, body_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .areas(inner);

    frame.render_widget(Paragraph::new(status_line(response, theme)), status_area);
    state.layout(response, body_area.width, body_area.height);
    let (range, offset) = state.visible();
    let body = Paragraph::new(visible_lines(response, state, range, theme))
        .wrap(Wrap { trim: false })
        .scroll((offset.min(u16::MAX.into()) as u16, 0));
    frame.render_widget(body, body_area);
    body_area
}

fn status_line<'a>(response: &'a Response, theme: &UiTheme) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!("{} {}", response.status, response.status_text),
            theme.status_style(response.status),
        ),
        Span::raw("  "),
        Span::styled(format!("{} ms", response.time_ms), theme.muted()),
        Span::raw("  "),
        Span::styled(format!("{} B", response.size), theme.muted()),
        Span::raw("  "),
        Span::styled(
            response.content_type.clone().unwrap_or_default(),
            theme.muted(),
        ),
    ])
}

/// Only the lines that reach into the view, so large bodies stay cheap to draw.
fn visible_lines(
    response: &Response,
    state: &State,
    range: Range<usize>,
    theme: &UiTheme,
) -> Vec<Line<'static>> {
    let headers = state.header_lines();
    let mut lines = Vec::with_capacity(range.len());
    for index in range.start.min(headers)..range.end.min(headers) {
        lines.push(match response.headers.get(index) {
            Some((name, value)) => {
                let text = header_text(name, value);
                let split = name.len() + 2;
                Line::from(vec![
                    Span::styled(text[..split].to_string(), theme.accent()),
                    Span::raw(text[split..].to_string()),
                ])
            }
            None => Line::from(Span::styled(SEPARATOR, theme.muted())),
        });
    }
    let first = range.start.saturating_sub(headers);
    let count = range.end.saturating_sub(headers.max(range.start));
    let query = state.highlight.as_deref().unwrap_or("");
    for (index, text) in response.body.lines().enumerate().skip(first).take(count) {
        let style = if state.current_match() == Some(index) {
            theme.search_current()
        } else {
            theme.search_match()
        };
        lines.push(highlighted(text, query, style));
    }
    lines
}

fn highlighted(text: &str, query: &str, style: Style) -> Line<'static> {
    let mut spans = Vec::new();
    let mut at = 0;
    for range in find(text, query) {
        if range.start > at {
            spans.push(Span::raw(text[at..range.start].to_string()));
        }
        spans.push(Span::styled(text[range.clone()].to_string(), style));
        at = range.end;
    }
    if at < text.len() || spans.is_empty() {
        spans.push(Span::raw(text[at..].to_string()));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::ui::tui::features::response::Direction;

    #[test]
    fn renders_only_the_scrolled_slice_with_the_current_match_highlighted() {
        let body = (0..50)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let response = Response {
            status: 200,
            status_text: "OK".into(),
            headers: vec![("content-type".into(), "text/plain".into())],
            body: body.clone(),
            time_ms: 1,
            size: body.len(),
            content_type: None,
        };
        let theme = UiTheme;
        let mut state = State::default();
        state.show_headers = true;
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal
            .draw(|frame| {
                render(
                    frame,
                    frame.area(),
                    &theme,
                    Some(&response),
                    None,
                    false,
                    &mut state,
                    true,
                );
            })
            .unwrap();
        state
            .search(&response, "line 30", Direction::Start)
            .unwrap();
        terminal
            .draw(|frame| {
                render(
                    frame,
                    frame.area(),
                    &theme,
                    Some(&response),
                    None,
                    false,
                    &mut state,
                    true,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..10)
            .map(|y| (0..40).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let hit = rows
            .iter()
            .position(|row| row.contains("line 30"))
            .expect("match on screen");
        assert!(
            !rows.iter().any(|row| row.contains("content-type")),
            "headers scrolled away"
        );
        let x = rows[hit].find("line 30").unwrap() as u16;
        assert!(
            buffer[(x, hit as u16)]
                .style()
                .add_modifier
                .contains(ratatui::style::Modifier::REVERSED)
        );
    }
}
