//! A passive graph. Hook and wire evidence remain separate edges.
use crate::contracts::{Category, Snapshot, mcp, workflow::MAP_OBSERVATION_PREFIX};

/// Workflow jobs send an assignment and return a result; hooks only capture tool events.
fn workflow_call(id: &str) -> bool {
    id.starts_with(MAP_OBSERVATION_PREFIX)
}
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub summary: String,
    pub details: String,
    pub observed: bool,
    pub parent: String,
}
#[derive(Clone)]
pub struct Event {
    pub id: String,
    pub time: u64,
    pub reverse: bool,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub channel: String,
    pub call: String,
    pub input: String,
    pub output: String,
    pub raw: String,
}
#[derive(Clone)]
pub struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub evidence: &'static str,
    pub pending: usize,
    pub error: bool,
    pub events: Vec<Event>,
}
#[derive(Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub agent_events: Vec<(String, Event)>,
    pub clipped: usize,
    pub connected: bool,
}
pub fn edge<'a>(
    edges: &'a mut BTreeMap<String, Edge>,
    from: &str,
    to: &str,
    evidence: &'static str,
) -> &'a mut Edge {
    let id = format!("{from}\u{1f}{to}\u{1f}{evidence}");
    edges.entry(id.clone()).or_insert_with(|| Edge {
        id,
        from: from.into(),
        to: to.into(),
        evidence,
        pending: 0,
        error: false,
        events: Vec::new(),
    })
}
/// Prefix of built-in tool objects (`tool:Bash`).
pub const TOOL_PREFIX: &str = "tool:";
fn delegation(tool: &str) -> bool {
    matches!(
        tool.strip_prefix("collaboration").unwrap_or(tool),
        "spawn_agent" | "Agent" | "Task"
    )
}
fn snippet(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or("Unavailable")
        .chars()
        .take(90)
        .collect()
}
pub fn project(snapshot: &Snapshot) -> Graph {
    let mut nodes = BTreeMap::new();
    let mut edges = BTreeMap::new();
    for entity in snapshot.entities(Category::Agents) {
        let observed =
            entity.first_seen > 0 || !entity.calls.is_empty() || !entity.messages.is_empty();
        let role = if entity.key == "agent:main" {
            "main"
        } else if entity.key.starts_with("remote:") {
            "remote"
        } else {
            "child"
        };
        let pending = entity
            .calls
            .iter()
            .filter(|&&i| {
                snapshot.communications.get(i).is_some_and(|c| {
                    snapshot.canonical_agent(&c.agent)
                        == entity.key.strip_prefix("agent:").unwrap_or("")
                        && c.finished.is_none()
                })
            })
            .count();
        let lifecycle = snapshot
            .timeline
            .iter()
            .rev()
            .find(|e| {
                format!("agent:{}", snapshot.canonical_agent(&e.event.agent)) == entity.key
                    && matches!(
                        e.event.event.as_str(),
                        "SubagentStart" | "SubagentStop" | "SessionStart" | "SessionEnd"
                    )
            })
            .map(|e| format!("{} · {}", e.time, e.event.event))
            .unwrap_or_else(|| "Unavailable".into());
        let last_time = snapshot
            .agent_records
            .iter()
            .find(|r| format!("agent:{}", snapshot.canonical_agent(&r.id)) == entity.key)
            .map(|r| r.last_message_time.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Unavailable");
        let last = entity
            .messages
            .last()
            .map(|(phase, text)| format!("{phase}: {} · {last_time}", snippet(text)))
            .unwrap_or_else(|| "Unavailable".into());
        let mut parent = String::new();
        for record in &snapshot.timeline {
            if format!("agent:{}", snapshot.canonical_agent(&record.event.agent)) == entity.key
                && !record.event.parent_agent.is_empty()
            {
                parent = format!(
                    "agent:{}",
                    snapshot.canonical_agent(&record.event.parent_agent)
                );
            }
        }
        for record in &snapshot.agent_records {
            if format!("agent:{}", snapshot.canonical_agent(&record.id)) == entity.key
                && !record.parent.is_empty()
            {
                parent = format!("agent:{}", snapshot.canonical_agent(&record.parent));
            }
        }
        nodes.insert(entity.key.clone(),Node{id:entity.key.clone(),name:entity.name.clone(),kind:"[A]",summary:format!("{role} · {pending} without results\nTask: {}\nLast message: {last}",snippet(&entity.assignment)),details:format!("Agent: {}\nRole: {role}\nProvider: {}\nLifecycle: {lifecycle}\nProcess state: {}\nAssignment:\n{}\n\nPublic messages:\n{}\n\nSource: captured events / public transcript.\nScope: bounded history; missing data does not prove inactivity.",entity.name,if entity.key.starts_with("remote:"){"Unavailable"}else{snapshot.provider.program()},if role=="main"{"see the interactive session state"}else{"Unavailable"},if entity.assignment.is_empty(){"Unavailable"}else{&entity.assignment},entity.messages.iter().map(|(kind,text)|format!("{kind}: {text}")).collect::<Vec<_>>().join("\n\n")),observed,parent});
    }
    nodes.entry("agent:main".into()).or_insert(Node {
        id: "agent:main".into(),
        name: snapshot.provider.program().into(),
        kind: "[A]",
        summary: "main · assignment unavailable".into(),
        details: "Main agent · process state is shown in the session bar.\nAssignment: Unavailable"
            .into(),
        observed: true,
        parent: String::new(),
    });
    for entity in snapshot.entities(Category::Mcp) {
        let mut types = BTreeSet::new();
        let mut names = BTreeSet::new();
        for mapping in &snapshot.mappings {
            if mcp::hook_mapping(&mapping.tool, "{}")
                .is_some_and(|m| format!("mcp:{}", m.server) == entity.key)
            {
                names.insert(mapping.name.clone());
                types.insert(match mapping.resource_type.as_str() {
                    "database" => "[DB]",
                    "documents" => "[DOC]",
                    "files" => "[FS]",
                    "api" => "[API]",
                    _ => {
                        if mapping.kind == "rag" {
                            "[DOC]"
                        } else {
                            "[MCP]"
                        }
                    }
                });
            }
        }
        let kind = if types.len() == 1 {
            types.first().copied().unwrap_or("[MCP]")
        } else {
            "[MCP]"
        };
        let name = if names.len() == 1 {
            names
                .first()
                .cloned()
                .unwrap_or_else(|| entity.name.clone())
        } else {
            entity.name.clone()
        };
        let observed = !entity.calls.is_empty() || !entity.mcp_messages.is_empty();
        nodes.insert(entity.key.clone(),Node{id:entity.key,name,kind,summary:if observed{"Observed communication"}else{"Configuration only"}.into(),details:format!("Server: {}\nTransport path: through an MCP server\nType: {kind} · explicit metadata or unspecified MCP\n{}",entity.name,entity.details.join("\n")),observed,parent:String::new()});
    }
    for mapping in snapshot.mappings.iter().filter(|m| m.kind == "rag") {
        if let Some(server) = mcp::hook_mapping(&mapping.tool, "{}") {
            let id = format!("mcp:{}", server.server);
            nodes.entry(id.clone()).or_insert_with(||Node{id,name:mapping.name.clone(),kind:match mapping.resource_type.as_str(){"database"=>"[DB]","files"=>"[FS]","api"=>"[API]",_=>"[DOC]"},summary:"Configuration only · declared resource".into(),details:format!("Server: {}\nTransport path: through an MCP server\nDeclared integration: {}\nDoes not prove connection or usage.",server.server,mapping.name),observed:false,parent:String::new()});
        }
    }
    for node in nodes.values() {
        if !node.parent.is_empty() {
            edge(&mut edges, &node.parent, &node.id, "parent");
        }
    }
    for call in &snapshot.communications {
        let from = format!("agent:{}", snapshot.canonical_agent(&call.agent));
        let mut targets = Vec::new();
        if let Some(mapping) = mcp::hook_mapping(&call.tool, &call.input) {
            targets.push((format!("mcp:{}", mapping.server), "Tool events"));
        }
        if !call.target.is_empty() {
            let method = call
                .tool
                .strip_prefix("collaboration")
                .unwrap_or(&call.tool);
            targets.push((
                format!("agent:{}", snapshot.canonical_agent(&call.target)),
                if matches!(method, "spawn_agent" | "Agent" | "Task") {
                    "delegation"
                } else {
                    "agent message"
                },
            ));
        }
        for mapping in snapshot
            .mappings
            .iter()
            .filter(|m| m.tool == call.tool && m.kind == "a2a")
        {
            targets.push((format!("remote:{}", call.tool), "agent message"));
            let _ = mapping;
        }
        // Built-in tools (Bash, Read, exec_command…) have no other target: each
        // becomes one shared tool object, like an MCP server. Delegation tools
        // stay agent links even when the hook did not name the recipient.
        if targets.is_empty() && !delegation(&call.tool) && !call.tool.is_empty() {
            let id = format!("{TOOL_PREFIX}{}", call.tool);
            nodes.entry(id.clone()).or_insert_with(|| Node {
                id: id.clone(),
                name: call.tool.clone(),
                kind: "[T]",
                summary: String::new(),
                details: format!(
                    "Tool: {}\nType: built-in tool of the assistant\nSource: hook events (tool start / tool result).\nScope: bounded history; a missing result does not prove the call is still running.",
                    call.tool
                ),
                observed: true,
                parent: String::new(),
            });
            targets.push((id, "Tool events"));
        }
        for (to, evidence) in targets {
            let relation = edge(&mut edges, &from, &to, evidence);
            relation.pending += usize::from(call.finished.is_none());
            relation.error |= call.status == "error";
            let id = call.observation_id.clone();
            relation.events.push(Event {
                id: format!("{id}:input"),
                time: call.started,
                reverse: false,
                kind: if workflow_call(&call.observation_id) {
                    "assignment sent"
                } else {
                    "tool invocation"
                }
                .into(),
                status: if workflow_call(&call.observation_id) {
                    if call.finished.is_none() {
                        "Working"
                    } else {
                        "Delivered"
                    }
                } else if call.finished.is_none() {
                    "No captured completion"
                } else {
                    "Captured attempt"
                }
                .into(),
                title: if workflow_call(&call.observation_id) && !call.skill.is_empty() {
                    call.skill.clone()
                } else {
                    call.tool.clone()
                },
                channel: if workflow_call(&call.observation_id) {
                    "Factory design workflow"
                } else {
                    "Unavailable (hook)"
                }
                .into(),
                call: call.call.clone(),
                input: call.input.clone(),
                output: String::new(),
                raw: serde_json::to_string_pretty(call).unwrap_or_default(),
            });
            if let Some(time) = call.finished {
                // A successful send/spawn is an acknowledgement, never a reply from the recipient.
                relation.events.push(Event {
                    id: format!("{id}:output"),
                    time,
                    reverse: evidence == "Tool events",
                    kind: if workflow_call(&call.observation_id) {
                        "result returned"
                    } else if evidence == "Tool events" {
                        "tool result"
                    } else {
                        "tool acknowledgment; not a recipient reply"
                    }
                    .into(),
                    status: if call.status == "error" {
                        "Error"
                    } else if workflow_call(&call.observation_id) {
                        "Completed"
                    } else {
                        "Captured completion"
                    }
                    .into(),
                    title: if workflow_call(&call.observation_id) && !call.skill.is_empty() {
                        call.skill.clone()
                    } else {
                        call.tool.clone()
                    },
                    channel: if workflow_call(&call.observation_id) {
                        "Factory design workflow"
                    } else {
                        "Unavailable (hook)"
                    }
                    .into(),
                    call: call.call.clone(),
                    input: String::new(),
                    output: call.output.clone(),
                    raw: serde_json::to_string_pretty(call).unwrap_or_default(),
                });
            }
        }
    }
    super::chorus::project(snapshot, &mut nodes, &mut edges);
    // Wire requests are keyed by direction as well as agent/server/channel/typed RPC ID.
    // Notifications create events but never count as unanswered requests.
    let mut pending = BTreeMap::<String, BTreeSet<String>>::new();
    let mut methods = BTreeMap::new();
    for message in &snapshot.mcp_messages {
        let from = format!("agent:{}", snapshot.canonical_agent(&message.agent));
        let to = format!("mcp:{}", message.frame.server);
        let relation = edge(&mut edges, &from, &to, "Captured protocol messages");
        let f = &message.frame;
        let reverse = f.direction == mcp::Direction::ServerToClient;
        let request_direction = if matches!(f.kind.as_str(), "result" | "error") {
            !reverse
        } else {
            reverse
        };
        let correlation = format!("{}:{request_direction}:{:?}", f.channel, f.id);
        let method_key = format!("{}:{correlation}", relation.id);
        if f.kind == "request" {
            methods.insert(method_key.clone(), f.method.clone());
        }
        let method = methods.get(&method_key).cloned();
        let requests = pending.entry(relation.id.clone()).or_default();
        match f.kind.as_str() {
            "request" => {
                requests.insert(correlation);
            }
            "result" | "error" => {
                requests.remove(&correlation);
            }
            "notification" => {
                if let Some(id) = &f.cancelled_request {
                    requests.remove(&format!("{}:{reverse}:{:?}", f.channel, Some(id)));
                }
            }
            _ => {}
        }
        relation.error |= f.kind == "error" || f.tool_error;
        relation.events.push(Event {
            id: format!("wire:{}", message.sequence),
            time: message.time,
            reverse,
            kind: f.kind.clone(),
            status: if f.kind == "error" || f.tool_error {
                "Error"
            } else {
                "Captured message"
            }
            .into(),
            title: if f.method.is_empty() {
                method.unwrap_or_else(|| "response · request unavailable".into())
            } else {
                f.method.clone()
            },
            channel: f.channel.clone(),
            call: f
                .id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "no RPC ID (notification)".into()),
            input: if matches!(f.kind.as_str(), "request" | "notification") {
                f.payload.clone()
            } else {
                String::new()
            },
            output: if matches!(f.kind.as_str(), "result" | "error") {
                f.payload.clone()
            } else {
                String::new()
            },
            raw: serde_json::to_string_pretty(message).unwrap_or_default(),
        });
    }
    for relation in edges.values_mut() {
        if let Some(requests) = pending.get(&relation.id) {
            relation.pending = requests.len();
        }
        relation.events.sort_by_key(|e| e.time);
    }
    let mut agent_events = Vec::new();
    for call in &snapshot.communications {
        let agent = format!("agent:{}", snapshot.canonical_agent(&call.agent));
        let base = Event {
            id: format!("{}:input", call.observation_id),
            time: call.started,
            reverse: false,
            kind: if workflow_call(&call.observation_id) {
                "assignment sent"
            } else {
                "tool invocation"
            }
            .into(),
            status: if workflow_call(&call.observation_id) {
                if call.finished.is_none() {
                    "Working"
                } else {
                    "Delivered"
                }
            } else if call.finished.is_none() {
                "No captured completion"
            } else {
                "Captured attempt"
            }
            .into(),
            title: if workflow_call(&call.observation_id) && !call.skill.is_empty() {
                call.skill.clone()
            } else {
                call.tool.clone()
            },
            channel: if workflow_call(&call.observation_id) {
                "Factory design workflow"
            } else {
                "Unavailable (hook)"
            }
            .into(),
            call: call.call.clone(),
            input: call.input.clone(),
            output: String::new(),
            raw: serde_json::to_string_pretty(call).unwrap_or_default(),
        };
        // A workflow job's own node lists what it was assigned and what it returned.
        let recipients: Vec<String> =
            if workflow_call(&call.observation_id) && !call.target.is_empty() {
                vec![
                    agent.clone(),
                    format!("agent:{}", snapshot.canonical_agent(&call.target)),
                ]
            } else {
                vec![agent.clone()]
            };
        for agent in &recipients {
            agent_events.push((agent.clone(), base.clone()));
        }
        if let Some(time) = call.finished {
            for agent in recipients.iter().skip(1) {
                agent_events.push((
                    agent.clone(),
                    Event {
                        id: format!("{}:output", call.observation_id),
                        time,
                        kind: "result returned".into(),
                        status: if call.status == "error" {
                            "Error"
                        } else {
                            "Completed"
                        }
                        .into(),
                        input: String::new(),
                        output: call.output.clone(),
                        ..base.clone()
                    },
                ));
            }
            agent_events.push((
                agent,
                Event {
                    id: format!("{}:output", call.observation_id),
                    time,
                    kind: if workflow_call(&call.observation_id) {
                        "result returned"
                    } else {
                        "tool result (not a recipient reply)"
                    }
                    .into(),
                    status: if call.status == "error" {
                        "Error"
                    } else if workflow_call(&call.observation_id) {
                        "Completed"
                    } else {
                        "Captured completion"
                    }
                    .into(),
                    input: String::new(),
                    output: call.output.clone(),
                    ..base
                },
            ));
        }
    }
    for (agent, attention) in &snapshot.attention.agents {
        let id = format!("agent:{}", snapshot.canonical_agent(agent));
        if let Some(node) = nodes.get_mut(&id) {
            let state = attention.state;
            node.summary = format!(
                "{} {}{} · {}",
                state.badge(),
                state.label(),
                if attention.reason.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", attention.reason)
                },
                node.summary
            );
            node.details.push_str(&format!(
                "\nAttention: {} · {} · since {}\nSource: hook events; blocked only on explicit approval/question events.",
                state.label(),
                if attention.reason.is_empty() { "no reason supplied" } else { &attention.reason },
                attention.since
            ));
        }
    }
    for node in nodes.values_mut() {
        if node.id == "agent:main" {
            node.name = format!("{} · main", snapshot.provider.program());
        }
        if node.kind == "[T]" {
            let into = edges.values().filter(|e| e.to == node.id);
            let (mut calls, mut pending, mut errors) = (0, 0, 0);
            for edge in into {
                calls += edge
                    .events
                    .iter()
                    .filter(|e| e.id.ends_with(":input"))
                    .count();
                pending += edge.pending;
                errors += edge.events.iter().filter(|e| e.status == "Error").count();
            }
            node.summary = format!(
                "{calls} call{}{}{}",
                if calls == 1 { "" } else { "s" },
                if pending > 0 {
                    format!(" · {pending} without result")
                } else {
                    String::new()
                },
                if errors > 0 {
                    format!(" · ! {errors} error{}", if errors == 1 { "" } else { "s" })
                } else {
                    String::new()
                }
            );
            continue;
        }
        if node.kind != "[A]" {
            let mut totals = BTreeMap::<&str, usize>::new();
            for edge in edges
                .values()
                .filter(|e| e.to == node.id && e.evidence != "parent")
            {
                *totals.entry(edge.evidence).or_default() += edge.pending;
            }
            let counts = totals
                .into_iter()
                .map(|(kind, count)| {
                    format!(
                        "{}: {count} without results",
                        if kind == "Tool events" {
                            "hooks"
                        } else {
                            "wire"
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            if !counts.is_empty() {
                node.summary.push_str(&format!("\n{counts}"));
            }
        }
    }
    Graph {
        agent_events,
        nodes: nodes.into_values().collect(),
        edges: edges.into_values().collect(),
        clipped: snapshot.clipped,
        connected: snapshot.connected
            && !snapshot
                .timeline
                .iter()
                .rev()
                .find(|e| {
                    matches!(e.event.event.as_str(), "SessionStart" | "SessionEnd")
                        && snapshot.canonical_agent(&e.event.agent) == "main"
                })
                .is_some_and(|e| e.event.event == "SessionEnd"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{AgentRecord, Communication, provider::Provider};

    // This fixture owns only evidence values: there is no collector, IPC or process.
    fn snapshot() -> Snapshot {
        Snapshot {
            entries: Vec::new(),
            activity: Default::default(),
            communications: Default::default(),
            timeline: Default::default(),
            mcp_messages: Default::default(),
            agent_records: Vec::new(),
            log_path: None,
            notes: Vec::new(),
            connected: true,
            clipped: 0,
            inventory_pending: false,
            mappings: Vec::new(),
            provider: Provider::Codex,
            version: "codex-cli 0.165.0".into(),
            hooks_enabled: false,
            attention: Default::default(),
        }
    }
    fn call(agent: &str, id: &str, tool: &str, failed: bool, finished: bool) -> Communication {
        Communication {
            observation_id: format!("{agent}:{id}"),
            agent: agent.into(),
            tool: tool.into(),
            call: id.into(),
            target: String::new(),
            skill: String::new(),
            input: "{}".into(),
            output: String::new(),
            status: if failed { "error" } else { "ongoing" },
            started: 1,
            finished: finished.then_some(2),
            categories: vec![Category::Mcp],
        }
    }
    #[test]
    fn workflow_assignments_read_as_assignments_on_both_agents() {
        let mut snapshot = snapshot();
        let mut assign = call("fleetui-design-workflow", "1", "spawn_agent", false, true);
        assign.observation_id = format!("{MAP_OBSERVATION_PREFIX}job");
        assign.target = "design-review-1".into();
        assign.skill = "Reviewer: Architecture (Review 1, v1)".into();
        assign.status = "completed";
        assign.output = "2 finding(s)".into();
        snapshot.communications.push_back(assign);
        let graph = project(&snapshot);
        let reviewer = graph
            .nodes
            .iter()
            .find(|n| n.id == "agent:design-review-1")
            .unwrap();
        assert!(reviewer.observed);
        let edge = graph
            .edges
            .iter()
            .find(|e| e.to == "agent:design-review-1")
            .unwrap();
        assert_eq!(edge.events[0].kind, "assignment sent");
        assert_eq!(edge.events[1].kind, "result returned");
        assert_eq!(
            edge.events[0].title,
            "Reviewer: Architecture (Review 1, v1)"
        );
        assert_eq!(edge.events[0].channel, "Factory design workflow");
    }
    #[test]
    fn shared_resource_parallel_calls_errors_and_parent_are_distinct_evidence() {
        let mut snapshot = snapshot();
        snapshot.agent_records.push(AgentRecord {
            id: "child".into(),
            name: "child".into(),
            parent: "main".into(),
            ..Default::default()
        });
        snapshot.communications.extend([
            call("main", "1", "mcp__docs__search", false, false),
            call("main", "2", "mcp__docs__search", true, true),
            call("child", "3", "mcp__docs__search", false, false),
        ]);
        let graph = project(&snapshot);
        assert_eq!(graph.nodes.iter().filter(|n| n.id == "mcp:docs").count(), 1);
        let main = graph
            .edges
            .iter()
            .find(|e| e.from == "agent:main" && e.to == "mcp:docs")
            .unwrap();
        assert_eq!(main.pending, 1);
        assert!(main.error);
        assert_eq!(graph.edges.iter().filter(|e| e.to == "mcp:docs").count(), 2);
        assert_eq!(
            graph
                .edges
                .iter()
                .filter(|e| e.evidence == "parent")
                .count(),
            1
        );
        let mut send = call("main", "4", "collaborationsend_message", false, true);
        send.target = "child".into();
        snapshot.communications.push_back(send);
        let graph = project(&snapshot);
        let edge = graph
            .edges
            .iter()
            .find(|e| e.evidence == "agent message")
            .unwrap();
        assert!(edge.events.iter().all(|e| !e.reverse));
    }
    #[test]
    fn chorus_calls_become_channels_peers_and_attention_badges() {
        let mut snapshot = snapshot();
        let mut join = call("main", "1", "mcp__chorus__join", false, true);
        join.input = r##"{"agent":"api","swarm":"auth","channels":["#arch"],"model":"m"}"##.into();
        let mut send = call("main", "2", "mcp__chorus__send", false, true);
        send.input = r##"{"agent":"api","to":"@qa","text":"ready for review"}"##.into();
        send.output = r##"[{"type":"text","text":"sent @qa#3\n--- unread ---\n#arch#4 @lead: plan pinned\n@qa->me#2: on it"}]"##.into();
        snapshot.communications.extend([join, send]);
        let mut blocked = crate::contracts::attention::Attention::default();
        blocked.apply(
            &crate::contracts::HookEvent {
                session: "s".into(),
                event: "PermissionRequest".into(),
                tool: "Bash".into(),
                skill: String::new(),
                agent: "main".into(),
                agent_type: String::new(),
                call: String::new(),
                parent_agent: String::new(),
                target_agent: String::new(),
                input: String::new(),
                output: String::new(),
                notice: String::new(),
                mcp: None,
            },
            1,
        );
        snapshot.attention = blocked;
        let graph = project(&snapshot);
        let ids: Vec<_> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(ids.contains(&"chorus:#arch"), "{ids:?}");
        assert!(ids.contains(&"remote:chorus:@qa"), "{ids:?}");
        assert!(ids.contains(&"remote:chorus:@lead"), "{ids:?}");
        let has = |from: &str, to: &str| {
            graph.edges.iter().any(|e| {
                e.from == from && e.to == to && e.evidence == super::super::chorus::EVIDENCE
            })
        };
        assert!(has("agent:main", "remote:chorus:@qa"));
        assert!(has("remote:chorus:@lead", "chorus:#arch"));
        assert!(has("remote:chorus:@qa", "agent:main"));
        let main = graph.nodes.iter().find(|n| n.id == "agent:main").unwrap();
        assert!(
            main.summary.starts_with("! Needs you (Approval: Bash)"),
            "{}",
            main.summary
        );
        assert!(main.summary.contains("Chorus: @api · swarm auth"));
    }
    #[test]
    fn built_in_tools_become_shared_tool_objects_but_delegation_does_not() {
        let mut snapshot = snapshot();
        snapshot.agent_records.push(AgentRecord {
            id: "child".into(),
            name: "child".into(),
            parent: "main".into(),
            ..Default::default()
        });
        let mut bash = call("main", "1", "Bash", false, true);
        bash.input = r#"{"command":"cargo test"}"#.into();
        snapshot.communications.extend([
            bash,
            call("main", "2", "Bash", true, true),
            call("child", "3", "Bash", false, false),
            call("main", "4", "Read", false, true),
            call("main", "5", "Task", false, true),
            call("main", "6", "mcp__docs__search", false, true),
        ]);
        let graph = project(&snapshot);
        let tools = graph
            .nodes
            .iter()
            .filter(|n| n.kind == "[T]")
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(tools, ["tool:Bash", "tool:Read"]);
        let bash = graph.nodes.iter().find(|n| n.id == "tool:Bash").unwrap();
        assert_eq!(bash.summary, "3 calls · 1 without result · ! 1 error");
        let from = |agent: &str| {
            graph
                .edges
                .iter()
                .find(|e| e.from == agent && e.to == "tool:Bash")
                .unwrap()
        };
        assert_eq!(from("agent:main").events.len(), 4, "two calls with results");
        assert_eq!(from("agent:child").pending, 1);
        assert!(graph.nodes.iter().any(|n| n.id == "mcp:docs"));
        assert!(!graph.nodes.iter().any(|n| n.id == "tool:Task"));
    }
    fn frame(kind: &str, id: Option<serde_json::Value>, direction: mcp::Direction) -> mcp::Frame {
        mcp::Frame {
            server: "docs".into(),
            channel: "channel-a".into(),
            direction,
            kind: kind.into(),
            id,
            method: if kind == "request" {
                "sampling/createMessage"
            } else {
                "notifications/test"
            }
            .into(),
            version: String::new(),
            result_type: String::new(),
            progress_token: None,
            subscription_id: None,
            cancelled_request: None,
            retry: false,
            input_requests: Vec::new(),
            payload: "{}".into(),
            client_capabilities_present: false,
            tool_error: false,
        }
    }
    #[test]
    fn wire_server_requests_notifications_and_hook_counts_do_not_merge() {
        use mcp::Direction::{ClientToServer, ServerToClient};
        let mut snapshot = snapshot();
        snapshot
            .communications
            .push_back(call("main", "1", "mcp__docs__search", false, false));
        for frame in [
            frame("request", Some(7.into()), ServerToClient),
            frame("request", Some(7.into()), ServerToClient),
            frame("notification", None, ServerToClient),
        ] {
            snapshot.mcp_messages.push_back(mcp::Message {
                sequence: snapshot.mcp_messages.len() as u64,
                time: 1,
                agent: "main".into(),
                frame,
            });
        }
        let graph = project(&snapshot);
        let wire = graph
            .edges
            .iter()
            .find(|e| e.evidence == "Captured protocol messages")
            .unwrap();
        assert_eq!(wire.pending, 1);
        assert!(wire.events[0].reverse);
        snapshot.mcp_messages.push_back(mcp::Message {
            sequence: 3,
            time: 2,
            agent: "main".into(),
            frame: frame("result", Some(7.into()), ClientToServer),
        });
        let graph = project(&snapshot);
        let wire = graph
            .edges
            .iter()
            .find(|e| e.evidence == "Captured protocol messages")
            .unwrap();
        assert_eq!(wire.pending, 0);
        assert!(!wire.events.last().unwrap().reverse);
        assert_eq!(
            graph
                .edges
                .iter()
                .find(|e| e.evidence == "Tool events")
                .unwrap()
                .pending,
            1
        );
    }
}
