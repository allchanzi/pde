use super::{clock, communication_lines, payload_summary};
use crate::{
    contracts::{Category, Snapshot as Observation},
    presentation::theme::Theme,
};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub(crate) fn agent_name(observation: &Observation, id: &str) -> String {
    let canonical = observation.canonical_agent(id);
    if let Some(record) = observation
        .agent_records
        .iter()
        .find(|record| record.id == canonical || (canonical == "main" && record.name == "main"))
    {
        return record
            .name
            .rsplit('/')
            .next()
            .unwrap_or(&record.name)
            .to_owned();
    }
    if id.starts_with("/root/") {
        return id.rsplit('/').next().unwrap_or(id).to_owned();
    }
    if id.len() == 36 && id.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-') {
        return format!("agent {}", &id[..8]);
    }
    id.to_owned()
}
pub(crate) fn tool_name(tool: &str) -> String {
    match tool.strip_prefix("collaboration").unwrap_or(tool) {
        "spawn_agent" | "Agent" | "Task" => "Delegate agent".into(),
        "send_message" | "send_input" | "followup_task" => "Send message".into(),
        "wait_agent" => "Wait for agent".into(),
        "Bash" => "CLI command".into(),
        "list_mcp_resources" => "MCP resources/list".into(),
        "list_mcp_resource_templates" => "MCP resources/templates/list".into(),
        "read_mcp_resource" => "MCP resources/read".into(),
        _ => tool
            .strip_prefix("mcp__")
            .map(|tool| format!("MCP {}", tool.replace("__", " / ")))
            .unwrap_or_else(|| tool.to_owned()),
    }
}
fn wrapped(lines: &mut Vec<Line<'static>>, content: &str, width: u16, style: Style) {
    let width = usize::from(width.max(1));
    for source in content.lines() {
        let mut row = String::new();
        for word in source.split_whitespace() {
            let size = Span::raw(word).width();
            if !row.is_empty() && Span::raw(&row).width() + 1 + size > width {
                lines.push(Line::styled(std::mem::take(&mut row), style));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            for ch in word.chars() {
                if !row.is_empty()
                    && Span::raw(&row).width() + Span::raw(ch.to_string()).width() > width
                {
                    lines.push(Line::styled(std::mem::take(&mut row), style));
                }
                row.push(ch);
            }
        }
        lines.push(Line::styled(row, style));
    }
}
fn section(lines: &mut Vec<Line<'static>>, title: &str, color: Color) {
    if !lines.is_empty() {
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        format!(" {title} "),
        Style::new().fg(color).add_modifier(Modifier::BOLD),
    )));
}
pub(crate) fn agent_progress(
    observation: &Observation,
    key: &str,
    raw: bool,
    width: u16,
    theme: &Theme,
    plain: bool,
) -> (String, Vec<Line<'static>>) {
    let entities = observation.entities(Category::Agents);
    let Some(entity) = entities.iter().find(|entity| entity.key == key) else {
        return (
            key.into(),
            vec![Line::from(
                "Agent no longer in bounded observation history.",
            )],
        );
    };
    let name = agent_name(
        observation,
        entity.key.strip_prefix("agent:").unwrap_or(&entity.name),
    );
    let mut lines = Vec::new();
    if raw {
        section(
            &mut lines,
            "RAW · captured data (sanitized / bounded)",
            theme.yellow,
        );
        communication_lines(&mut lines, "Received assignment", &entity.assignment, width);
        for (kind, message) in &entity.messages {
            communication_lines(&mut lines, kind, message, width);
        }
        for index in &entity.calls {
            communication_lines(
                &mut lines,
                "call",
                &serde_json::to_string_pretty(&observation.communications[*index])
                    .unwrap_or_default(),
                width,
            );
        }
        for index in &entity.mcp_messages {
            communication_lines(
                &mut lines,
                "MCP frame",
                &serde_json::to_string_pretty(&observation.mcp_messages[*index])
                    .unwrap_or_default(),
                width,
            );
        }
        return (name, lines);
    }
    lines.push(Line::from(vec![
        Span::styled(
            name.clone(),
            Style::new().fg(theme.blue).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "  ·  {} calls  ·  {} linked agents  ·  [r] raw data",
                entity.calls.len(),
                entity.children.len()
            ),
            Style::new().fg(theme.subtle),
        ),
    ]));
    section(&mut lines, "Received assignment", theme.blue);
    let unavailable =
        entity.assignment.is_empty() || entity.assignment.contains("Exact assignment unavailable");
    wrapped(
        &mut lines,
        if unavailable {
            if entity.assignment.contains("encrypted") {
                if plain {
                    "Assignment unavailable · the provider stored encrypted content."
                } else {
                    "Unavailable · provider stored the assignment as encrypted content."
                }
            } else {
                if plain {
                    "The provider did not expose a readable assignment."
                } else {
                    "Unavailable · provider did not expose readable assignment text."
                }
            }
        } else {
            &entity.assignment
        },
        width,
        Style::new().fg(if unavailable {
            theme.subtle
        } else {
            theme.text
        }),
    );
    if !entity
        .messages
        .iter()
        .any(|(kind, _)| kind == "final_answer")
    {
        section(
            &mut lines,
            if plain { "Result" } else { "RESULT" },
            theme.green,
        );
        lines.push(Line::styled(
            if plain {
                "No final message has been captured yet."
            } else {
                "No final message captured yet."
            },
            Style::new().fg(theme.subtle),
        ));
    }
    for (_, message) in entity
        .messages
        .iter()
        .filter(|(kind, _)| kind == "final_answer")
    {
        section(
            &mut lines,
            if plain { "Result" } else { "RESULT" },
            theme.green,
        );
        wrapped(&mut lines, message, width, Style::new().fg(theme.text));
    }
    let updates: Vec<_> = entity
        .messages
        .iter()
        .filter(|(kind, _)| kind != "final_answer")
        .collect();
    if !updates.is_empty() {
        section(
            &mut lines,
            if plain {
                "Progress messages"
            } else {
                "PROGRESS MESSAGES"
            },
            theme.blue,
        );
        for (_, message) in updates {
            wrapped(
                &mut lines,
                &format!("• {message}"),
                width,
                Style::new().fg(theme.subtle),
            );
        }
    }
    section(
        &mut lines,
        if plain {
            "Activity · open input and output in history"
        } else {
            "ACTIVITY · select a history row below for input / output"
        },
        theme.blue,
    );
    for index in &entity.calls {
        let call = &observation.communications[*index];
        let (state, color) = match call.status {
            "ongoing" => (if plain { "RUNNING" } else { "RUN" }, theme.yellow),
            "error" => (if plain { "ERROR" } else { "ERR" }, theme.red),
            _ => (if plain { "CAPTURED" } else { "DONE" }, theme.green),
        };
        let from = agent_name(observation, &call.agent);
        let to = if call.target.is_empty() {
            String::new()
        } else {
            format!(" → {}", agent_name(observation, &call.target))
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}  ", clock(call.started)),
                Style::new().fg(theme.subtle),
            ),
            Span::styled(format!("[{state}] "), Style::new().fg(color)),
            Span::styled(
                format!("{from}{to} · {}", tool_name(&call.tool)),
                Style::new().fg(theme.text),
            ),
        ]));
        if call.tool == "Bash" {
            let input = payload_summary(&call.input);
            let preview = input.lines().next().unwrap_or("");
            wrapped(
                &mut lines,
                &format!(
                    "  $ {}",
                    preview.strip_prefix("command: ").unwrap_or(preview)
                ),
                width,
                Style::new().fg(theme.subtle),
            );
        }
    }
    for index in &entity.mcp_messages {
        let message = &observation.mcp_messages[*index];
        wrapped(
            &mut lines,
            &format!(
                "{}  [WIRE] {} · {}",
                clock(message.time),
                message.frame.stage(),
                message.frame.method
            ),
            width,
            Style::new().fg(theme.blue),
        );
    }
    if entity.calls.is_empty() && entity.mcp_messages.is_empty() {
        lines.push(Line::styled(
            "No tool activity observed.",
            Style::new().fg(theme.subtle),
        ));
    }
    (name, lines)
}
