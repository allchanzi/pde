//! Compact agent list shown beside the live assistant terminal.
use super::presentation::agent_name;
use crate::{
    contracts::{Category, Snapshot as Observation, evidence::Entity},
    presentation::theme::Theme,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Padding, Paragraph},
};

/// Width of the agent column, separator included.
pub(crate) const WIDTH: u16 = 28;
/// The column appears only when the terminal keeps at least this many columns.
const MIN_TERMINAL: u16 = 72;

/// Columns the agent list takes from a terminal block of `outer_width`.
pub(crate) fn columns(outer_width: u16, enabled: bool) -> u16 {
    if enabled && outer_width.saturating_sub(2) >= MIN_TERMINAL + WIDTH {
        WIDTH
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Working,
    Done,
    Failed,
    Idle,
    /// The assistant process itself has exited.
    Ended,
}
impl Status {
    fn glyph(self) -> &'static str {
        match self {
            Self::Working => "●",
            Self::Done => "✓",
            Self::Failed => "✗",
            Self::Idle => "○",
            Self::Ended => "■",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Idle => "idle",
            Self::Ended => "ended",
        }
    }
}

pub(crate) fn status(observation: &Observation, entity: &Entity) -> Status {
    let id = entity.key.strip_prefix("agent:").unwrap_or(&entity.key);
    let mut spawn = None;
    for &index in &entity.calls {
        let Some(call) = observation.communications.get(index) else {
            continue;
        };
        if observation.canonical_agent(&call.agent) == id && call.finished.is_none() {
            return Status::Working;
        }
        if !call.target.is_empty() && observation.canonical_agent(&call.target) == id {
            spawn = Some(call);
        }
    }
    // A subagent lives as long as the call that started it.
    match spawn.map(|call| call.status) {
        Some("ongoing") => Status::Working,
        Some("error") => Status::Failed,
        Some(_) => Status::Done,
        None => Status::Idle,
    }
}

/// Agents in tree order (parents before children) with their depth.
fn tree(entities: &[Entity]) -> Vec<(usize, &Entity)> {
    let children: std::collections::BTreeSet<&str> = entities
        .iter()
        .flat_map(|e| e.children.iter().map(String::as_str))
        .collect();
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    fn visit<'a>(
        entities: &'a [Entity],
        entity: &'a Entity,
        depth: usize,
        seen: &mut std::collections::BTreeSet<&'a str>,
        out: &mut Vec<(usize, &'a Entity)>,
    ) {
        if !seen.insert(entity.key.as_str()) {
            return;
        }
        out.push((depth, entity));
        for child in &entity.children {
            if let Some(child) = entities.iter().find(|e| &e.key == child) {
                visit(entities, child, depth + 1, seen, out);
            }
        }
    }
    // Main first, then other roots, then anything left in a cycle.
    let mut roots: Vec<&Entity> = entities
        .iter()
        .filter(|e| !children.contains(e.key.as_str()))
        .collect();
    roots.sort_by_key(|e| e.key != "agent:main");
    for root in roots.into_iter().chain(entities) {
        visit(entities, root, 0, &mut seen, &mut out);
    }
    out
}

pub(crate) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    observation: Option<&Observation>,
    ended: bool,
    theme: &Theme,
) {
    if area.width < 4 || area.height == 0 {
        return;
    }
    let block = Block::new()
        .borders(Borders::LEFT)
        .padding(Padding::left(1))
        .border_style(Style::new().fg(theme.surface));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = usize::from(inner.width);
    let mut lines = vec![Line::from(Span::styled(
        "Agents",
        Style::new().fg(theme.blue).add_modifier(Modifier::BOLD),
    ))];
    let entities = observation
        .map(|o| o.entities(Category::Agents))
        .unwrap_or_default();
    if entities.is_empty() {
        lines.push(Line::from(Span::styled(
            "No agents observed yet.",
            Style::new().fg(theme.subtle),
        )));
    }
    let rows = tree(&entities);
    let shown = usize::from(inner.height).saturating_sub(1);
    let hidden = rows.len().saturating_sub(shown);
    // Keep room for the overflow line when everything does not fit.
    let take = if hidden > 0 {
        shown.saturating_sub(1)
    } else {
        shown
    };
    for (depth, entity) in rows.iter().take(take) {
        let (glyph, color, label) = match (observation, entity.key.starts_with("agent:")) {
            (Some(observation), true) => {
                // Nothing keeps working once the process is gone.
                let status = match status(observation, entity) {
                    Status::Working | Status::Idle if ended => Status::Ended,
                    status => status,
                };
                let color = match status {
                    Status::Working => theme.yellow,
                    Status::Done => theme.green,
                    Status::Failed => theme.red,
                    Status::Idle => theme.subtle,
                    Status::Ended => theme.pink,
                };
                (status.glyph(), color, status.label())
            }
            _ => ("◇", theme.pink, "remote"),
        };
        let name = match observation {
            Some(observation) if entity.key.starts_with("agent:") => agent_name(
                observation,
                entity.key.strip_prefix("agent:").unwrap_or(&entity.name),
            ),
            _ => entity.name.clone(),
        };
        let indent = "  ".repeat((*depth).min(4));
        // indent + glyph + space + name + space + label
        let room = width.saturating_sub(indent.chars().count() + 3 + label.len());
        let name: String = if name.chars().count() > room {
            name.chars()
                .take(room.saturating_sub(1))
                .chain(['…'])
                .collect()
        } else {
            name
        };
        let pad = room.saturating_sub(name.chars().count());
        lines.push(Line::from(vec![
            Span::raw(indent),
            Span::styled(glyph, Style::new().fg(color)),
            Span::raw(" "),
            Span::styled(name, Style::new().fg(theme.text)),
            Span::raw(" ".repeat(pad + 1)),
            Span::styled(label, Style::new().fg(theme.subtle)),
        ]));
    }
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            format!("+{} more · :agents", rows.len() - take),
            Style::new().fg(theme.subtle),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_appears_only_when_the_terminal_stays_usable() {
        assert_eq!(columns(80, true), 0);
        assert_eq!(columns(2 + MIN_TERMINAL + WIDTH, true), WIDTH);
        assert_eq!(columns(200, false), 0);
    }
}
