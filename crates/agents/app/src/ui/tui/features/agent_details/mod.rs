pub(crate) mod agent_bar;
mod presentation;
use crate::contracts::{Category, Snapshot as Observation, mcp};
use crate::presentation::theme::Theme;
use agents_core::features::agent_details::payload;
use payload::payload_summary;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};
#[derive(Clone, Default)]
pub(crate) struct Inspector {
    pub open: bool,
    pub vim_layout: bool,
    pub data_focused: bool,
    pub narrow: bool,
    pub list_width: u16,
    pub text: Vec<String>,
    pub plain_language: bool,
    pub tab: usize,
    pub scroll: usize,
    pub max_scroll: usize,
    pub selected: usize,
    pub selected_event: Option<u64>,
    pub expanded: bool,
    pub raw: bool,
    pub event_count: usize,
    pub event_rows: Vec<(u16, usize)>,
    pub choices: Vec<String>,
    pub path: Vec<(String, usize, usize)>,
    pub detail_rect: Option<ratatui::layout::Rect>,
    pub data_scroll: usize,
    pub max_data_scroll: usize,
    pub main_agent: Option<String>,
    pub main_raw: bool,
    pub main_scroll: usize,
    pub max_main_scroll: usize,
    /// The recorded chat was opened from the map; leaving it returns there.
    pub from_map: bool,
}
impl Inspector {
    pub fn show_history(&self) -> bool {
        self.open && self.main_agent.is_none()
    }
    pub fn open_selected(&mut self) {
        self.raw = false;
        if self.tab == 4 {
            self.expanded = !self.expanded;
        } else if let Some(key) = self.choices.get(self.selected).cloned() {
            if let Some(agent) = key.strip_prefix("progress:") {
                self.main_agent = Some(agent.into());
                self.main_raw = false;
                self.main_scroll = 0;
                return;
            }
            if key.starts_with("mcp-")
                || key.starts_with("call:")
                || key.starts_with("assignment:")
                || key.starts_with("connection:")
            {
                return;
            }
            if self.path.len() >= 32 {
                return;
            }
            self.path.push((key, self.selected, self.scroll));
            self.selected = 0;
            self.expanded = true;
        }
        self.scroll = 0;
        self.data_scroll = 0;
        self.selected_event = None;
        self.event_rows.clear();
    }
    pub fn back(&mut self) {
        self.raw = false;
        if self.tab != 4
            && let Some((_, selected, scroll)) = self.path.pop()
        {
            self.selected = selected;
            self.scroll = scroll;
            self.expanded = !self.path.is_empty();
        } else {
            self.expanded = false;
            self.scroll = 0;
        }
        self.data_scroll = 0;
        self.event_rows.clear();
    }
    pub fn reset_tab(&mut self, tab: usize) {
        self.from_map = false;
        self.tab = tab;
        self.raw = false;
        self.data_scroll = 0;
        self.detail_rect = None;
        self.scroll = 0;
        self.selected = 0;
        self.selected_event = None;
        self.expanded = false;
        self.path.clear();
        self.choices.clear();
        self.event_rows.clear();
    }
    pub fn wheel(&mut self, down: bool) {
        self.scroll = self.scroll.min(self.max_scroll);
        let previous = self.scroll;
        self.scroll = if down {
            self.scroll.saturating_add(3).min(self.max_scroll)
        } else {
            self.scroll.saturating_sub(3)
        };
        if !self.expanded || self.tab != 4 {
            self.data_scroll = 0;
            self.selected_event = None;
            self.selected = if down {
                self.selected
                    .saturating_add(self.scroll - previous)
                    .min(self.event_count.saturating_sub(1))
            } else {
                self.selected.saturating_sub(previous - self.scroll)
            };
        }
    }
}
pub(crate) fn render_inspector(
    frame: &mut Frame<'_>,
    area: Rect,
    inspector: &mut Inspector,
    observation: Option<&Observation>,
    theme: &Theme,
    focused: bool,
) {
    let category = Category::ALL[inspector.tab % 5];
    let block = theme.block(
        if inspector.plain_language {
            format!(
                " {}{} ",
                match category {
                    Category::Mcp => "Tool connections (MCP)",
                    Category::Skills => "Skills and capabilities",
                    Category::Agents => "Collaborating agents",
                    Category::Knowledge => "Knowledge sources",
                    Category::Activity => "Activity",
                },
                if focused {
                    " · active pane · Esc back"
                } else {
                    " · through the menu"
                }
            )
        } else {
            " Agent details · [v] close ".into()
        },
        focused,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [tabs, coverage, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);
    let spans = Category::ALL
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            Span::styled(
                format!(
                    " {} {} ",
                    i + 1,
                    if inspector.plain_language {
                        ["Tools", "Skills", "Agents", "Resources", "Activity"][i]
                    } else {
                        tab.title()
                    }
                ),
                if *tab == category {
                    Style::new()
                        .fg(theme.blue)
                        .bg(theme.surface)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(theme.subtle)
                },
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(Line::from(spans)), tabs);
    let Some(observation) = observation else {
        frame.render_widget(
            Paragraph::new(if inspector.plain_language {
                "No data is available for verification."
            } else {
                "UNKNOWN: no inspection snapshot available"
            }),
            coverage,
        );
        return;
    };
    frame.render_widget(
        Paragraph::new(if inspector.plain_language {
            if observation.connected {
                "Detailed activity: receiving captured events.".to_owned()
            } else {
                "Detailed activity is unavailable. You can continue using the assistant.".to_owned()
            }
        } else {
            observation.coverage()
        })
        .style(Style::new().fg(if observation.connected {
            theme.green
        } else {
            theme.yellow
        })),
        coverage,
    );
    let notice = if inspector.plain_language {
        match category {
            Category::Mcp => {
                "Discovered configuration does not confirm a connection. Calls and protocol messages are separate."
            }
            Category::Skills => {
                "Discovered skills do not confirm that they are currently loaded into context."
            }
            Category::Agents => {
                "Showing observed agents and explicitly mapped remote integrations."
            }
            Category::Knowledge => "Resource usage requires a matching tool mapping.",
            Category::Activity => "Captured events only; missing activity is not inferred.",
        }
    } else {
        match category {
            Category::Mcp => "Configured is not connected. Only hook calls are usage evidence.",
            Category::Skills => {
                "Discovered / invoked skills; current context residency remains UNKNOWN."
            }
            Category::Agents => {
                "Native subagents and explicitly mapped A2A integrations are distinct."
            }
            Category::Knowledge => {
                "RAG usage requires explicit tool mapping; remote retrieval internals are UNKNOWN."
            }
            Category::Activity => {
                "Observed provider events only; best effort, not a complete audit log."
            }
        }
    };
    let mut lines = vec![Line::from(Span::styled(
        notice,
        Style::new().fg(theme.subtle),
    ))];
    if category == Category::Activity {
        for note in &observation.notes {
            lines.push(Line::from(Span::styled(
                note.clone(),
                Style::new().fg(theme.yellow),
            )));
        }
    }
    if observation.clipped > 0 {
        lines.push(Line::from(format!(
            "{} events/entries clipped or rejected; history is incomplete",
            observation.clipped
        )));
    }
    if category == Category::Activity {
        inspector.detail_rect = None;
        inspector.event_count = observation.timeline.len();
        if let Some(sequence) = inspector.selected_event
            && let Some(index) = observation
                .timeline
                .iter()
                .rev()
                .position(|event| event.sequence == sequence)
        {
            inspector.selected = index;
        }
        inspector.selected = inspector
            .selected
            .min(inspector.event_count.saturating_sub(1));
        inspector.selected_event = observation
            .timeline
            .iter()
            .rev()
            .nth(inspector.selected)
            .map(|event| event.sequence);
        lines.clear();
        lines.push(Line::from(if inspector.expanded {
            if inspector.raw {
                "RAW stored event (sanitized/bounded) · [R/Esc] formatted · [j/k,wheel] scroll"
            } else {
                "FORMATTED · [r] raw data · [Esc/Enter] back · [j/k,wheel] scroll"
            }
        } else {
            "[j/k,wheel] select · [Enter/click] details · newest first · UTC"
        }));
        if let Some(path) = &observation.log_path {
            lines.push(Line::from(format!("log: {}", path.display())));
        }
        for note in &observation.notes {
            lines.push(Line::from(note.clone()));
        }
        if observation.clipped > 0 {
            lines.push(Line::from(format!(
                "{} events clipped/rejected; log contains received events only",
                observation.clipped
            )));
        }
        let prefix = lines.len();
        if inspector.expanded {
            if let Some(event) = observation.timeline.iter().rev().nth(inspector.selected) {
                if inspector.raw {
                    communication_lines(
                        &mut lines,
                        "raw event",
                        &serde_json::to_string_pretty(event).unwrap_or_default(),
                        body.width,
                    );
                } else if let Some(frame) = event.wire() {
                    let description = observation
                        .mcp_messages
                        .iter()
                        .find(|message| message.sequence == event.sequence)
                        .map(|message| message.describe(&observation.mcp_messages))
                        .unwrap_or_else(|| event.summary());
                    communication_lines(&mut lines, "MCP wire event", &description, body.width);
                    communication_lines(
                        &mut lines,
                        "message",
                        &payload_summary(&frame.payload),
                        body.width,
                    );
                } else {
                    communication_lines(&mut lines, "event", &event.summary(), body.width);
                    let call = observation.communication(event);
                    let input = call
                        .map(|call| call.input.as_str())
                        .unwrap_or(event.input());
                    let output = call
                        .map(|call| call.output.as_str())
                        .unwrap_or(event.output());
                    let input_summary = payload_summary(input);
                    let output_summary = payload_summary(output);
                    if let Some(call) = call {
                        lines.push(Line::from(format!(
                            "communication · {} → {} · {}",
                            call.agent, call.tool, call.status
                        )));
                    }
                    communication_lines(
                        &mut lines,
                        "input",
                        if input.is_empty() {
                            "not supplied by provider"
                        } else {
                            &input_summary
                        },
                        body.width,
                    );
                    communication_lines(
                        &mut lines,
                        "output",
                        if !output.is_empty() {
                            &output_summary
                        } else if call.is_some_and(|call| call.status == "ongoing") {
                            "ongoing (completion not observed)"
                        } else {
                            "not supplied by provider"
                        },
                        body.width,
                    );
                }
            }
        } else {
            for (index, event) in observation.timeline.iter().rev().enumerate() {
                lines.push(Line::from(Span::styled(
                    format!(
                        "{} {}",
                        if index == inspector.selected {
                            ">"
                        } else {
                            " "
                        },
                        event.summary()
                    ),
                    if index == inspector.selected {
                        Style::new().fg(theme.blue).bg(theme.surface)
                    } else {
                        Style::new().fg(theme.text)
                    },
                )));
            }
            let selected_row = prefix + inspector.selected;
            let height = usize::from(body.height.max(1));
            if selected_row < inspector.scroll {
                inspector.scroll = selected_row;
            }
            if selected_row >= inspector.scroll + height {
                inspector.scroll = selected_row + 1 - height;
            }
        }
        inspector.max_scroll = lines
            .len()
            .saturating_sub(body.height as usize)
            .min(u16::MAX as usize);
        inspector.scroll = inspector.scroll.min(inspector.max_scroll);
        inspector.event_rows.clear();
        if !inspector.expanded {
            for index in 0..inspector.event_count {
                let row = prefix + index;
                if row >= inspector.scroll && row < inspector.scroll + usize::from(body.height) {
                    inspector
                        .event_rows
                        .push((body.y + (row - inspector.scroll) as u16, index));
                }
            }
        }
        inspector.text = lines.iter().map(ToString::to_string).collect();
        frame.render_widget(
            Paragraph::new(lines).scroll((inspector.scroll as u16, 0)),
            body,
        );
        return;
    }
    render_entities(frame, body, inspector, observation, category, theme);
}

fn clock(time: u64) -> String {
    if time == 0 {
        "--:--:--".into()
    } else {
        format!(
            "{:02}:{:02}:{:02}",
            (time / 3600) % 24,
            (time / 60) % 60,
            time % 60
        )
    }
}
fn render_entities(
    frame: &mut Frame<'_>,
    body: Rect,
    inspector: &mut Inspector,
    observation: &Observation,
    category: Category,
    theme: &Theme,
) {
    let plain = inspector.plain_language;
    let data_width = ((u32::from(body.width) * 66 / 100) as u16).saturating_sub(2);
    let entities = observation.entities(category);
    let current = inspector
        .path
        .last()
        .and_then(|(key, _, _)| entities.iter().find(|entity| entity.key == *key));
    inspector.choices.clear();
    let mut history: Vec<(String, String)> = Vec::new();
    let mut data = Vec::new();
    let mut header = if plain {
        "TIME UTC   NAME · call count"
    } else {
        "TIME UTC   NAME · communications"
    }
    .to_owned();
    if let Some(entity) = current {
        header = format!(
            "{} · {} · {} · [Esc] {}",
            if plain {
                inspector
                    .path
                    .iter()
                    .filter_map(|(key, _, _)| {
                        entities
                            .iter()
                            .find(|entry| entry.key == *key)
                            .map(|entry| entry.name.as_str())
                    })
                    .collect::<Vec<_>>()
                    .join(" › ")
            } else {
                entity.name.clone()
            },
            if plain { "History" } else { "HISTORY" },
            if inspector.raw {
                "RAW · [r] formatted"
            } else {
                "[r] raw"
            },
            "back",
        );
        if category == Category::Agents {
            history.push((
                format!("assignment:{}", entity.key),
                format!("{}  {}", clock(entity.first_seen), "Received assignment"),
            ));
            history.push((
                format!("progress:{}", entity.key),
                if plain {
                    "▶ Open activity in the main window".into()
                } else {
                    "▶ Open agent progress in main window".into()
                },
            ));
            for key in &entity.children {
                if let Some(child) = entities.iter().find(|child| child.key == *key) {
                    history.push((
                        key.clone(),
                        format!("{}  Agent → {}", clock(child.first_seen), child.name),
                    ));
                }
            }
        } else if category == Category::Mcp {
            history.push((
                format!("connection:{}", entity.key),
                "Protocol / message patterns · 2026-07-28 mapping".into(),
            ));
        }
        let mut protocol_history = Vec::new();
        for (number, index) in entity.calls.iter().enumerate() {
            let call = &observation.communications[*index];
            let label = payload_summary(&call.input)
                .lines()
                .next()
                .unwrap_or("No input supplied")
                .chars()
                .take(70)
                .collect::<String>();
            if category == Category::Mcp {
                if let Some(mapping) = mcp::hook_mapping(&call.tool, &call.input) {
                    protocol_history.push((
                        call.started,
                        format!("mcp-request:{index}"),
                        format!(
                            "{}  {} → {} · request · HOOK MAPPED",
                            clock(call.started),
                            call.agent,
                            mapping.method
                        ),
                    ));
                    if let Some(finished) = call.finished {
                        protocol_history.push((
                            finished,
                            format!("mcp-result:{index}"),
                            format!(
                                "{}  {} · {} · HOOK MAPPED",
                                clock(finished),
                                mapping.method,
                                mcp::result_state(call)
                            ),
                        ));
                    }
                }
                continue;
            }
            history.push((
                format!("call:{index}"),
                format!(
                    "{}  #{} {} → {} · {} · {}",
                    clock(call.started),
                    number + 1,
                    presentation::agent_name(observation, &call.agent),
                    presentation::tool_name(&call.tool),
                    call.status,
                    label
                ),
            ));
        }
        for index in &entity.mcp_messages {
            let message = &observation.mcp_messages[*index];
            protocol_history.push((
                message.time,
                format!("mcp-wire:{index}"),
                format!(
                    "{}  {} · {} · {} · WIRE",
                    clock(message.time),
                    message.agent,
                    message.frame.stage(),
                    message.frame.method
                ),
            ));
        }
        protocol_history.sort_by_key(|(time, _, _)| *time);
        history.extend(
            protocol_history
                .into_iter()
                .map(|(_, key, title)| (key, title)),
        );
        if !entity.details.is_empty() {
            history.push((
                format!("evidence:{}", entity.key),
                if plain {
                    "Technical details / source".into()
                } else {
                    "Source / configuration evidence".into()
                },
            ));
        }
        inspector.selected = inspector.selected.min(history.len().saturating_sub(1));
        if let Some((key, _)) = history.get(inspector.selected) {
            if let Some(index) = key
                .strip_prefix("mcp-wire:")
                .and_then(|index| index.parse::<usize>().ok())
            {
                let message = &observation.mcp_messages[index];
                communication_lines(
                    &mut data,
                    "MCP message",
                    &message.describe(&observation.mcp_messages),
                    data_width,
                );
                communication_lines(
                    &mut data,
                    if inspector.raw {
                        "raw captured frame"
                    } else {
                        "message data"
                    },
                    &if inspector.raw {
                        serde_json::to_string_pretty(message).unwrap_or_default()
                    } else {
                        payload_summary(&message.frame.payload)
                    },
                    data_width,
                );
            } else if let Some(index) = key
                .strip_prefix("mcp-request:")
                .or_else(|| key.strip_prefix("mcp-result:"))
                .and_then(|index| index.parse::<usize>().ok())
            {
                let call = &observation.communications[index];
                let mapping = mcp::hook_mapping(&call.tool, &call.input).unwrap();
                communication_lines(
                    &mut data,
                    "MCP mapping",
                    &format!(
                        "{}
{} → {}
method: {}
state: {}
JSON-RPC id / wire protocol version: UNKNOWN",
                        mapping.evidence,
                        call.agent,
                        mapping.server,
                        mapping.method,
                        mcp::result_state(call)
                    ),
                    data_width,
                );
                let payload = if key.starts_with("mcp-request:") {
                    &call.input
                } else {
                    &call.output
                };
                communication_lines(
                    &mut data,
                    if key.starts_with("mcp-request:") {
                        "request input"
                    } else {
                        "result / error"
                    },
                    &if inspector.raw {
                        serde_json::to_string_pretty(call).unwrap_or_default()
                    } else {
                        payload_summary(payload)
                    },
                    data_width,
                );
            } else if let Some(index) = key
                .strip_prefix("call:")
                .and_then(|index| index.parse::<usize>().ok())
            {
                let call = &observation.communications[index];
                if inspector.raw {
                    communication_lines(
                        &mut data,
                        "RAW stored communication (sanitized/bounded)",
                        &serde_json::to_string_pretty(call).unwrap_or_default(),
                        data_width,
                    );
                } else {
                    communication_lines(
                        &mut data,
                        if plain {
                            "What happened"
                        } else {
                            "communication"
                        },
                        &format!(
                            "{} → {} · {} · {} UTC",
                            call.agent,
                            if call.target.is_empty() {
                                &call.tool
                            } else {
                                &call.target
                            },
                            call.status,
                            clock(call.started)
                        ),
                        data_width,
                    );
                    communication_lines(
                        &mut data,
                        if plain { "Vstup" } else { "input" },
                        &payload_summary(&call.input),
                        data_width,
                    );
                    let output_summary = payload_summary(&call.output);
                    communication_lines(
                        &mut data,
                        if plain { "Result" } else { "output" },
                        if call.output.is_empty() && call.status == "ongoing" {
                            "ongoing (completion not observed)"
                        } else {
                            &output_summary
                        },
                        data_width,
                    );
                }
            } else if key.starts_with("evidence:") {
                for detail in &entity.details {
                    communication_lines(
                        &mut data,
                        if plain { "Evidence source" } else { "source" },
                        detail,
                        data_width,
                    );
                }
            } else if key.starts_with("assignment:") {
                communication_lines(
                    &mut data,
                    "Received assignment",
                    if entity.assignment.is_empty() {
                        if plain {
                            "The provider did not expose the exact assignment. Captured data is available in technical details (R)."
                        } else {
                            "Exact assignment not supplied by provider. Open raw data for captured tool input."
                        }
                    } else {
                        &entity.assignment
                    },
                    data_width,
                );
            } else if key.starts_with("progress:") {
                communication_lines(
                    &mut data,
                    if plain {
                        "Agent activity"
                    } else {
                        "Agent progress"
                    },
                    "Enter/click opens this agent's recorded assignment, messages and tool activity in the main window. Read-only view; Esc returns to the terminal.",
                    data_width,
                );
            } else if key.starts_with("connection:") {
                communication_lines(
                    &mut data,
                    "Connection evidence",
                    "Display model: MCP 2026-07-28. No initialize handshake in this revision: protocol version and capabilities belong to each request. Legacy initialize is shown only when captured. Hook mapping does not prove a wire method, JSON-RPC id, protocol version, progress or subscription. WIRE rows require a supplied JSON-RPC capture. Patterns: request/result/error; input_required + inputResponses retry; subscriptions/listen + notifications.",
                    data_width,
                );
            } else {
                communication_lines(
                    &mut data,
                    if plain { "Next agent" } else { "Linked agent" },
                    if plain {
                        "Enter or click opens this agent's history and received assignment."
                    } else {
                        "Enter/click opens this agent's history and received assignment."
                    },
                    data_width,
                );
            }
        }
        if history.is_empty() {
            data.push(Line::from(if plain {
                "No calls have been captured yet."
            } else {
                "No communications observed."
            }));
        }
    } else {
        for entity in &entities {
            history.push((
                entity.key.clone(),
                format!(
                    "{}  {} · {} {}",
                    clock(entity.first_seen),
                    entity.name,
                    entity.calls.len() + entity.mcp_messages.len(),
                    if plain { "calls" } else { "communications" }
                ),
            ));
        }
        data.push(Line::from(if plain {
            "Enter or click opens the communication history."
        } else {
            "Enter/click opens communication history."
        }));
    }
    let [heading, content] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
    frame.render_widget(Paragraph::new(header), heading);
    let [list_area, data_area] = if inspector.expanded {
        if inspector.vim_layout && inspector.narrow {
            if inspector.data_focused {
                [Rect::default(), content]
            } else {
                [content, Rect::default()]
            }
        } else {
            let width = if inspector.vim_layout {
                inspector.list_width.clamp(15, 85)
            } else {
                34
            };
            Layout::horizontal([
                Constraint::Percentage(width),
                Constraint::Percentage(100 - width),
            ])
            .areas(content)
        }
    } else {
        [content, Rect::default()]
    };
    inspector.detail_rect = inspector.expanded.then_some(data_area);
    let (list_area, data_area) = if inspector.expanded {
        let list_active = !(inspector.vim_layout && inspector.data_focused);
        let list_block = theme.block(
            if plain && list_active {
                " Communication history · active pane "
            } else {
                " Communication history "
            },
            list_active,
        );
        let data_block = theme.block(
            if inspector.raw {
                if plain {
                    " Technical details · [R/Esc] overview "
                } else {
                    " Raw data · [R/Esc] formatted "
                }
            } else {
                if plain {
                    " Output / input · [r] technical details "
                } else {
                    " Selected data · [r] raw · [Ctrl+u/d] scroll "
                }
            },
            !list_active,
        );
        let list_inner = list_block.inner(list_area);
        let data_inner = data_block.inner(data_area);
        frame.render_widget(list_block, list_area);
        frame.render_widget(data_block, data_area);
        (list_inner, data_inner)
    } else {
        (list_area, data_area)
    };
    inspector.event_count = history.len();
    inspector.selected = inspector.selected.min(history.len().saturating_sub(1));
    inspector.choices = history.iter().map(|(key, _)| key.clone()).collect();
    let height = usize::from(list_area.height.max(1));
    if inspector.selected < inspector.scroll {
        inspector.scroll = inspector.selected;
    }
    if inspector.selected >= inspector.scroll + height {
        inspector.scroll = inspector.selected + 1 - height;
    }
    inspector.max_scroll = history.len().saturating_sub(height);
    inspector.scroll = inspector.scroll.min(inspector.max_scroll);
    inspector.event_rows.clear();
    let lines = history
        .iter()
        .enumerate()
        .map(|(index, (_, title))| {
            if index >= inspector.scroll && index < inspector.scroll + height {
                inspector
                    .event_rows
                    .push((list_area.y + (index - inspector.scroll) as u16, index));
            }
            Line::from(Span::styled(
                format!(
                    "{} {}",
                    if index == inspector.selected {
                        ">"
                    } else {
                        " "
                    },
                    title
                ),
                if index == inspector.selected {
                    Style::new().fg(theme.blue).bg(theme.surface)
                } else {
                    Style::new().fg(theme.text)
                },
            ))
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(lines).scroll((inspector.scroll as u16, 0)),
        list_area,
    );
    inspector.text = data.iter().map(ToString::to_string).collect();
    if inspector.expanded {
        inspector.max_data_scroll = data.len().saturating_sub(usize::from(data_area.height));
        inspector.data_scroll = inspector.data_scroll.min(inspector.max_data_scroll);
        frame.render_widget(
            Paragraph::new(data).scroll((inspector.data_scroll.min(65535) as u16, 0)),
            data_area,
        );
    }
}

pub(crate) fn render_agent_progress(
    frame: &mut Frame<'_>,
    area: Rect,
    inspector: &mut Inspector,
    observation: &Observation,
    theme: &Theme,
) {
    let Some(key) = &inspector.main_agent else {
        return;
    };
    let (name, lines) = presentation::agent_progress(
        observation,
        key,
        inspector.main_raw,
        area.width.saturating_sub(2),
        theme,
        inspector.plain_language,
    );
    let block = theme.block(
        format!(
            " {} · {name} · {} · [r] {} · [Esc] {} ",
            if inspector.plain_language {
                "Agent activity"
            } else {
                "Agent progress"
            },
            if inspector.plain_language {
                "read-only record"
            } else {
                "recorded"
            },
            if inspector.main_raw {
                "formatted"
            } else {
                "raw"
            },
            "back",
        ),
        true,
    );
    let body = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);

    inspector.text = lines.iter().map(ToString::to_string).collect();
    inspector.max_main_scroll = lines.len().saturating_sub(usize::from(body.height));
    inspector.main_scroll = inspector.main_scroll.min(inspector.max_main_scroll);
    frame.render_widget(
        Paragraph::new(lines).scroll((inspector.main_scroll.min(65535) as u16, 0)),
        body,
    );
}

// Materialize wrapping so scrolling uses the actual number of display rows.
fn communication_lines(lines: &mut Vec<Line<'static>>, label: &str, content: &str, width: u16) {
    lines.push(Line::from(format!("  {label}:")));
    let width = usize::from(width.max(1));
    for source in content.lines() {
        let mut row = String::new();
        let mut used = 0;
        for ch in source.replace('\t', "    ").chars() {
            let size = Span::raw(ch.to_string()).width();
            if used + size > width && !row.is_empty() {
                lines.push(Line::from(std::mem::take(&mut row)));
                used = 0;
            }
            row.push(ch);
            used += size;
        }
        lines.push(Line::from(row));
    }
}

/// Requests for application navigation and lifecycle controls; details never execute them.
pub(crate) enum DetailAction {
    Stay,
    Leave,
    Help,
    Quit,
    Stop,
}
impl Inspector {
    pub fn key(&mut self, key: crossterm::event::KeyEvent, rows: u16) -> DetailAction {
        use crossterm::event::{KeyCode, KeyModifiers};

        if self.expanded
            && (matches!(key.code, KeyCode::Char('r' | 'R'))
                || (self.raw && key.code == KeyCode::Esc))
        {
            self.raw = !self.raw;
            self.data_scroll = 0;
            self.scroll = 0;
            return DetailAction::Stay;
        }
        if self.expanded
            && self.tab != 4
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('u' | 'd' | 'b' | 'f'))
        {
            let amount = usize::from(rows.max(1)) / 2 + 1;
            self.data_scroll = if matches!(key.code, KeyCode::Char('d' | 'f')) {
                self.data_scroll
                    .saturating_add(amount)
                    .min(self.max_data_scroll)
            } else {
                self.data_scroll.saturating_sub(amount)
            };
            return DetailAction::Stay;
        }
        if self.expanded && key.code == KeyCode::Esc {
            self.back();
            return DetailAction::Stay;
        }
        if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            self.open_selected();
            if self.main_agent.is_some() {
                return DetailAction::Leave;
            }
            return DetailAction::Stay;
        }
        if self.expanded && self.tab != 4 && matches!(key.code, KeyCode::Char('J' | 'K')) {
            self.selected = if key.code == KeyCode::Char('J') {
                self.selected
                    .saturating_add(1)
                    .min(self.choices.len().saturating_sub(1))
            } else {
                self.selected.saturating_sub(1)
            };
            self.scroll = 0;
            return DetailAction::Stay;
        }
        if !self.expanded || self.tab != 4 {
            self.data_scroll = 0;
            self.selected_event = None;
            let max = self.event_count.saturating_sub(1);
            let control = key.modifiers.contains(KeyModifiers::CONTROL);
            let step = (usize::from(rows) / 2).max(1);
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.selected = self.selected.saturating_add(1).min(max)
                }
                KeyCode::Char('k') | KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                KeyCode::PageDown => self.selected = self.selected.saturating_add(step).min(max),
                KeyCode::PageUp => self.selected = self.selected.saturating_sub(step),
                KeyCode::Char('d' | 'f') if control => {
                    self.selected = self.selected.saturating_add(step).min(max)
                }
                KeyCode::Char('u' | 'b') if control => {
                    self.selected = self.selected.saturating_sub(step)
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.selected = 0;
                    self.scroll = 0;
                }
                KeyCode::Char('G') | KeyCode::End => self.selected = max,
                KeyCode::Enter | KeyCode::Char(' ') => self.expanded = !self.expanded,
                _ => {}
            }
            if matches!(
                key.code,
                KeyCode::Char('j' | 'k' | 'g' | 'G')
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Home
                    | KeyCode::End
                    | KeyCode::PageUp
                    | KeyCode::PageDown
            ) || (control && matches!(key.code, KeyCode::Char('u' | 'd' | 'b' | 'f')))
            {
                return DetailAction::Stay;
            }
        }
        let page = usize::from(rows.max(1));
        let half = (page / 2).max(1);
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let movement = match key.code {
            KeyCode::PageDown => Some((true, page)),
            KeyCode::PageUp => Some((false, page)),
            KeyCode::Char('d') if control => Some((true, half)),
            KeyCode::Char('u') if control => Some((false, half)),
            KeyCode::Char('f') if control => Some((true, page)),
            KeyCode::Char('b') if control => Some((false, page)),
            _ => None,
        };
        if let Some((down, amount)) = movement {
            self.scroll = if down {
                self.scroll.saturating_add(amount).min(65535)
            } else {
                self.scroll.saturating_sub(amount)
            };
            return DetailAction::Stay;
        }
        match key.code {
            KeyCode::Esc => {
                self.open = false;
                return DetailAction::Leave;
            }
            KeyCode::Char('h' | '[') | KeyCode::Left => {
                self.reset_tab((self.tab + 4) % 5);
            }
            KeyCode::Char('l' | ']') | KeyCode::Right => {
                self.reset_tab((self.tab + 1) % 5);
            }
            KeyCode::Char(c @ '1'..='5') => {
                self.reset_tab((c as u8 - b'1') as usize);
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll = self.scroll.saturating_add(1).min(65535)
            }
            KeyCode::Char('k') | KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = 65535,
            KeyCode::Char('?') => return DetailAction::Help,
            KeyCode::Char('q') => return DetailAction::Quit,
            KeyCode::Char('s') => return DetailAction::Stop,
            _ => {}
        }
        DetailAction::Stay
    }
}

impl Inspector {
    pub fn recorded_key(&mut self, key: crossterm::event::KeyEvent) -> DetailAction {
        use crossterm::event::KeyCode;
        match key.code {
            KeyCode::Char('r' | 'R') => {
                self.main_raw = !self.main_raw;
                self.main_scroll = 0;
            }
            KeyCode::Esc if self.main_raw => {
                self.main_raw = false;
                self.main_scroll = 0;
            }
            KeyCode::Esc => {
                self.main_agent = None;
                return DetailAction::Leave;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.main_scroll = self.main_scroll.saturating_add(1).min(self.max_main_scroll)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.main_scroll = self.main_scroll.saturating_sub(1)
            }
            KeyCode::Char('g') | KeyCode::Home => self.main_scroll = 0,
            KeyCode::Char('G') | KeyCode::End => self.main_scroll = self.max_main_scroll,
            _ => return DetailAction::Stay,
        }
        DetailAction::Stay
    }
}
