use super::{clean, communication};
use crate::contracts::mcp::{Direction, Frame, Message, hook_mapping};
use serde_json::Value;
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
    pub fn from_capture(value: &Value) -> Option<Self> {
        let server = value.get("server")?.as_str()?;
        let channel = value.get("channel")?.as_str()?;
        if server.is_empty()
            || channel.is_empty()
            || clean(server) != server
            || clean(channel) != channel
        {
            return None;
        }
        let direction = serde_json::from_value(value.get("direction")?.clone()).ok()?;
        let message = value.get("message")?;
        if message.get("jsonrpc")?.as_str()? != "2.0" {
            return None;
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        if clean(method) != method {
            return None;
        }
        let message_id = id(message.get("id"));
        if message.get("id").is_some() && message_id.is_none() {
            return None;
        }
        let kind = if !method.is_empty() {
            if message.get("result").is_some() || message.get("error").is_some() {
                return None;
            }
            if message_id.is_some() {
                "request"
            } else {
                "notification"
            }
        } else if message.get("result").is_some()
            && message.get("error").is_none()
            && message_id.is_some()
        {
            "result"
        } else if message.get("error").is_some() && message.get("result").is_none() {
            "error"
        } else {
            return None;
        };
        let meta = message
            .pointer("/params/_meta")
            .or_else(|| message.pointer("/result/_meta"));
        let result_type = message
            .pointer("/result/resultType")
            .and_then(Value::as_str)
            .unwrap_or("");
        let input_requests = message
            .pointer("/result/inputRequests")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .take(16)
            .map(|(key, value)| {
                format!(
                    "{}: {}",
                    clean(key),
                    clean(
                        value
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                    )
                )
            })
            .collect();
        Some(Self {
            server: server.into(),
            channel: channel.into(),
            direction,
            kind: kind.into(),
            id: message_id,
            method: method.into(),
            version: clean(
                meta.and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
            result_type: clean(result_type),
            progress_token: id(message
                .pointer("/params/progressToken")
                .or_else(|| meta.and_then(|m| m.get("progressToken")))),
            subscription_id: id(meta.and_then(|m| m.get("io.modelcontextprotocol/subscriptionId"))),
            cancelled_request: id(message.pointer("/params/requestId")),
            retry: message.pointer("/params/inputResponses").is_some(),
            input_requests,
            payload: communication::payload(Some(message)),
            client_capabilities_present: meta.is_some_and(|m| {
                m.get("io.modelcontextprotocol/clientCapabilities")
                    .is_some()
            }),
            tool_error: message
                .pointer("/result/isError")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    fn frame(direction: &str, message: Value) -> Frame {
        Frame::from_capture(&serde_json::json!({"server":"docs","channel":"pipe-1","direction":direction,"message":message})).unwrap()
    }
    fn request(id: Value, method: &str) -> Value {
        serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"progressToken":"p1"}}})
    }
    fn message(sequence: u64, frame: Frame) -> Message {
        Message {
            time: sequence,
            sequence,
            agent: "main".into(),
            frame,
        }
    }
    #[test]
    fn correlates_typed_rpc_ids_and_scopes_progress_to_active_request_channel() {
        let first = message(
            1,
            frame(
                "client_to_server",
                request(serde_json::json!(1), "tools/call"),
            ),
        );
        let progress = message(
            2,
            frame(
                "server_to_client",
                serde_json::json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":"p1","progress":50,"total":100}}),
            ),
        );
        let mut messages = VecDeque::from([first, progress]);
        assert!(messages[1].request(&messages).is_some());
        let mut wrong_channel = message(3, messages[1].frame.clone());
        wrong_channel.frame.channel = "other".into();
        assert!(wrong_channel.request(&messages).is_none());
        let wrong_id = message(
            3,
            frame(
                "server_to_client",
                serde_json::json!({"jsonrpc":"2.0","id":"1","result":{"resultType":"complete"}}),
            ),
        );
        assert!(wrong_id.request(&messages).is_none());
        messages.push_back(message(
            3,
            frame(
                "server_to_client",
                serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"resultType":"complete"}}),
            ),
        ));
        assert_eq!(
            messages[2].request(&messages).unwrap().frame.method,
            "tools/call"
        );
        let late_progress = message(4, messages[1].frame.clone());
        assert!(late_progress.request(&messages).is_none());
    }
    #[test]
    fn recognizes_mrtr_and_subscriptions_without_inventing_rpc_or_retry_ids() {
        let required = frame(
            "server_to_client",
            serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"resultType":"input_required","requestState":"opaque-state","inputRequests":{"login":{"method":"elicitation/create"}}}}),
        );
        assert_eq!(required.stage(), "MRTR input required");
        assert_eq!(required.input_requests, ["login: elicitation/create"]);
        let mut retry = request(serde_json::json!(2), "tools/call");
        retry["params"]["inputResponses"] = serde_json::json!({"login":{"action":"accept"}});
        assert_eq!(
            frame("client_to_server", retry).stage(),
            "MRTR retry (new request)"
        );
        let listen = message(
            1,
            frame(
                "client_to_server",
                request(serde_json::json!(9), "subscriptions/listen"),
            ),
        );
        let ack = message(
            2,
            frame(
                "server_to_client",
                serde_json::json!({"jsonrpc":"2.0","method":"notifications/subscriptions/acknowledged","params":{"_meta":{"io.modelcontextprotocol/subscriptionId":9}}}),
            ),
        );
        assert_eq!(listen.frame.stage(), "subscribe");
        let messages = VecDeque::from([listen, ack]);
        assert_eq!(
            messages[1].request(&messages).unwrap().frame.method,
            "subscriptions/listen"
        );
        assert!(messages[1].describe(&messages).contains("2026-07-28"));
        let cancellation = message(
            3,
            frame(
                "client_to_server",
                serde_json::json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9}}),
            ),
        );
        assert_eq!(cancellation.frame.stage(), "cancellation");
        assert!(cancellation.request(&messages).is_some());
        let mut after_cancel = messages;
        after_cancel.push_back(cancellation);
        let late = message(4, after_cancel[1].frame.clone());
        assert!(late.request(&after_cancel).is_none());
        let mapping = hook_mapping("mcp__docs__search", "{}").unwrap();
        assert_eq!(mapping.method, "tools/call · search");
        assert!(mapping.evidence.contains("HOOK MAPPED"));
        assert_eq!(
            hook_mapping("list_mcp_resources", "{}").unwrap().server,
            "unknown-server (client aggregate)"
        );
    }
    #[test]
    fn invalid_jsonrpc_is_rejected_and_payload_secrets_are_redacted() {
        let input = serde_json::json!({"server":"docs","channel":"p","direction":"client_to_server","message":{"jsonrpc":"2.0","id":null,"method":"tools/call"}});
        assert!(Frame::from_capture(&input).is_none());
        let mut request = request(serde_json::json!(3), "tools/call");
        request["params"]["password"] = serde_json::json!("sensitive-value");
        let captured = frame("client_to_server", request);
        assert!(captured.valid());
        assert!(!captured.payload.contains("sensitive-value"));
        let mut invalid = captured;
        invalid.kind = "notification".into();
        assert!(!invalid.valid());
    }
}
