use serde_json::Value;

const PAYLOAD_CHARS: usize = 2048;

// Limit before transport, preserve readable newlines, remove terminal controls.
pub fn text(value: &str) -> String {
    let mut chars = value
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t');
    let mut result: String = chars.by_ref().take(PAYLOAD_CHARS).collect();
    if chars.next().is_some() {
        result.push_str("\n[… truncated]");
    }
    result
}

pub fn payload(value: Option<&Value>) -> String {
    fn redact(value: &mut Value, depth: usize) {
        if depth > 16 {
            *value = Value::String("[depth limit]".into());
            return;
        }
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    let key = key.to_ascii_lowercase();
                    if [
                        "secret",
                        "password",
                        "token",
                        "authorization",
                        "api_key",
                        "apikey",
                        "cookie",
                        "credential",
                        "private_key",
                    ]
                    .iter()
                    .any(|part| key.contains(part))
                    {
                        *value = Value::String("[redacted]".into());
                    } else {
                        redact(value, depth + 1);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    redact(item, depth + 1);
                }
            }
            _ => {}
        }
    }
    let Some(value) = value else {
        return String::new();
    };
    let mut value = value.clone();
    redact(&mut value, 0);
    text(&match value {
        Value::String(value) => value,
        value => serde_json::to_string_pretty(&value).unwrap_or_default(),
    })
}
