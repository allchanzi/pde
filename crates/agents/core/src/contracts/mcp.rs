//! Passive presentation of MCP 2026-07-28 patterns. Never sends protocol messages.
use super::clean;
use super::evidence::Communication;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    ClientToServer,
    ServerToClient,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub server: String,
    pub channel: String,
    pub direction: Direction,
    pub kind: String,
    pub id: Option<Value>,
    pub method: String,
    pub version: String,
    pub result_type: String,
    pub progress_token: Option<Value>,
    pub subscription_id: Option<Value>,
    pub cancelled_request: Option<Value>,
    pub retry: bool,
    pub input_requests: Vec<String>,
    pub payload: String,
    pub client_capabilities_present: bool,
    pub tool_error: bool,
}
#[derive(Clone, Serialize)]
pub struct Message {
    pub time: u64,
    pub sequence: u64,
    pub agent: String,
    pub frame: Frame,
}
fn id(value: Option<&Value>) -> Option<Value> {
    value
        .filter(|value| match value {
            Value::String(s) => !s.is_empty() && clean(s) == *s,
            Value::Number(n) => n.is_i64() || n.is_u64(),
            _ => false,
        })
        .cloned()
}
impl Frame {
    pub fn valid(&self) -> bool {
        [
            &self.server,
            &self.channel,
            &self.method,
            &self.version,
            &self.kind,
            &self.result_type,
        ]
        .iter()
        .all(|s| clean(s) == **s)
            && match self.kind.as_str() {
                "request" => self.id.is_some() && !self.method.is_empty(),
                "notification" => self.id.is_none() && !self.method.is_empty(),
                "result" => self.id.is_some() && self.method.is_empty(),
                "error" => self.method.is_empty(),
                _ => false,
            }
            && !self.server.is_empty()
            && !self.channel.is_empty()
            && matches!(
                self.kind.as_str(),
                "request" | "result" | "error" | "notification"
            )
            && [
                &self.id,
                &self.progress_token,
                &self.subscription_id,
                &self.cancelled_request,
            ]
            .iter()
            .all(|v| v.as_ref().is_none_or(|v| id(Some(v)).is_some()))
            && self.input_requests.len() <= 16
            && self
                .input_requests
                .iter()
                .all(|s| s.chars().count() <= 402 && !s.chars().any(char::is_control))
            && self.payload.chars().count() <= 2100
            && !self
                .payload
                .chars()
                .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    }
    pub fn stage(&self) -> &str {
        match (
            self.kind.as_str(),
            self.method.as_str(),
            self.result_type.as_str(),
        ) {
            ("request", "subscriptions/listen", _) => "subscribe",
            ("request", _, _) if self.retry => "MRTR retry (new request)",
            ("result", _, "input_required") => "MRTR input required",
            ("result", _, _) if self.tool_error => "tool error (result)",
            ("notification", "notifications/progress", _) => "progress",
            ("notification", "notifications/cancelled", _) => "cancellation",
            ("notification", "notifications/subscriptions/acknowledged", _) => {
                "subscription acknowledged"
            }
            ("notification", "notifications/message", _) => "log notification",
            _ => &self.kind,
        }
    }
}
impl Message {
    pub fn request<'a>(&self, messages: &'a std::collections::VecDeque<Self>) -> Option<&'a Self> {
        messages.iter().rev().find(|other| {
            let request = &other.frame;
            other.sequence < self.sequence
                && other.agent == self.agent
                && request.server == self.frame.server
                && request.channel == self.frame.channel
                && request.kind == "request"
                && request.direction == Direction::ClientToServer
                && (self.frame.kind != "notification"
                    || !messages.iter().any(|end| {
                        end.sequence > other.sequence
                            && end.sequence < self.sequence
                            && end.agent == other.agent
                            && end.frame.server == request.server
                            && end.frame.channel == request.channel
                            && ((end.frame.direction == Direction::ServerToClient
                                && matches!(end.frame.kind.as_str(), "result" | "error")
                                && end.frame.id == request.id)
                                || (end.frame.direction == Direction::ClientToServer
                                    && end.frame.method == "notifications/cancelled"
                                    && end.frame.cancelled_request == request.id))
                    }))
                && if self.frame.kind == "notification" {
                    self.frame
                        .cancelled_request
                        .as_ref()
                        .is_some_and(|token| request.id.as_ref() == Some(token))
                        || self
                            .frame
                            .subscription_id
                            .as_ref()
                            .is_some_and(|token| request.id.as_ref() == Some(token))
                        || self
                            .frame
                            .progress_token
                            .as_ref()
                            .is_some_and(|token| request.progress_token.as_ref() == Some(token))
                } else {
                    self.frame.id.is_some() && request.id == self.frame.id
                }
        })
    }
    pub fn describe(&self, messages: &std::collections::VecDeque<Self>) -> String {
        let request = self.request(messages);
        let method = if self.frame.method.is_empty() {
            request
                .map(|request| request.frame.method.as_str())
                .unwrap_or("unknown method (request missing)")
        } else {
            &self.frame.method
        };
        let mut lines = vec![
            format!("MCP · WIRE OBSERVED · {}", self.frame.stage()),
            format!(
                "{} · {} · channel={}",
                self.agent, self.frame.server, self.frame.channel
            ),
            format!("direction: {:?} · method: {method}", self.frame.direction),
            format!(
                "JSON-RPC id: {}",
                self.frame
                    .id
                    .as_ref()
                    .map(Value::to_string)
                    .unwrap_or_else(|| "none (notification/unmatched error)".into())
            ),
        ];
        let version = if self.frame.version.is_empty() {
            request
                .map(|request| request.frame.version.as_str())
                .unwrap_or("")
        } else {
            &self.frame.version
        };
        lines.push(format!(
            "protocol version: {}",
            if version.is_empty() {
                "UNKNOWN (not inferred)"
            } else {
                version
            }
        ));
        if matches!(self.frame.kind.as_str(), "result" | "error")
            && self.frame.direction == Direction::ClientToServer
        {
            lines.push(
                "Compatibility: client responses are not a 2026-07-28 pattern (may be legacy)."
                    .into(),
            );
        }
        if self.frame.kind == "request" && self.frame.direction == Direction::ServerToClient {
            lines.push("Compatibility: server-initiated request is not a 2026-07-28 pattern (may be legacy).".into());
        }
        if self.frame.kind == "request"
            && version == "2026-07-28"
            && !self.frame.client_capabilities_present
        {
            lines.push("Missing required clientCapabilities metadata for 2026-07-28.".into());
        }
        if self.frame.method == "initialize" {
            lines
                .push("Legacy initialization; modern 2026-07-28 uses per-request metadata.".into());
        }
        if !self.frame.input_requests.is_empty() {
            lines.push(format!(
                "inputRequests: {}",
                self.frame.input_requests.join(", ")
            ));
        }
        if self.frame.retry {
            lines.push("Retry is a separate request; requestState remains opaque and is not used to infer a chain.".into());
        }
        if self.frame.kind == "notification" {
            lines.push(format!(
                "request correlation: {}",
                if request.is_some() {
                    "matched by progressToken/subscriptionId in same agent/server/channel"
                } else {
                    "UNKNOWN / request missing"
                }
            ));
        }
        lines.join("\n")
    }
}

#[derive(Clone, Serialize)]
pub struct HookMapping {
    pub server: String,
    pub method: String,
    pub evidence: &'static str,
}
pub fn hook_mapping(tool: &str, input: &str) -> Option<HookMapping> {
    if let Some(tool) = tool.strip_prefix("mcp__") {
        let (server, name) = tool.split_once("__")?;
        return Some(HookMapping {
            server: server.into(),
            method: format!("tools/call · {name}"),
            evidence: "HOOK MAPPED (wire/version/id not observed)",
        });
    }
    let method = match tool {
        "list_mcp_resources" => "resources/list",
        "list_mcp_resource_templates" => "resources/templates/list",
        "read_mcp_resource" => "resources/read",
        _ => return None,
    };
    let input: Value = serde_json::from_str(input).unwrap_or(Value::Null);
    Some(HookMapping {
        server: input
            .get("server")
            .and_then(Value::as_str)
            .map(clean)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown-server (client aggregate)".into()),
        method: method.into(),
        evidence: "HOOK MAPPED (wire/version/id not observed)",
    })
}
pub fn result_state(call: &Communication) -> &str {
    if call.status == "ongoing" {
        return "ongoing";
    }
    if call.status == "error" {
        return "provider/tool failure (JSON-RPC error unknown)";
    }
    let result: Value = serde_json::from_str(&call.output).unwrap_or(Value::Null);
    let result = result.get("result").unwrap_or(&result);
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        "tool error (not JSON-RPC error)"
    } else if result.get("resultType").and_then(Value::as_str) == Some("input_required") {
        "MRTR input required (payload)"
    } else {
        "completed (hook result; wire response unknown)"
    }
}
