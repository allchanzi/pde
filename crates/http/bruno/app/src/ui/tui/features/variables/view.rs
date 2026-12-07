use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};

use super::State;
use crate::ui::tui::shared::ui::UiTheme;

pub fn render(frame: &mut Frame<'_>, theme: &UiTheme, state: &mut State) -> Rect {
    let area = centered_rect(72, 72, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Request variables ")
        .border_style(theme.focused_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [list_area, value_area, help_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),
            Constraint::Length(3),
            Constraint::Length(3),
        ])
        .areas(inner);

    let items = if state.entries.is_empty() {
        vec![ListItem::new(Span::styled(
            "No {{variables}} found in the current request.",
            theme.muted(),
        ))]
    } else {
        state
            .entries
            .iter()
            .map(|entry| {
                let value = if entry.secret {
                    "•".repeat(entry.value.chars().count().max(1))
                } else if entry.value.is_empty() {
                    "<empty>".to_string()
                } else {
                    entry.value.clone()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{} [{}] = ", entry.name, entry.source),
                        theme.title(),
                    ),
                    Span::raw(value),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("Variables")
                .border_style(theme.inactive_border()),
        )
        .highlight_style(theme.selected())
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, list_area, &mut state.list);

    let selected_is_secret = state
        .selected()
        .map(|(_, entry)| entry.secret)
        .unwrap_or(false);
    let value_text = if state.editing {
        let value = if selected_is_secret {
            "•".repeat(state.input.chars().count())
        } else {
            state.input.clone()
        };
        format!("{value}\u{2588}")
    } else {
        state
            .selected()
            .map(|(_, entry)| {
                if entry.secret {
                    "•".repeat(entry.value.chars().count().max(1))
                } else {
                    entry.value.clone()
                }
            })
            .unwrap_or_default()
    };
    frame.render_widget(
        Paragraph::new(value_text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Value")
                    .border_style(if state.editing {
                        theme.focused_border()
                    } else {
                        theme.inactive_border()
                    }),
            )
            .wrap(Wrap { trim: false }),
        value_area,
    );

    let help = if state.editing {
        "Var edit • [Enter] save to active environment • [Ctrl+c] cancel • [Esc] close (kept)"
    } else {
        "Vars • [j/k] move • [Enter/e]dit • [q/Esc] close"
    };
    frame.render_widget(
        Paragraph::new(help)
            .style(theme.muted())
            .wrap(Wrap { trim: true }),
        help_area,
    );
    if state.editing {
        Block::bordered().inner(value_area)
    } else {
        Block::bordered().inner(list_area)
    }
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
