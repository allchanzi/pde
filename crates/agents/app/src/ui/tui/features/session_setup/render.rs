use super::Forms;
use crate::{
    clients::Provider,
    contracts::config::Config,
    presentation::{texts, theme::Theme},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Wrap},
};
fn modal(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}
pub(crate) fn render_forms(
    frame: &mut Frame<'_>,
    config: &Config,
    forms: &Forms,
    has_session: bool,
    theme: &Theme,
    help: bool,
    form_insert: bool,
) -> Option<Rect> {
    let area = frame.area();
    let mut text_area = None;
    if let Some(path) = &forms.form {
        let rect = modal(area, 76, 9);
        frame.render_widget(Clear, rect);
        let block = theme.block(texts::PROJECT_FORM_TITLE, true);
        let inner = block.inner(rect);
        text_area = Some(inner);
        frame.render_widget(block, rect);
        let [label, input, error, hints] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .areas(inner);
        frame.render_widget(Paragraph::new(texts::PROJECT_FORM_LABEL), label);
        let mut cursor = forms.form_cursor.min(path.len());
        while !path.is_char_boundary(cursor) {
            cursor = cursor.saturating_sub(1);
        }
        let column = Span::raw(&path[..cursor]).width();
        let left = column.saturating_sub(input.width.saturating_sub(1) as usize);
        frame.render_widget(
            Paragraph::new(format!("{}▏{}", &path[..cursor], &path[cursor..]))
                .scroll((0, left as u16))
                .style(Style::new().fg(theme.blue)),
            input,
        );
        if !help && (!config.ui.vim || form_insert) && input.width > 0 && input.height > 0 {
            frame.set_cursor_position((input.x + (column - left) as u16, input.y));
        }
        if let Some(message) = &forms.form_error {
            frame.render_widget(
                Paragraph::new(message.as_str())
                    .style(Style::new().fg(theme.red))
                    .wrap(Wrap { trim: false }),
                error,
            );
        }
        let text = if config.ui.vim && form_insert {
            texts::PROJECT_FORM_INSERT
        } else if config.ui.vim {
            texts::PROJECT_FORM_NORMAL
        } else {
            texts::PROJECT_FORM_DIRECT
        };
        frame.render_widget(Paragraph::new(text), hints);
    }
    if let Some(field) = forms.settings {
        let config = forms.settings_draft.as_ref().unwrap_or(config);
        let notes: Vec<_> = Provider::ALL
            .iter()
            .filter_map(|p| p.client().settings_note())
            .collect();
        let settings = crate::clients::setting_count();
        let rect = modal(area, 76, (settings + notes.len() + 8) as u16);
        text_area = Some(ratatui::widgets::Block::bordered().inner(rect));
        frame.render_widget(Clear, rect);
        let custom = config.launch.setting("mode") == "custom";
        let rows: Vec<(&str, &str)> = crate::clients::all_settings()
            .map(|s| (s.title, config.launch.setting(s.key)))
            .chain([(
                texts::SETTINGS_CONTROLS,
                if config.ui.vim {
                    texts::PROFILE_VIM
                } else {
                    texts::PROFILE_DIRECT
                },
            )])
            .collect();
        let highlight = Style::new()
            .fg(theme.blue)
            .bg(theme.surface)
            .add_modifier(Modifier::BOLD);
        let mut lines = rows
            .into_iter()
            .enumerate()
            .map(|(index, (label, value))| {
                let locked = index < settings && has_session;
                // Setting 0 is the mode; the policies after it count only in custom mode.
                let unused = (1..settings).contains(&index) && !custom;
                let selected = index == field;
                let mut spans = vec![
                    Span::raw(if selected { "❯ " } else { "  " }),
                    Span::raw(format!("{label:<24}")),
                    Span::styled(
                        format!("‹ {value} ›"),
                        if locked || unused {
                            Style::new().fg(theme.subtle)
                        } else {
                            Style::new().fg(theme.green)
                        },
                    ),
                ];
                if locked || unused {
                    spans.push(Span::styled(
                        if locked {
                            texts::SETTINGS_LOCKED
                        } else {
                            texts::SETTINGS_CUSTOM_ONLY
                        },
                        Style::new().fg(theme.subtle),
                    ));
                }
                let line = Line::from(spans);
                if selected {
                    line.style(highlight)
                } else {
                    line
                }
            })
            .collect::<Vec<_>>();
        lines.push(Line::from(""));
        lines.push(if field == settings + 1 {
            Line::styled(format!("❯ {}", texts::SETTINGS_APPLY), highlight)
        } else {
            Line::styled(
                format!("  {}", texts::SETTINGS_APPLY),
                Style::new().fg(theme.green).add_modifier(Modifier::BOLD),
            )
        });
        lines.extend([
            Line::from(""),
            Line::from(texts::SETTINGS_KEYS),
            Line::from(texts::SETTINGS_DRAFT),
        ]);
        lines.extend(notes.into_iter().map(Line::from));
        frame.render_widget(
            Paragraph::new(lines).block(theme.block(texts::SETTINGS_TITLE, true)),
            rect,
        );
    }
    text_area
}
