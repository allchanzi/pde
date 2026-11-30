use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};

use super::State;
use crate::ui::tui::shared::ui::UiTheme;

pub fn render(
    frame: &mut Frame<'_>,
    area_title: &str,
    help_text: &str,
    theme: &UiTheme,
    state: &mut State,
) -> Rect {
    let area = centered_rect(76, 76, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {area_title} "))
        .border_style(theme.focused_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [list_area, preview_area, help_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),
            Constraint::Length(3),
            Constraint::Length(3),
        ])
        .areas(inner);

    let items = if state.entries.is_empty() {
        vec![ListItem::new(Span::styled(
            "No scalar JSON values found.",
            theme.muted(),
        ))]
    } else {
        state
            .entries
            .iter()
            .map(|entry| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{} = ", entry.path), theme.title()),
                    Span::raw(truncate(&entry.value, 80)),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("Paths")
                .border_style(theme.inactive_border()),
        )
        .highlight_style(theme.selected())
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, list_area, &mut state.list);

    let preview = state
        .selected()
        .map(|entry| entry.value.clone())
        .unwrap_or_default();
    frame.render_widget(
        Paragraph::new(preview)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Selected value")
                    .border_style(theme.inactive_border()),
            )
            .wrap(Wrap { trim: false }),
        preview_area,
    );
    frame.render_widget(
        Paragraph::new(help_text)
            .style(theme.muted())
            .wrap(Wrap { trim: true }),
        help_area,
    );
    Block::bordered().inner(preview_area)
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    value
        .chars()
        .take(max.saturating_sub(1))
        .collect::<String>()
        + "…"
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
