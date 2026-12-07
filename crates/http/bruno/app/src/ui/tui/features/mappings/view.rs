use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};

use super::{Field, Mode, Scope, State};
use crate::ui::tui::shared::ui::UiTheme;
use bruno_core::bruno::MappingTarget;

pub fn render(frame: &mut Frame<'_>, theme: &UiTheme, state: &mut State) -> Rect {
    let area = centered_rect(82, 80, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Response mappings ")
        .border_style(theme.focused_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [list_area, form_area, help_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),
            Constraint::Length(18),
            Constraint::Length(3),
        ])
        .areas(inner);

    let items = if state.entries.is_empty() {
        vec![ListItem::new(Span::styled(
            "No mappings yet. Press a to add one.",
            theme.muted(),
        ))]
    } else {
        state
            .entries
            .iter()
            .map(|entry| {
                let target = match entry.target {
                    MappingTarget::Runtime => "runtime",
                    MappingTarget::Environment => {
                        if entry.persist {
                            "env+persistent"
                        } else {
                            "env"
                        }
                    }
                };
                ListItem::new(vec![
                    Line::from(vec![
                        Span::styled(format!("{} ← ", entry.name), theme.title()),
                        Span::raw(bruno_core::bruno::mapping_expr_to_string(&entry.expr)),
                    ]),
                    Line::from(Span::styled(format!("  target: {target}"), theme.muted())),
                ])
            })
            .collect()
    };

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(match state.scope {
                    Scope::Request => "Current request mappings",
                    Scope::Collection => "Current collection mappings",
                })
                .border_style(theme.inactive_border()),
        )
        .highlight_style(theme.selected())
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, list_area, &mut state.list);

    let [name_area, source_area, meta_area, preview_area, write_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(7),
        ])
        .areas(form_area);

    let editing_name = matches!(
        state.mode,
        Mode::Edit {
            field: Field::Name,
            ..
        }
    );
    let editing_source = matches!(
        state.mode,
        Mode::Edit {
            field: Field::Source,
            ..
        }
    );
    let name_text = if editing_name {
        format!("{}\u{2588}", state.name_input)
    } else {
        state.name_input.clone()
    };
    let source_text = if editing_source {
        format!("{}\u{2588}", state.source_input)
    } else {
        state.source_input.clone()
    };

    frame.render_widget(
        Paragraph::new(name_text)
            .block(field_block(theme, "Variable", editing_name))
            .wrap(Wrap { trim: false }),
        name_area,
    );
    frame.render_widget(
        Paragraph::new(source_text)
            .block(field_block(
                theme,
                "Source (e.g. res.body.token, res.getHeader(\"location\"), \"Bearer \" + res.body.token)",
                editing_source,
            ))
            .wrap(Wrap { trim: false }),
        source_area,
    );
    frame.render_widget(
        Paragraph::new(format!(
            "Target: {}   Persist: {}",
            match state.target {
                MappingTarget::Runtime => "runtime/session",
                MappingTarget::Environment => "environment",
            },
            if state.persist { "yes" } else { "no" }
        )),
        meta_area,
    );
    frame.render_widget(
        Paragraph::new(
            state
                .preview
                .clone()
                .unwrap_or_else(|| "Preview: unavailable".to_string()),
        )
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("Preview")
                .border_style(theme.inactive_border()),
        )
        .wrap(Wrap { trim: false }),
        preview_area,
    );
    frame.render_widget(
        Paragraph::new(write_preview(state))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Will write")
                    .border_style(theme.inactive_border()),
            )
            .wrap(Wrap { trim: false }),
        write_area,
    );

    let help = match state.mode {
        Mode::Browse if state.delete_pending => {
            let name = state
                .list
                .selected()
                .and_then(|index| state.entries.get(index))
                .map_or("", |entry| entry.name.as_str());
            format!("[y]es / [n]o • Delete mapping \"{name}\"?")
        }
        Mode::Browse => match state.scope {
            Scope::Request => {
                "Request mappings • [j/k] move • [Enter/e]dit • [a]dd • [d]elete • [y] source picker • [q/Esc] close".to_string()
            }
            Scope::Collection => {
                "Collection mappings • [j/k] move • [Enter/e]dit • [a]dd • [d]elete • [y] source picker • [q/Esc] close".to_string()
            }
        },
        Mode::Edit { .. } => {
            "Mapping edit • [Tab] field • [Ctrl+t] target • [Ctrl+p] persist • [Ctrl+y] source picker • [Enter] save • [Ctrl+c] cancel • [Esc] close (kept)".to_string()
        }
    };
    frame.render_widget(
        Paragraph::new(help)
            .style(theme.muted())
            .wrap(Wrap { trim: true }),
        help_area,
    );
    Block::bordered().inner(match state.mode {
        Mode::Edit {
            field: Field::Name, ..
        } => name_area,
        Mode::Edit { .. } => source_area,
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

fn write_preview(state: &State) -> String {
    let mut mappings = state.entries.clone();
    if let Mode::Edit { index, .. } = state.mode.clone()
        && let Some(expr) = bruno_core::bruno::parse_mapping_expr(state.source_input.trim())
    {
        let name = state.name_input.trim();
        if !name.is_empty() {
            let draft = bruno_core::bruno::Mapping {
                target: state.target,
                name: name.to_string(),
                persist: state.target == MappingTarget::Environment && state.persist,
                expr,
            };
            match index {
                Some(index) if index < mappings.len() => mappings[index] = draft,
                _ => mappings.push(draft),
            }
        }
    }
    bruno_core::bruno::render_post_response_block(&mappings)
}
