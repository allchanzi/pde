//! Readable previews of the stored, already sanitized hook payloads.
use serde_json::Value;

pub fn payload_summary(content: &str) -> String {
    if content.is_empty() {
        return "not supplied by provider".into();
    }
    if serde_json::from_str::<Value>(content).is_err()
        && content.trim_start().starts_with('{')
        && content.contains("truncated]")
    {
        let mut fields = Vec::new();
        // Recover only complete scalar values from a clipped JSON preview.
        // Do not fabricate a total count or parse unfinished values.
        for key in ["title", "server", "status", "isError"] {
            for (position, _) in content.match_indices(&format!("\"{key}\"")) {
                if position > 0 && content.as_bytes()[position - 1] == b'\\' {
                    continue;
                }
                let rest = &content[position + key.len() + 2..];
                let Some(rest) = rest.trim_start().strip_prefix(':') else {
                    continue;
                };
                if let Some(Ok(value)) = serde_json::Deserializer::from_str(rest.trim_start())
                    .into_iter::<Value>()
                    .next()
                    && matches!(value, Value::String(_) | Value::Bool(_) | Value::Number(_))
                {
                    let value = value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string());
                    let field = format!("{key}: {}", short(&value));
                    if !fields.contains(&field) && fields.len() < 8 {
                        fields.push(field);
                    }
                }
            }
        }
        let mut result = "Partial JSON preview · source was truncated".to_owned();
        if !fields.is_empty() {
            result.push('\n');
            result.push_str(&fields.join("\n"));
        }
        result.push_str("\nCaptured raw data: [r]");
        return result;
    }
    let value =
        serde_json::from_str::<Value>(content).unwrap_or_else(|_| Value::String(content.into()));
    let mut rows = Vec::new();
    summarize(&value, "", &mut rows, 0);
    if rows.len() > 16 {
        rows.truncate(16);
        rows.push("… more fields in raw [r]".into());
    }
    rows.join("\n")
}
fn short(value: &str) -> String {
    if value.starts_with("gAAAA") && value.len() > 80 {
        return format!(
            "[opaque/encrypted payload: {} characters · raw [r]]",
            value.chars().count()
        );
    }
    let mut lines = value.lines();
    let first = lines.by_ref().take(8).collect::<Vec<_>>().join("\n");
    let mut result: String = first.chars().take(600).collect();
    if lines.next().is_some() || first.chars().count() > 600 {
        result.push_str("\n… more in raw [r]");
    }
    result
}
fn summarize(value: &Value, path: &str, rows: &mut Vec<String>, depth: usize) {
    if rows.len() > 16 || depth > 12 {
        return;
    }
    match value {
        Value::Object(fields) => {
            if let Some(items) = fields.get("resources").and_then(Value::as_array) {
                rows.push(format!("Resources returned: {}", items.len()));
                for item in items.iter().take(8) {
                    let name = item
                        .get("title")
                        .or_else(|| item.get("name"))
                        .or_else(|| item.get("uri"))
                        .and_then(Value::as_str)
                        .unwrap_or("unnamed resource");
                    let server = item
                        .get("server")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown server");
                    rows.push(format!("• {} · {}", short(name), server));
                }
                if items.len() > 8 {
                    rows.push("… remaining resources in raw [r]".into());
                }
                return;
            }
            if let Some(items) = fields.get("tools").and_then(Value::as_array) {
                rows.push(format!("Tools returned: {}", items.len()));
                for item in items.iter().take(8) {
                    rows.push(format!(
                        "• {}",
                        item.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("unnamed tool")
                    ));
                }
                if items.len() > 8 {
                    rows.push("… remaining tools in raw [r]".into());
                }
                return;
            }
            // MCP/app wrappers often repeat the same result several times.
            // Prefer the actual structured result, retain wrappers in raw mode.
            if let Some(structured) = fields.get("structuredContent").filter(|v| !v.is_null()) {
                summarize(structured, path, rows, depth + 1);
                if let Some(error) = fields.get("isError") {
                    rows.push(format!("isError: {error}"));
                }
                return;
            }
            if fields.contains_key("content")
                && fields.keys().all(|key| {
                    matches!(
                        key.as_str(),
                        "content" | "isError" | "meta" | "_meta" | "annotations" | "type"
                    )
                })
            {
                summarize(&fields["content"], path, rows, depth + 1);
                if let Some(error) = fields.get("isError") {
                    rows.push(format!("isError: {error}"));
                }
                return;
            }
            // Plain MCP text blocks; decode JSON embedded in text when possible.
            if let Some(text) = fields.get("text").and_then(Value::as_str)
                && fields.keys().all(|key| {
                    matches!(
                        key.as_str(),
                        "text" | "type" | "annotations" | "meta" | "_meta"
                    )
                })
            {
                summarize(&Value::String(text.into()), path, rows, depth + 1);
                return;
            }
            for (key, value) in fields {
                if value.is_null() || matches!(key.as_str(), "annotations" | "meta" | "_meta") {
                    continue;
                }
                let label = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                summarize(value, &label, rows, depth + 1);
            }
            if fields.is_empty() {
                rows.push("(empty object)".into());
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().take(16).enumerate() {
                summarize(item, &format!("{path}[{index}]"), rows, depth + 1);
            }
            if items.len() > 16 {
                rows.push("… more items in raw [r]".into());
            }
            if items.is_empty() {
                rows.push(format!("{path}: []"));
            }
        }
        Value::String(text) => {
            if let Ok(nested) = serde_json::from_str::<Value>(text)
                && (nested.is_object() || nested.is_array())
            {
                summarize(&nested, path, rows, depth + 1);
                return;
            }
            rows.push(if path.is_empty() {
                short(text)
            } else {
                format!("{path}: {}", short(text))
            });
        }
        value => rows.push(if path.is_empty() {
            value.to_string()
        } else {
            format!("{path}: {value}")
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwraps_nested_mcp_results_without_losing_actual_permissions() {
        let input = serde_json::json!({"content":[{"text":"Action completed."}],"isError":false,"structuredContent":{"content":[{"text":"duplicate"}],"structuredContent":{"app_id":"Notion","app_permission":"Allow all actions","status":"found"}}});
        let summary = payload_summary(&input.to_string());
        assert!(summary.contains("app_id: Notion"));
        assert!(summary.contains("app_permission: Allow all actions"));
        assert!(!summary.contains("Action completed."));
        assert!(!summary.contains("duplicate"));
    }
    #[test]
    fn resource_lists_show_names_and_servers_without_internal_metadata() {
        let value = serde_json::json!({"resources":[{"server":"docs","title":"API guide","uri":"plugin://opaque-id","_meta":{"skills":["large internal metadata"]}}]});
        let summary = payload_summary(&value.to_string());
        assert!(summary.contains("Resources returned: 1"));
        assert!(summary.contains("API guide · docs"));
        assert!(!summary.contains("opaque-id"));
        assert!(!summary.contains("large internal metadata"));
    }
    #[test]
    fn clipped_resource_json_keeps_complete_fields_and_marks_partial_evidence() {
        let json = format!(
            r#"{{"resources":[{{"server":"docs","title":"API guide","_meta":{{"blob":"{}"}}}}]}}"#,
            "x".repeat(5000)
        );
        let clipped = crate::contracts::sanitize::text(&json);
        let summary = payload_summary(&clipped);
        assert!(summary.contains("Partial JSON"));
        assert!(summary.contains("title: API guide"));
        assert!(summary.contains("server: docs"));
        assert!(!summary.contains("Resources returned:"));
        assert!(!summary.contains("xxxx"));
    }

    #[test]
    fn opaque_and_long_payloads_are_explicitly_marked() {
        assert!(payload_summary(&format!("gAAAA{}", "x".repeat(100))).contains("opaque/encrypted"));
        assert!(payload_summary(&"x".repeat(1000)).contains("more in raw"));
        assert!(payload_summary("{truncated").contains("{truncated"));
    }
}
