use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};

use super::{RowState, State, Step};
use crate::ui::tui::shared::ui::UiTheme;

pub fn render(frame: &mut Frame<'_>, theme: &UiTheme, state: &mut State) -> Rect {
    let area = centered_rect(90, 80, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(
            " Mapping · {} · {} · [ ] environment ",
            state.collection, state.environment
        ))
        .border_style(theme.focused_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [header_area, list_area, help_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .areas(inner);

    let scope = if state.unmapped_only {
        "[Tab] all ▸ unmapped"
    } else {
        "[Tab] all ◂ unmapped"
    };
    let filter = match state.step {
        Step::Filter => format!("/{}\u{2588}", state.filter),
        _ if !state.filter.is_empty() => format!("/{}", state.filter),
        _ => String::new(),
    };
    let unmapped = state
        .rows
        .iter()
        .filter(|row| row.state == RowState::Unmapped)
        .count();
    let counts = format!(
        "{} mapped · {unmapped} unmapped · {} shown",
        state.mapped_count(),
        state.visible.len()
    );
    // Highlight symbol (2) + name (28+1) + source (16+1) + reference + state (8).
    let reference_width = usize::from(list_area.width)
        .saturating_sub(2 + 29 + 17 + 1 + 8)
        .max(8);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(scope, theme.muted()),
                Span::raw("   "),
                Span::styled(filter, theme.title()),
                Span::raw("   "),
                Span::styled(counts, theme.muted()),
            ]),
            Line::from(Span::styled(
                format!(
                    "  {:<28} {:<16} {:<reference_width$} {}",
                    "VARIABLE", "SOURCE", "REFERENCE", "STATE"
                ),
                theme.muted(),
            )),
        ]),
        header_area,
    );

    let items = if state.visible.is_empty() {
        vec![ListItem::new(Span::styled(
            if state.rows.is_empty() {
                "No variables found in this collection."
            } else {
                "Nothing matches. [Ctrl+c] in the filter clears it; [Tab] shows all."
            },
            theme.muted(),
        ))]
    } else {
        state
            .visible
            .iter()
            .map(|&index| {
                let row = &state.rows[index];
                let style = match row.state {
                    RowState::Unmapped => theme.danger(),
                    RowState::Mapped | RowState::Included => theme.title(),
                    RowState::Bru | RowState::Runtime => theme.muted(),
                };
                ListItem::new(Line::from(vec![
                    Span::raw(format!("{:<28} ", truncate(&row.name, 28))),
                    Span::styled(format!("{:<16} ", truncate(&row.origin, 16)), theme.muted()),
                    Span::raw(format!(
                        "{:<reference_width$} ",
                        truncate(&row.reference, reference_width)
                    )),
                    Span::styled(row.state.label(), style),
                ]))
            })
            .collect()
    };
    frame.render_stateful_widget(
        List::new(items)
            .highlight_style(theme.selected())
            .highlight_symbol("> "),
        list_area,
        &mut state.list,
    );

    let help = match &state.step {
        Step::List => {
            "[Enter] map • [d] unmap • [u]ndo • [/] filter • [Tab] unmapped • [ ] env • [q] close"
        }
        Step::Filter => {
            "Filter • type to narrow • [Enter] keep • [Ctrl+c] clear • [Esc] close (kept)"
        }
        Step::Source { .. } => {
            "Source • [j/k] move • [Enter] choose • [q] back • [Esc] close (kept)"
        }
        Step::Keys { .. } => {
            "Key • type to filter • [↑/↓] or [Ctrl-n/p] move • [Enter] choose • [Ctrl+c] back • [Esc] close (kept)"
        }
        Step::Input { .. } => "[Enter] save • [Ctrl+c] back • [Esc] close (kept)",
    };
    frame.render_widget(
        Paragraph::new(help)
            .style(theme.muted())
            .wrap(Wrap { trim: true }),
        help_area,
    );

    let var = state
        .selected_row()
        .map(|row| row.name.clone())
        .unwrap_or_default();
    match state.step.clone() {
        Step::Source { selected } => {
            let choices = state.choices();
            let lines = choices
                .iter()
                .map(|choice| choice.label())
                .collect::<Vec<_>>();
            return picker(
                frame,
                theme,
                &format!(" {var} › source "),
                None,
                &lines,
                selected,
            );
        }
        Step::Keys {
            source,
            keys,
            filter,
            selected,
        } => {
            let matches = State::matching_keys(&keys, &filter);
            let prompt = format!("> {filter}\u{2588}   {} / {}", matches.len(), keys.len());
            return picker(
                frame,
                theme,
                &format!(" {var} › {source} › key "),
                Some(&prompt),
                &matches,
                selected,
            );
        }
        Step::Input { kind, text } => {
            let area = centered_rect(70, 20, frame.area());
            let area = Rect {
                height: area.height.clamp(5, 7),
                ..area
            };
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(kind.label(), theme.muted())),
                    Line::from(format!("{text}\u{2588}")),
                ])
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(format!(" {var} "))
                        .border_style(theme.focused_border()),
                ),
                area,
            );
            return Block::bordered().inner(area);
        }
        Step::List | Step::Filter => {}
    }
    inner
}

fn picker(
    frame: &mut Frame<'_>,
    theme: &UiTheme,
    title: &str,
    prompt: Option<&str>,
    lines: &[String],
    selected: usize,
) -> Rect {
    let mut area = centered_rect(60, 60, frame.area());
    // Fit the content: borders, the optional prompt, and the lines (at least one).
    let wanted =
        2 + u16::from(prompt.is_some()) + lines.len().max(1).min(usize::from(u16::MAX)) as u16;
    if wanted < area.height {
        area.y += (area.height - wanted) / 2;
        area.height = wanted;
    }
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title.to_string())
        .border_style(theme.focused_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let (prompt_area, list_area) = match prompt {
        Some(_) => {
            let [prompt_area, list_area] = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(1), Constraint::Min(1)])
                .areas(inner);
            (Some(prompt_area), list_area)
        }
        None => (None, inner),
    };
    if let (Some(prompt), Some(prompt_area)) = (prompt, prompt_area) {
        frame.render_widget(
            Paragraph::new(prompt.to_string()).style(theme.title()),
            prompt_area,
        );
    }
    let items = if lines.is_empty() {
        vec![ListItem::new(Span::styled("No matches", theme.muted()))]
    } else {
        lines
            .iter()
            .map(|line| ListItem::new(line.clone()))
            .collect()
    };
    let mut list_state = ListState::default();
    list_state.select((!lines.is_empty()).then_some(selected.min(lines.len().saturating_sub(1))));
    frame.render_stateful_widget(
        List::new(items)
            .highlight_style(theme.selected())
            .highlight_symbol("> "),
        list_area,
        &mut list_state,
    );
    list_area
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out = text
        .chars()
        .take(width.saturating_sub(1))
        .collect::<String>();
    out.push('…');
    out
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
