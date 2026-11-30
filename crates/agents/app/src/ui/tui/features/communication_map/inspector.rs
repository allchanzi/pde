//! One inspector with a stable identity header and progressively deeper tabs.
use super::{
    Chat, Map, clock, missing,
    projection::{Event, Node},
};
use crate::presentation::{theme::Theme, vim_text::Text};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{BorderType, Padding, Paragraph},
};
use std::collections::BTreeMap;

pub(super) fn draw(frame: &mut Frame<'_>, state: &mut Map, area: Rect, theme: &Theme) {
    let block = theme
        .block(
            if state.detail {
                " [2] Inspector · ACTIVE "
            } else {
                " [2] Inspector "
            },
            state.detail,
        )
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // On very short terminals the text keeps the rows; `i` still works.
    let action_rows = u16::from(inner.height >= 10);
    let [identity, tabs, _gap, content, actions, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(action_rows),
        Constraint::Length(1),
    ])
    .areas(inner);
    state.detail_content = content;
    let events = state.events();
    let selected_row = state.event_ids.get(state.scroll).cloned();
    state.event_ids = events.iter().map(|e| e.id.clone()).collect();
    if let Some(id) = selected_row
        && let Some(index) = state.event_ids.iter().position(|e| e == &id)
    {
        state.scroll = index;
    }
    state.scroll = state.scroll.min(events.len().saturating_sub(1));

    let node = state.graph.nodes.iter().find(|n| n.id == state.selected);
    let edge = state.graph.edges.iter().find(|e| e.id == state.selected);
    let name = if let Some(node) = node {
        node.name.clone()
    } else if let Some(edge) = edge {
        format!("{} → {}", state.name(&edge.from), state.name(&edge.to))
    } else {
        "Object unavailable".into()
    };
    let kind = node.map(|n| kind_name(n.kind)).unwrap_or("Connection");
    let subtitle = if node.is_some_and(|n| !n.observed) {
        format!("{kind} · configuration only")
    } else {
        format!(
            "{kind} · {} captured event{}",
            events.len(),
            if events.len() == 1 { "" } else { "s" }
        )
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(
                elide(&name, identity.width),
                Style::new().fg(theme.text).bold(),
            ),
            Line::styled(
                elide(&subtitle, identity.width),
                Style::new().fg(theme.blue),
            ),
        ]),
        identity,
    );
    let labels = if tabs.width >= 44 {
        ["[2] Overview", "[3] Messages", "[4] Technical"]
    } else {
        ["[2] Info", "[3] Events", "[4] Raw"]
    };
    let mut x = tabs.x;
    for (tab, label) in labels.into_iter().enumerate() {
        let width = (label.len() as u16 + 2).min(tabs.right().saturating_sub(x));
        let rect = Rect::new(x, tabs.y, width, tabs.height);
        state.detail_rects[tab] = rect;
        let style = if state.tab == tab {
            Style::new().fg(theme.base).bg(theme.blue).bold()
        } else {
            Style::new().fg(theme.text).bg(theme.surface)
        };
        frame.render_widget(Paragraph::new(format!(" {label} ")).style(style), rect);
        x = x.saturating_add(width + 1).min(tabs.right());
    }
    let selected_event = state
        .selected_event
        .as_ref()
        .and_then(|id| events.iter().find(|e| &e.id == id));
    let list = state.tab == 1 && state.selected_event.is_none();
    let progress = if list {
        draw_events(frame, state, &events, content, theme)
    } else {
        let lines = wrap(
            document(state, &events, selected_event, theme),
            content.width,
        );
        let key = format!(
            "{}:{}:{:?}",
            state.selected, state.tab, state.selected_event
        );
        if key != state.text_key {
            state.text = Text::default();
            state.text_key = key;
        }
        state
            .text
            .set(lines.iter().map(ToString::to_string).collect());
        state.text.paint(
            frame,
            content,
            Style::new().fg(theme.base).bg(theme.blue),
            state.detail,
        );
        frame.render_widget(
            Paragraph::new(lines)
                .style(Style::new().fg(theme.text))
                .scroll((
                    state.text.top.min(u16::MAX as usize) as u16,
                    state.text.left.min(u16::MAX as usize) as u16,
                )),
            content,
        );
        format!("{}/{} lines", state.text.row + 1, state.text.lines.len())
    };
    draw_actions(frame, state, actions, theme);
    let keys = if list {
        "[Enter] Open · [j/k] Select"
    } else if state.selected_event.is_some() {
        "[Esc] Messages · [j/k] Scroll"
    } else {
        "[j/k] Scroll · [1] Map"
    };
    let footer_text = if footer.width >= 50 {
        format!("{keys} · {progress}")
    } else {
        keys.into()
    };
    frame.render_widget(Paragraph::new(theme.shortcuts(&footer_text)), footer);
}

/// A fixed action row, so actions stay visible however far the text is scrolled.
fn draw_actions(frame: &mut Frame<'_>, state: &mut Map, area: Rect, theme: &Theme) {
    if area.height == 0 {
        return;
    }
    let (chat, enabled) = match state.chat() {
        Chat::Main => ("[i] Go to chat · live".to_owned(), true),
        Chat::Recorded(_) => ("[i] Go to chat · read-only".to_owned(), true),
        Chat::Unavailable(reason) => (format!("[i] Chat unavailable · {reason}"), false),
    };
    let width = (Span::raw(&chat).width() as u16 + 2).min(area.width);
    let button = Rect::new(area.x, area.y, width, 1);
    let style = if enabled {
        Style::new().fg(theme.base).bg(theme.blue).bold()
    } else {
        Style::new().fg(theme.subtle).bg(theme.surface)
    };
    frame.render_widget(
        Paragraph::new(elide(&format!(" {chat} "), width)).style(style),
        button,
    );
    if enabled {
        state.chat_rect = button;
    }
    let rest = Rect::new(
        button.right().saturating_add(1).min(area.right()),
        area.y,
        area.right()
            .saturating_sub(button.right().saturating_add(1)),
        1,
    );
    if rest.width > 0 {
        let more = if state.tab == 1 {
            "[c] Connections"
        } else {
            "[3] Messages · [c] Connections"
        };
        frame.render_widget(
            Paragraph::new(theme.shortcuts(&elide(more, rest.width))),
            rest,
        );
    }
}

/// One short line per fact; the full record lives on the Technical tab.
fn agent_overview(
    lines: &mut Vec<Line<'static>>,
    state: &Map,
    node: &Node,
    events: usize,
    theme: &Theme,
) {
    let detail = |label: &str| {
        node.details
            .lines()
            .find_map(|line| line.strip_prefix(label).map(|v| v.trim().to_owned()))
    };
    let summary = |label: &str| {
        node.summary
            .lines()
            .find_map(|line| line.trim().strip_prefix(label).map(|v| v.trim().to_owned()))
    };
    section(lines, "AT A GLANCE", theme);
    let status = detail("Attention:")
        .map(|value| value.split(" · ").next().unwrap_or("").to_owned())
        .unwrap_or_else(|| "No attention signal captured".into());
    glance(lines, "Status", &status, theme);
    glance(
        lines,
        "Role",
        &detail("Role:").unwrap_or_else(|| "Unavailable".into()),
        theme,
    );
    glance(
        lines,
        "Task",
        &summary("Task:").unwrap_or_else(|| "Unavailable".into()),
        theme,
    );
    glance(
        lines,
        "Last",
        &summary("Last message:").unwrap_or_else(|| "Unavailable".into()),
        theme,
    );
    let mut tools = BTreeMap::<&str, usize>::new();
    for (_, event) in state
        .graph
        .agent_events
        .iter()
        .filter(|(agent, e)| agent == &node.id && e.id.ends_with(":input"))
    {
        *tools.entry(event.title.as_str()).or_default() += 1;
    }
    let mut tools = tools.into_iter().collect::<Vec<_>>();
    tools.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut used = tools
        .iter()
        .take(3)
        .map(|(tool, count)| format!("{tool} {count}"))
        .collect::<Vec<_>>();
    if tools.len() > 3 {
        used.push(format!("+{}", tools.len() - 3));
    }
    glance(
        lines,
        "Tools",
        &if used.is_empty() {
            "None captured".into()
        } else {
            used.join(" · ")
        },
        theme,
    );
    let mut links = state
        .graph
        .edges
        .iter()
        .filter(|e| e.from == node.id || e.to == node.id)
        .map(|e| {
            if e.from == node.id {
                format!("→ {} ({})", state.name(&e.to), e.evidence)
            } else {
                format!("← {} ({})", state.name(&e.from), e.evidence)
            }
        })
        .collect::<Vec<_>>();
    if links.len() > 3 {
        let more = links.len() - 3;
        links.truncate(3);
        links.push(format!("+{more}"));
    }
    glance(
        lines,
        "Links",
        &if links.is_empty() {
            "None captured".into()
        } else {
            links.join(" · ")
        },
        theme,
    );
    glance(lines, "Events", &events.to_string(), theme);
    lines.push(Line::from(""));
    lines.push(theme.shortcuts("Full assignment and messages: [4] Technical"));
}

/// Who called a tool, how it went, and what the last calls asked for.
fn tool_overview(lines: &mut Vec<Line<'static>>, state: &Map, node: &Node, theme: &Theme) {
    let into = state
        .graph
        .edges
        .iter()
        .filter(|e| e.to == node.id)
        .collect::<Vec<_>>();
    let calls = into
        .iter()
        .flat_map(|e| e.events.iter())
        .filter(|e| e.id.ends_with(":input"))
        .collect::<Vec<_>>();
    let errors = into
        .iter()
        .flat_map(|e| e.events.iter())
        .filter(|e| e.status == "Error")
        .count();
    section(lines, "AT A GLANCE", theme);
    glance(lines, "Calls", &calls.len().to_string(), theme);
    let pending = into.iter().map(|e| e.pending).sum::<usize>();
    glance(
        lines,
        "Open",
        &if pending == 0 {
            "Every call has a captured result".into()
        } else {
            format!("{pending} without a captured result")
        },
        theme,
    );
    glance(
        lines,
        "Errors",
        &if errors == 0 {
            "None captured".into()
        } else {
            format!("! {errors}")
        },
        theme,
    );
    glance(
        lines,
        "Last",
        &calls
            .iter()
            .map(|e| e.time)
            .max()
            .map(clock)
            .unwrap_or_else(|| "Unavailable".into()),
        theme,
    );
    let mut by_agent = into
        .iter()
        .map(|e| {
            let count = e.events.iter().filter(|e| e.id.ends_with(":input")).count();
            (count, state.name(&e.from).to_owned())
        })
        .collect::<Vec<_>>();
    by_agent.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    glance(
        lines,
        "Agents",
        &by_agent
            .iter()
            .map(|(count, name)| format!("{name} {count}"))
            .collect::<Vec<_>>()
            .join(" · "),
        theme,
    );
    if node.id.starts_with("tools:") {
        if let Some(names) = node.details.lines().find_map(|l| l.strip_prefix("Tools: ")) {
            glance(lines, "Tools", names, theme);
        }
        lines.push(Line::from(""));
        lines.push(theme.shortcuts("[x] shows every tool on its own card"));
    }
    let mut recent = calls.clone();
    recent.sort_by_key(|e| std::cmp::Reverse(e.time));
    section(lines, "LAST CALLS", theme);
    if recent.is_empty() {
        paragraph(lines, "No captured calls.");
    }
    for event in recent.into_iter().take(3) {
        let tool = if node.id.starts_with("tools:") {
            format!("{} · ", event.title)
        } else {
            String::new()
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} ", clock(event.time)),
                Style::new().fg(theme.subtle),
            ),
            Span::raw(format!("{tool}{}", call_input(&event.input))),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(theme.shortcuts("[3] Messages lists every call with its input and result."));
}

/// The part of a tool input a person recognises: the command, path or query.
fn call_input(input: &str) -> String {
    let value = serde_json::from_str::<serde_json::Value>(input).ok();
    let field = value.as_ref().and_then(|v| {
        [
            "command",
            "cmd",
            "file_path",
            "path",
            "pattern",
            "query",
            "url",
            "description",
        ]
        .into_iter()
        .find_map(|key| match v.get(key)? {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Array(parts) => Some(
                parts
                    .iter()
                    .filter_map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        })
    });
    let text = field.unwrap_or_else(|| input.to_owned());
    let text = text.replace(['\n', '\r'], " ");
    let mut short = text.chars().take(120).collect::<String>();
    if text.chars().count() > 120 {
        short.push('…');
    }
    if short.trim().is_empty() {
        "input not captured".into()
    } else {
        short
    }
}

fn glance(lines: &mut Vec<Line<'static>>, label: &str, value: &str, theme: &Theme) {
    lines.push(Line::from(vec![
        Span::styled(format!("{label:<7} "), Style::new().fg(theme.blue).bold()),
        Span::raw(value.replace(['\n', '\r'], " ")),
    ]));
}

fn draw_events(
    frame: &mut Frame<'_>,
    state: &mut Map,
    events: &[Event],
    area: Rect,
    theme: &Theme,
) -> String {
    let filtered = !state.channel.is_empty() || !state.call.is_empty() || !state.agent.is_empty();
    let [summary, list] = Layout::vertical([
        Constraint::Length(if filtered { 2 } else { 1 }),
        Constraint::Min(0),
    ])
    .areas(area);
    let mut lines = vec![Line::from("Captured events · oldest first · UTC")];
    if filtered {
        let filters = [
            ("channel", &state.channel),
            ("call", &state.call),
            ("agent", &state.agent),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(label, value)| format!("{label}: {value}"))
        .collect::<Vec<_>>()
        .join(" · ");
        lines.push(Line::from(elide(
            &format!("Filter · {filters}"),
            summary.width,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::new().fg(theme.blue)),
        summary,
    );
    if events.is_empty() {
        let message = if filtered {
            "No events match these filters.\nUse :map clear to reset them."
        } else {
            "No captured events for this object.\nMessages will appear here when observed."
        };
        frame.render_widget(
            Paragraph::new(message)
                .style(Style::new().fg(theme.text))
                .wrap(ratatui::widgets::Wrap { trim: false }),
            list,
        );
        return "0 events".into();
    }
    let row_height = if list.height >= 2 { 2 } else { 1 };
    let visible = (list.height / row_height).max(1) as usize;
    let top = state.scroll.saturating_sub(visible.saturating_sub(1));
    for (index, event) in events.iter().enumerate().skip(top).take(visible) {
        let y = list.y + (index - top) as u16 * row_height;
        let rect = Rect::new(
            list.x,
            y,
            list.width,
            row_height.min(list.bottom().saturating_sub(y)),
        );
        if rect.height == 0 {
            continue;
        }
        let selected = index == state.scroll;
        let error = event.status.to_ascii_lowercase().contains("error");
        let color = if error { theme.red } else { theme.text };
        let background = if selected { theme.surface } else { theme.base };
        let title = format!(
            "{} {}  {}",
            if selected { ">" } else { " " },
            clock(event.time),
            event.title
        );
        let detail = format!("  {} · {}", event.kind, event.status);
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(
                    elide(&title, rect.width),
                    Style::new()
                        .fg(if selected { theme.blue } else { color })
                        .bold(),
                ),
                Line::styled(elide(&detail, rect.width), Style::new().fg(color)),
            ])
            .style(Style::new().bg(background)),
            rect,
        );
        state.event_hits.push((event.id.clone(), rect));
    }
    format!("{} / {} events", state.scroll + 1, events.len())
}

fn document(
    state: &Map,
    events: &[Event],
    event: Option<&Event>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if state.selected_event.is_some() && event.is_none() {
        lines.push(Line::from(
            "This event is no longer in the captured history.",
        ));
        lines.push(Line::from("Press Esc to return to messages."));
    } else if let Some(event) = event {
        if state.tab == 2 {
            section(&mut lines, "EVENT METADATA", theme);
            field(&mut lines, "Channel", &event.channel, theme);
            field(&mut lines, "Call", &event.call, theme);
            section(&mut lines, "RAW EVENT", theme);
            paragraph(&mut lines, &event.raw);
        } else {
            section(&mut lines, "EVENT", theme);
            paragraph(&mut lines, &event.title);
            field(&mut lines, "Time (UTC)", &clock(event.time), theme);
            field(&mut lines, "Kind", &event.kind, theme);
            field(&mut lines, "Status", &event.status, theme);
            section(&mut lines, "INPUT · sent content", theme);
            paragraph(&mut lines, &payload(&event.input));
            section(&mut lines, "OUTPUT · captured result", theme);
            paragraph(&mut lines, &payload(&event.output));
            lines.push(Line::from(""));
            paragraph(
                &mut lines,
                "Content may be redacted or shortened. A missing result does not prove a call is still running.",
            );
        }
    } else if let Some(node) = state.graph.nodes.iter().find(|n| n.id == state.selected) {
        if state.tab == 2 {
            section(&mut lines, "OBJECT IDENTITY", theme);
            field(&mut lines, "ID", &node.id, theme);
            field(&mut lines, "Type", kind_name(node.kind), theme);
            field(
                &mut lines,
                "Observed",
                if node.observed {
                    "Yes"
                } else {
                    "Configuration only"
                },
                theme,
            );
            field(&mut lines, "Parent", missing(&node.parent), theme);
            section(&mut lines, "CAPTURE DETAILS", theme);
            paragraph(&mut lines, &node.details);
            section(&mut lines, "EVIDENCE", theme);
            paragraph(
                &mut lines,
                "Hook events and protocol captures are separate observations unless explicitly correlated.",
            );
        } else if node.kind == "[A]" {
            agent_overview(&mut lines, state, node, events.len(), theme);
        } else if node.kind == "[T]" {
            tool_overview(&mut lines, state, node, theme);
        } else {
            section(&mut lines, "AT A GLANCE", theme);
            paragraph(&mut lines, missing(&node.summary));
            let connections = state
                .graph
                .edges
                .iter()
                .filter(|e| e.from == node.id || e.to == node.id)
                .count();
            field(&mut lines, "Connections", &connections.to_string(), theme);
            field(
                &mut lines,
                "Captured events",
                &events.len().to_string(),
                theme,
            );
            section(&mut lines, "DETAILS", theme);
            for line in node.details.lines() {
                if let Some((label, value)) = line.split_once(':')
                    && matches!(
                        label,
                        "Agent"
                            | "Role"
                            | "Provider"
                            | "Lifecycle"
                            | "Process state"
                            | "Server"
                            | "Transport path"
                            | "Type"
                            | "Source"
                            | "Scope"
                            | "Attention"
                            | "Declared integration"
                    )
                {
                    field(&mut lines, label, value.trim(), theme);
                } else if matches!(line, "Assignment:" | "Public messages:") {
                    section(&mut lines, line.trim_end_matches(':'), theme);
                } else {
                    lines.push(Line::from(line.to_owned()));
                }
            }
        }
    } else if let Some(edge) = state.graph.edges.iter().find(|e| e.id == state.selected) {
        section(
            &mut lines,
            if state.tab == 2 {
                "CONNECTION IDENTITY"
            } else {
                "CONNECTION"
            },
            theme,
        );
        field(&mut lines, "From", state.name(&edge.from), theme);
        field(&mut lines, "To", state.name(&edge.to), theme);
        field(&mut lines, "Evidence", edge.evidence, theme);
        if state.tab == 2 {
            field(&mut lines, "From ID", &edge.from, theme);
            field(&mut lines, "To ID", &edge.to, theme);
        }
        section(&mut lines, "CAPTURED ACTIVITY", theme);
        field(&mut lines, "Events", &events.len().to_string(), theme);
        field(
            &mut lines,
            "Missing results",
            &edge.pending.to_string(),
            theme,
        );
        field(
            &mut lines,
            "Errors observed",
            if edge.error {
                "Yes"
            } else {
                "None in captured history"
            },
            theme,
        );
        field(
            &mut lines,
            "Last event (UTC)",
            &edge
                .events
                .last()
                .map(|e| clock(e.time))
                .unwrap_or_else(|| "Unavailable".into()),
            theme,
        );
        section(&mut lines, "HOW TO READ THIS", theme);
        paragraph(
            &mut lines,
            "Missing results may reflect incomplete observations. Counts cover captured history. Hook events and protocol captures are kept separate.",
        );
        lines.push(Line::from(""));
        lines.push(theme.shortcuts("[3] Messages opens the events for this connection."));
    } else {
        paragraph(
            &mut lines,
            "This object is no longer in the available history. Press [1] to select another object on the map.",
        );
    }
    lines
}

fn kind_name(kind: &str) -> &str {
    match kind {
        "[A]" => "Agent",
        "[MCP]" => "MCP server",
        "[DB]" => "Database",
        "[DOC]" => "Documents",
        "[FS]" => "Files",
        "[API]" => "API",
        "[CH]" => "Channel",
        "[T]" => "Tool",
        _ => kind,
    }
}

fn section(lines: &mut Vec<Line<'static>>, title: &str, theme: &Theme) {
    if !lines.is_empty() {
        lines.push(Line::from(""));
    }
    lines.push(Line::styled(
        title.to_owned(),
        Style::new().fg(theme.blue).add_modifier(Modifier::BOLD),
    ));
}

fn field(lines: &mut Vec<Line<'static>>, label: &str, value: &str, theme: &Theme) {
    lines.push(Line::from(vec![
        Span::styled(format!("{label}: "), Style::new().fg(theme.text).bold()),
        Span::raw(value.to_owned()),
    ]));
}

fn paragraph(lines: &mut Vec<Line<'static>>, text: &str) {
    lines.extend(text.lines().map(|line| Line::from(line.to_owned())));
}

fn payload(text: &str) -> String {
    if text.is_empty() {
        return "Not captured for this event.".into();
    }
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or_else(|| text.to_owned())
}

/// Wrap styled text in terminal cells so the existing Vim cursor can scroll it.
fn wrap(lines: Vec<Line<'static>>, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width.max(1));
    let mut result = Vec::new();
    for line in lines {
        let mut row = Line::default().style(line.style);
        let mut used = 0;
        for span in line.spans {
            for word in span.content.split_inclusive(char::is_whitespace) {
                let word_width = Span::raw(word).width();
                if used > 0 && used + word_width > width && word_width <= width {
                    result.push(row);
                    row = Line::default().style(line.style);
                    used = 0;
                }
                let mut fragment = String::new();
                for ch in word.chars() {
                    let cells = Span::raw(ch.to_string()).width();
                    if used + cells > width {
                        if !fragment.is_empty() {
                            row.spans
                                .push(Span::styled(std::mem::take(&mut fragment), span.style));
                        }
                        result.push(row);
                        row = Line::default().style(line.style);
                        used = 0;
                        if ch.is_whitespace() {
                            continue;
                        }
                    }
                    if cells <= width {
                        fragment.push(ch);
                        used += cells;
                    }
                }
                if !fragment.is_empty() {
                    row.spans.push(Span::styled(fragment, span.style));
                }
            }
        }
        result.push(row);
    }
    result
}

fn elide(text: &str, width: u16) -> String {
    let text = text.replace(['\n', '\r'], " ");
    if Span::raw(&text).width() <= width as usize {
        return text;
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let cells = Span::raw(ch.to_string()).width();
        if used + cells >= width as usize {
            break;
        }
        result.push(ch);
        used += cells;
    }
    result.push('…');
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_prose_preserves_styles_wide_characters_and_combining_marks() {
        let style = Style::new().fg(Theme::default().blue).bold();
        let input = "Príliš dlhý názov 界 e\u{301} abcdefghijklmnopqrstuvwxyz";
        let lines = wrap(vec![Line::styled(input, style)], 12);
        assert!(lines.len() > 2);
        assert!(
            lines
                .iter()
                .all(|line| line.width() <= 12 && line.style == style)
        );
        let text = lines.iter().map(ToString::to_string).collect::<String>();
        assert!(text.contains("界"));
        assert!(text.contains("e\u{301}"));
        assert_eq!(text.replace(' ', ""), input.replace(' ', ""));
        for width in 0..20 {
            let label = elide("A long 界界界 object name", width);
            assert!(Span::raw(label).width() <= width as usize);
        }
    }
}
