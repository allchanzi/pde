//! `[2] Trace`: the spans of one log line's trace as a tree; `[3]` shows a span's attributes.

use serde_json::Value;

use crate::ui::tui::features::issues::fit;
use crate::ui::tui::shared::list::Cursor;
use sentry_core::trace::Span;

#[derive(Default)]
pub struct Trace {
    pub id: String,
    pub spans: Vec<Span>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
    pub seq: u64,
    /// All attributes of one span (span ID), loaded on Enter.
    pub item: Option<(String, Vec<(String, String)>)>,
    pub item_loading: bool,
}

impl Trace {
    pub fn new(id: String, seq: u64) -> Self {
        Self {
            id,
            seq,
            loading: true,
            ..Default::default()
        }
    }

    pub fn current(&self) -> Option<&Span> {
        self.spans.get(self.cursor.index)
    }

    pub fn row_text(&self, index: usize, width: usize) -> String {
        let Some(s) = self.spans.get(index) else {
            return String::new();
        };
        let head = format!(
            "{}{} {:>6} ",
            "  ".repeat(s.depth),
            s.op,
            duration(s.duration_ms)
        );
        format!(
            "{head}{}",
            fit(
                &s.description,
                width.saturating_sub(head.chars().count() + 2)
            )
        )
    }

    /// `[3]`: the span, then every attribute once loaded (Enter); JSON values are indented.
    pub fn detail_rows(&self) -> Vec<String> {
        let Some(s) = self.current() else {
            return vec![String::new()];
        };
        let mut rows = vec![
            s.description.clone(),
            format!("{} | {} | {}", s.op, s.project, duration(s.duration_ms)),
            String::new(),
        ];
        match &self.item {
            Some((id, attrs)) if *id == s.id => {
                let width = attrs.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
                // JSON values (the request) first, indented, then the plain ones.
                let mut plain = Vec::new();
                for (k, v) in attrs {
                    match serde_json::from_str::<Value>(v) {
                        Ok(json @ (Value::Object(_) | Value::Array(_))) => {
                            rows.push(format!("{k}:"));
                            let pretty = serde_json::to_string_pretty(&json).unwrap_or_default();
                            rows.extend(pretty.lines().map(|l| format!("  {l}")));
                            rows.push(String::new());
                        }
                        _ => plain.push(format!("{k:<width$} {v}")),
                    }
                }
                rows.extend(plain);
            }
            _ => rows.push(if self.item_loading {
                "Loading all attributes…".into()
            } else {
                "[Enter] in [2] loads all attributes (a request's body is in event.serialized_request)".into()
            }),
        }
        rows
    }
}

fn duration(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.1}s", ms / 1000.0)
    } else {
        format!("{ms:.0}ms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_indent_spans_and_detail_expands_json() {
        let span = Span {
            id: "s1".into(),
            parent: String::new(),
            project: "api".into(),
            op: "http.server".into(),
            description: "POST /register".into(),
            duration_ms: 1500.0,
            start: 0.0,
            depth: 1,
        };
        let mut trace = Trace {
            spans: vec![span],
            ..Default::default()
        };
        assert!(
            trace
                .row_text(0, 60)
                .starts_with("  http.server   1.5s POST /register")
        );
        assert!(trace.detail_rows().iter().any(|r| r.contains("[Enter]")));
        trace.item = Some((
            "s1".into(),
            vec![
                ("asgi.type".into(), "http".into()),
                (
                    "event.serialized_request".into(),
                    r#"{"data":{"a":1}}"#.into(),
                ),
            ],
        ));
        let rows = trace.detail_rows();
        assert_eq!(rows[3], "event.serialized_request:");
        assert!(rows.iter().any(|r| r.starts_with("asgi.type")));
        assert!(rows.iter().any(|r| r.trim() == "\"a\": 1"));
        // Attributes of another span are not shown for this one.
        trace.item = Some(("other".into(), vec![("x".into(), "y".into())]));
        assert!(!trace.detail_rows().iter().any(|r| r.starts_with("x ")));
    }
}
