use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};

use super::{Access, Field, Mode, State};
use crate::ui::tui::shared::ui::UiTheme;

pub fn render(frame: &mut Frame<'_>, theme: &UiTheme, state: &mut State) -> Rect {
    let area = centered_rect(74, 72, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" Secrets · {} ", state.title))
        .border_style(theme.focused_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [list_area, form_area, help_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),
            Constraint::Length(8),
            Constraint::Length(3),
        ])
        .areas(inner);

    let items = if state.entries.is_empty() {
        let empty = if state.is_read_only() {
            "No references configured for this environment."
        } else {
            "No secrets yet. Press a to add one."
        };
        vec![ListItem::new(Span::styled(empty, theme.muted()))]
    } else if let Access::ReadOnly { status, .. } = &state.access {
        let key_width = state
            .entries
            .iter()
            .map(|entry| entry.key.chars().count())
            .max()
            .unwrap_or(0);
        state
            .entries
            .iter()
            .map(|entry| {
                let mut spans = vec![Span::styled(
                    format!("{:<key_width$}  ", entry.key),
                    theme.title(),
                )];
                if !entry.value.is_empty() {
                    spans.push(Span::raw(format!("{}  ", entry.value)));
                }
                let label = status.get(&entry.key).map_or("", String::as_str);
                spans.push(Span::styled(label.to_string(), theme.muted()));
                ListItem::new(Line::from(spans))
            })
            .collect()
    } else {
        state
            .entries
            .iter()
            .map(|entry| {
                let masked = "•".repeat(entry.value.chars().count().max(1));
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{}=", entry.key), theme.title()),
                    Span::raw(masked),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(if state.is_read_only() {
                    "References"
                } else {
                    "Values"
                })
                .border_style(theme.inactive_border()),
        )
        .highlight_style(theme.selected())
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, list_area, &mut state.list);

    let [key_area, value_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Length(3)])
        .areas(form_area);

    let editing_key = matches!(
        state.mode,
        Mode::Edit {
            field: Field::Key,
            ..
        }
    );
    let editing_value = matches!(
        state.mode,
        Mode::Edit {
            field: Field::Value,
            ..
        }
    );
    let key_text = if editing_key {
        format!("{}\u{2588}", state.key_input)
    } else {
        state.key_input.clone()
    };
    let value_text = if editing_value {
        format!("{}\u{2588}", "•".repeat(state.value_input.chars().count()))
    } else if matches!(state.mode, Mode::Edit { .. }) {
        "•".repeat(state.value_input.chars().count().max(1))
    } else {
        String::new()
    };

    frame.render_widget(
        Paragraph::new(key_text)
            .block(field_block(theme, "Key", editing_key))
            .wrap(Wrap { trim: false }),
        key_area,
    );
    frame.render_widget(
        Paragraph::new(value_text)
            .block(field_block(theme, "Value", editing_value))
            .wrap(Wrap { trim: false }),
        value_area,
    );

    if let Access::ReadOnly { errors, hint, .. } = &state.access
        && matches!(state.mode, Mode::Browse)
    {
        let detail = state
            .selected_key()
            .and_then(|key| errors.get(key).map(|error| format!("{key}: {error}")))
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(vec![Line::from(detail), Line::from("")])
                .block(field_block(theme, "Status", false))
                .wrap(Wrap { trim: true }),
            key_area,
        );
        frame.render_widget(
            Paragraph::new(hint.as_str())
                .style(theme.muted())
                .block(field_block(theme, "Source", false))
                .wrap(Wrap { trim: true }),
            value_area,
        );
    }

    let help = match state.mode {
        Mode::Browse if state.is_read_only() => {
            "Read-only • [j/k] move • [r]eload • [Enter] session value • [q/Esc] close".to_string()
        }
        Mode::Edit { .. } if state.is_read_only() => {
            "Session value • not saved to the source • [Enter] set • [Ctrl+c] cancel • [Esc] close (kept)".to_string()
        }
        Mode::Browse if state.delete_pending => {
            let key = state
                .list
                .selected()
                .and_then(|index| state.entries.get(index))
                .map_or("", |entry| entry.key.as_str());
            format!("[y]es / [n]o • Delete secret \"{key}\"?")
        }
        Mode::Browse => {
            "Secrets • [j/k] move • [Enter/e]dit • [a]dd • [d]elete • [q/Esc] close".to_string()
        }
        Mode::Edit { .. } => "Secret edit • [Tab] field • [Enter] save • [Ctrl+c] cancel • [Esc] close (kept)".to_string(),
    };
    frame.render_widget(
        Paragraph::new(help)
            .style(theme.muted())
            .wrap(Wrap { trim: true }),
        help_area,
    );
    Block::bordered().inner(match state.mode {
        Mode::Edit {
            field: Field::Key, ..
        } => key_area,
        Mode::Edit { .. } => value_area,
        Mode::Browse => list_area,
    })
}

fn field_block(theme: &UiTheme, title: &str, focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme.focused_border()
        } else {
            theme.inactive_border()
        })
        .title(title.to_string())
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
