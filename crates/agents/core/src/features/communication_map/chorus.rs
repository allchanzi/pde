//! Chorus (goadesign/chorus) swarm traffic derived from observed MCP tool calls.
//!
//! Chorus exposes `who`, `join`, `leave`, `send` and `read` on one MCP server.
//! The hook only sees this agent's calls, so peers and channels appear as far
//! as those calls and their (bounded) results reveal them; nothing here proves
//! that a peer received or read a message.
use super::projection::{Edge, Event, Node, edge};
use crate::contracts::{Communication, Snapshot, mcp};
use serde_json::Value;
use std::collections::BTreeMap;

pub const EVIDENCE: &str = "Chorus message (hook-derived)";
const JOINED: &str = "Chorus channel (hook-derived)";

fn is_chorus(call: &Communication) -> Option<String> {
    let mapping = mcp::hook_mapping(&call.tool, &call.input)?;
    if !mapping.server.to_ascii_lowercase().contains("chorus") {
        return None;
    }
    call.tool.rsplit("__").next().map(str::to_owned)
}

/// Reads one string field; falls back to a scan when the preview was truncated.
fn field(input: &str, name: &str) -> Option<String> {
    if let Ok(value) = serde_json::from_str::<Value>(input) {
        return value.get(name)?.as_str().map(str::to_owned);
    }
    let key = format!("\"{name}\"");
    let rest = &input[input.find(&key)? + key.len()..];
    let rest = rest
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_owned())
}
fn channels(input: &str) -> Vec<String> {
    serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|v| v.get("channels").cloned())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .filter(|c| valid(c, '#'))
        .map(str::to_owned)
        .collect()
}
/// Chorus handles: a sigil, then `[A-Za-z0-9][A-Za-z0-9_-]{0,31}`.
fn valid(handle: &str, sigil: char) -> bool {
    let Some(name) = handle.strip_prefix(sigil) else {
        return false;
    };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}
fn handle(text: &str, sigil: char) -> Option<&str> {
    let end = text
        .char_indices()
        .skip(1)
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
        .map_or(text.len(), |(i, _)| i);
    valid(&text[..end], sigil).then_some(&text[..end])
}
/// MCP results arrive as JSON content blocks; collect their text.
fn text(output: &str) -> String {
    fn collect(value: &Value, out: &mut String) {
        match value {
            Value::String(s) => {
                out.push_str(s);
                out.push('\n');
            }
            Value::Array(items) => items.iter().for_each(|i| collect(i, out)),
            Value::Object(fields) => {
                if let Some(t) = fields.get("text") {
                    collect(t, out)
                } else {
                    fields.values().for_each(|v| collect(v, out))
                }
            }
            _ => {}
        }
    }
    match serde_json::from_str::<Value>(output) {
        Ok(value) => {
            let mut out = String::new();
            collect(&value, &mut out);
            out
        }
        Err(_) => output.to_owned(),
    }
}

/// One received line: `#arch#2↩#1 @api: text`, or a DM `@lead->me#1: text`.
fn received(line: &str) -> Option<(String, Option<String>, String)> {
    let line = line.trim();
    if let Some(channel) = handle(line, '#') {
        let at = line.find(" @")? + 1;
        let sender = handle(&line[at..], '@')?;
        let body = line[at + sender.len()..]
            .trim_start_matches(" (human)")
            .trim_start_matches(':')
            .trim();
        return Some((sender.into(), Some(channel.into()), body.into()));
    }
    // `-` is legal inside a handle, so split on the arrow before validating.
    let (sender, rest) = line.split_once("->")?;
    if !valid(sender, '@') {
        return None;
    }
    let body = rest.split_once(':').map_or("", |(_, b)| b.trim());
    Some((sender.into(), None, body.into()))
}

fn event(call: &Communication, suffix: &str, reverse: bool, title: &str, body: &str) -> Event {
    Event {
        id: format!("{}:chorus:{suffix}", call.observation_id),
        time: call.finished.unwrap_or(call.started),
        reverse,
        kind: "Chorus message".into(),
        status: "Observed through this agent's tool call".into(),
        title: title.into(),
        channel: "Chorus MCP".into(),
        call: call.call.clone(),
        input: if reverse { String::new() } else { body.into() },
        output: if reverse { body.into() } else { String::new() },
        raw: serde_json::to_string_pretty(call).unwrap_or_default(),
    }
}

fn channel_node(nodes: &mut BTreeMap<String, Node>, name: &str) -> String {
    let id = format!("chorus:{name}");
    nodes.entry(id.clone()).or_insert_with(|| Node {
        id: id.clone(),
        name: name.into(),
        kind: "[CH]",
        summary: "Chorus channel".into(),
        details: format!(
            "Chorus channel {name}\nSeen in this agent's join/send/read calls.\n\
             Members and history outside those calls are not observed."
        ),
        observed: true,
        parent: String::new(),
    });
    id
}
fn peer_node(nodes: &mut BTreeMap<String, Node>, name: &str, swarm: &str) -> String {
    let id = format!("remote:chorus:{name}");
    nodes.entry(id.clone()).or_insert_with(|| Node {
        id: id.clone(),
        name: name.into(),
        kind: "[A]",
        summary: format!(
            "Chorus peer{}",
            if swarm.is_empty() {
                String::new()
            } else {
                format!(" · swarm {swarm}")
            }
        ),
        details: format!(
            "Chorus peer {name}\nAnother agent session on the same Chorus server.\n\
             Its process, provider and state are not observed by Fleetui."
        ),
        observed: true,
        parent: String::new(),
    });
    id
}

pub fn project(
    snapshot: &Snapshot,
    nodes: &mut BTreeMap<String, Node>,
    edges: &mut BTreeMap<String, Edge>,
) {
    // Our handle per local agent, learned from join/who.
    let mut identity = BTreeMap::<String, (String, String)>::new();
    for call in &snapshot.communications {
        let Some(method) = is_chorus(call) else {
            continue;
        };
        let agent = format!("agent:{}", snapshot.canonical_agent(&call.agent));
        if matches!(method.as_str(), "join" | "who")
            && let Some(name) = field(&call.input, "agent")
        {
            let swarm = field(&call.input, "swarm").unwrap_or_default();
            identity.insert(agent.clone(), (format!("@{name}"), swarm));
        }
        let (me, swarm) = identity.get(&agent).cloned().unwrap_or_default();
        let resolve = |nodes: &mut BTreeMap<String, Node>, peer: &str| {
            if peer == me || peer == "@me" {
                agent.clone()
            } else {
                peer_node(nodes, peer, &swarm)
            }
        };
        match method.as_str() {
            "join" => {
                for channel in channels(&call.input) {
                    let to = channel_node(nodes, &channel);
                    let link = edge(edges, &agent, &to, JOINED);
                    link.events
                        .push(event(call, &channel, false, "join", &channel));
                }
            }
            "send" => {
                if let Some(to) = field(&call.input, "to") {
                    let target = if valid(&to, '#') {
                        channel_node(nodes, &to)
                    } else if valid(&to, '@') {
                        resolve(nodes, &to)
                    } else {
                        continue;
                    };
                    let body = field(&call.input, "text").unwrap_or_default();
                    let link = edge(edges, &agent, &target, EVIDENCE);
                    link.pending += usize::from(call.finished.is_none());
                    link.error |= call.status == "error";
                    link.events
                        .push(event(call, "send", false, &format!("send → {to}"), &body));
                }
            }
            _ => {}
        }
        // Piggybacked unread (send) and drained messages (read) name other senders.
        if matches!(method.as_str(), "send" | "read") {
            for (index, line) in text(&call.output).lines().enumerate() {
                let Some((sender, channel, body)) = received(line) else {
                    continue;
                };
                let from = resolve(nodes, &sender);
                let to = match channel {
                    Some(channel) => channel_node(nodes, &channel),
                    None => agent.clone(),
                };
                if from == to {
                    continue;
                }
                let title = format!(
                    "{sender} → {}",
                    if to == agent { "this agent" } else { &to[7..] }
                );
                edge(edges, &from, &to, EVIDENCE).events.push(event(
                    call,
                    &format!("rx{index}"),
                    false,
                    &title,
                    &body,
                ));
            }
        }
    }
    for (agent, (me, swarm)) in identity {
        if let Some(node) = nodes.get_mut(&agent) {
            node.summary
                .push_str(&format!("\nChorus: {me} · swarm {swarm}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_lines_follow_chorus_wire_text() {
        assert_eq!(
            received("#arch#2↩#1 @api: done"),
            Some(("@api".into(), Some("#arch".into()), "done".into()))
        );
        assert_eq!(
            received("#arch#3 @tom (human): ship it"),
            Some(("@tom".into(), Some("#arch".into()), "ship it".into()))
        );
        assert_eq!(
            received("@lead->me#1: review please"),
            Some(("@lead".into(), None, "review please".into()))
        );
        assert_eq!(received("none"), None);
        assert_eq!(received("sent #arch#14"), None);
        assert_eq!(received("--- unread ---"), None);
    }

    #[test]
    fn truncated_preview_still_yields_target() {
        assert_eq!(
            field(r##"{"agent": "api", "to": "#arch", "text": "long…"##, "to"),
            Some("#arch".into())
        );
        assert_eq!(
            field(r##"{"to":"@qa","text":"x"}"##, "to"),
            Some("@qa".into())
        );
        assert!(!valid("#bad name", '#'));
        assert!(valid("@api_2", '@'));
    }
}
