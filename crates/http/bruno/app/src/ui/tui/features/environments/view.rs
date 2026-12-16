use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{List, ListItem},
};

use super::{State, Summary};
use crate::ui::tui::shared::ui::UiTheme;
use bruno_core::bruno::Collection;

/// Render the left-upper pane: the environments of the active collection, marking the
/// active one and showing its variables underneath.
#[allow(clippy::too_many_arguments)]
pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &UiTheme,
    collection: Option<&Collection>,
    active_environment: Option<usize>,
    summary: &Summary,
    state: &mut State,
    focused: bool,
) {
    let Some(collection) = collection else {
        let list = List::new(vec![ListItem::new(Span::styled(
            "Enter a collection to see environments",
            theme.muted(),
        ))])
        .block(panels::frame(
            "[1] Environments",
            focused,
            area.width,
            theme.kit(),
        ));
        frame.render_stateful_widget(list, area, &mut state.list);
        return;
    };

    let selected = state.list.selected();
    let mut items: Vec<ListItem> = Vec::new();

    // Borders and the highlight symbol take four cells, the active marker two more.
    let row_width = usize::from(area.width.saturating_sub(6));
    for (index, environment) in collection.environments.iter().enumerate() {
        let active_marker = if Some(index) == active_environment {
            Span::styled("● ", theme.accent())
        } else {
            Span::raw("  ")
        };
        let mut spans = vec![active_marker, Span::raw(environment.name.clone())];
        // The badge goes first when the pane is narrow; the name is never truncated
        // for it.
        if let Some((badge, danger)) = summary.badges.get(index) {
            let marker = if *danger { " !" } else { "" };
            let used = environment.name.chars().count() + badge.chars().count() + marker.len();
            if used < row_width {
                spans.push(Span::raw(" ".repeat(row_width - used)));
                spans.push(Span::styled(badge.clone(), theme.muted()));
                spans.push(Span::styled(marker, theme.danger()));
            }
        }
        items.push(ListItem::new(Line::from(spans)));
    }

    // Secrets are only loaded for the active environment; they come before the vars
    // because a short pane cuts the list off at the bottom.
    if selected.is_some() && selected == active_environment && !summary.secrets.is_empty() {
        let badge = active_environment
            .and_then(|index| summary.badges.get(index))
            .map_or("", |(badge, _)| badge.as_str());
        items.push(ListItem::new(Span::styled(
            format!("  ── secrets · {badge} ──"),
            theme.muted(),
        )));
        let key_width = summary
            .secrets
            .iter()
            .map(|(key, _)| key.chars().count())
            .max()
            .unwrap_or(0);
        for (key, status) in &summary.secrets {
            items.push(ListItem::new(Line::from(vec![
                Span::styled(format!("  {key:<key_width$}  "), theme.muted()),
                Span::raw(status.clone()),
            ])));
        }
    }

    if collection.environments.is_empty() {
        items.push(ListItem::new(Span::styled(
            "No environments",
            theme.muted(),
        )));
    }

    // Show variables of the highlighted environment as non-selectable detail rows.
    if let Some(environment) = selected.and_then(|index| collection.environments.get(index)) {
        items.push(ListItem::new(Span::styled("  ── vars ──", theme.muted())));
        for entry in &environment.vars {
            let value = if environment.is_secret(&entry.name) {
                "<secret>".to_string()
            } else if entry.value.is_empty() {
                "<empty>".to_string()
            } else {
                entry.value.clone()
            };
            items.push(ListItem::new(Line::from(vec![
                Span::styled(format!("  {}: ", entry.name), theme.muted()),
                Span::raw(value),
            ])));
        }
    }

    let list = List::new(items)
        .block(panels::frame(
            "[1] Environments",
            focused,
            area.width,
            theme.kit(),
        ))
        .highlight_style(theme.selected())
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, area, &mut state.list);
}
