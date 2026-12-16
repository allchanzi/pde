use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::ui::tui::features::request::{Field, State};
use crate::ui::tui::shared::ui::UiTheme;
use tuikit::Status;

pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &UiTheme,
    state: &mut State,
    focused: bool,
    sending: bool,
) -> Rect {
    let title = request_title(state, sending, theme.kit().ascii);
    let outer = panels::frame(&title, focused, area.width, theme.kit());
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let Some(source) = state.source.clone() else {
        frame.render_widget(
            Paragraph::new("Select a request and press Enter to load it.")
                .style(theme.muted())
                .wrap(Wrap { trim: true }),
            inner,
        );
        return inner;
    };

    // Below 12 rows the boxes cannot all fit: idle fields shrink to one-line summaries
    // so the URL always stays on screen, and the selected field gets the rest.
    let compact = inner.height < 12;
    let [meta_area, url_area, headers_area, body_area] = if compact {
        compact_areas(inner, state.field)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(3),
                Constraint::Percentage(35),
                Constraint::Min(3),
            ])
            .areas(inner)
    };
    // A field drawn in 1-2 rows has no room for borders: it shows a summary line.
    let summary = |area: Rect| area.height < 3;

    let meta = Line::from(vec![
        Span::styled(
            format!(" {} ", source.method.as_str()),
            theme.method_style(source.method.as_str()),
        ),
        Span::raw(" "),
        Span::styled(
            format!("type:{:?}", source.req_type).to_lowercase(),
            theme.muted(),
        ),
        Span::raw("  "),
        Span::styled(format!("body:{}", state.body_mode_label()), theme.muted()),
        Span::raw("  "),
        Span::styled(
            source
                .path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default(),
            theme.muted(),
        ),
    ]);
    frame.render_widget(Paragraph::new(meta), meta_area);

    let url_text = if state.editing && state.field == Field::Url {
        format!("{}\u{2588}", state.url)
    } else {
        state.url.clone()
    };
    if summary(url_area) {
        frame.render_widget(
            summary_line(
                theme,
                "URL",
                &url_text,
                focused && state.field == Field::Url,
            ),
            url_area,
        );
    } else {
        frame.render_widget(
            Paragraph::new(url_text)
                .block(field_block(
                    theme,
                    "URL",
                    focused,
                    state.field == Field::Url,
                ))
                .wrap(Wrap { trim: false }),
            url_area,
        );
    }

    let headers_text = if state.editing && state.field == Field::Headers {
        format!("{}\u{2588}", state.headers)
    } else if state.headers.is_empty() {
        "(no headers)".to_string()
    } else {
        state.headers.clone()
    };
    if summary(headers_area) {
        let count = state
            .headers
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        frame.render_widget(
            summary_line(
                theme,
                "Headers",
                &format!("({count})"),
                focused && state.field == Field::Headers,
            ),
            headers_area,
        );
    } else {
        frame.render_widget(
            Paragraph::new(headers_text)
                .block(field_block(
                    theme,
                    "Headers (Name: Value, ~ = disabled)",
                    focused,
                    state.field == Field::Headers,
                ))
                .wrap(Wrap { trim: false }),
            headers_area,
        );
    }

    let body_focused = focused && state.field == Field::Body;
    let body_label = format!("Body [{}]", state.body_mode_label());
    if summary(body_area) {
        let lines = format!("({} lines)", state.body.lines().len());
        frame.render_widget(
            summary_line(theme, &body_label, &lines, body_focused),
            body_area,
        );
    } else {
        state
            .body
            .set_block(field_block(theme, &body_label, focused, body_focused));
        frame.render_widget(&state.body, body_area);
    }
    let selected = match state.field {
        Field::Url => url_area,
        Field::Headers => headers_area,
        Field::Body => body_area,
    };
    if summary(selected) {
        selected
    } else {
        Block::bordered().inner(selected)
    }
}

/// Meta, URL, Headers and Body rows for a short pane: one row per idle field, the
/// rest for the selected one; the meta row goes first when space runs out.
fn compact_areas(inner: Rect, field: Field) -> [Rect; 4] {
    let meta = u16::from(inner.height >= 6);
    let fields = [Field::Url, Field::Headers, Field::Body];
    let selected = inner.height.saturating_sub(meta + 2).max(1);
    let mut y = inner.y;
    let mut take = |rows: u16| {
        let rows = rows.min(inner.bottom().saturating_sub(y));
        let area = Rect::new(inner.x, y, inner.width, rows);
        y += rows;
        area
    };
    let meta_area = take(meta);
    let [url, headers, body] = fields.map(|f| take(if f == field { selected } else { 1 }));
    [meta_area, url, headers, body]
}

/// `▸ URL  https://…` on one row; the marker shows the selected field without colour.
fn summary_line(theme: &UiTheme, label: &str, value: &str, selected: bool) -> Line<'static> {
    let (marker, style) = if selected {
        (theme.kit().glyph("▸ ", "> "), theme.focused_border())
    } else {
        ("  ", theme.muted())
    };
    Line::from(vec![
        Span::styled(format!("{marker}{label}  "), style),
        Span::raw(value.to_string()),
    ])
}

fn request_title(state: &State, sending: bool, ascii: bool) -> String {
    let mut title = match &state.source {
        Some(request) => format!("[3] Request / {}", request.name),
        None => "[3] Request".to_string(),
    };
    if state.is_modified() {
        title.push_str(&format!(" {} modified", Status::Modified.glyph(ascii)));
    }
    if sending {
        title.push_str(&format!("  {} sending…", Status::Loading.glyph(ascii)));
    } else if state.editing {
        title.push_str(&format!("  editing {}", state.field.label()));
    }
    title
}

fn field_block(
    theme: &UiTheme,
    title: &str,
    pane_focused: bool,
    field_active: bool,
) -> Block<'static> {
    let style = if pane_focused && field_active {
        theme.focused_border()
    } else {
        theme.inactive_border()
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(style)
        .title(title.to_string())
}
