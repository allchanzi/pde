//! `[2] Trace`: one request's trace. Its spans as a tree, each log line under the span it was
//! written in, lines without a span at the end; `[3]` shows the attributes of the row.

use serde_json::Value;

use crate::ui::tui::features::issues::fit;
use crate::ui::tui::shared::list::Cursor;
use sentry_core::logs::{FIELDS, LogLine, field};
use sentry_core::trace::Span;

/// A row of `[2]`: an index into `spans` or `logs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Span(usize),
    Log(usize),
}

#[derive(Default)]
pub struct Trace {
    pub id: String,
    pub spans: Vec<Span>,
    pub logs: Vec<LogLine>,
    pub rows: Vec<Row>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
    pub seq: u64,
    /// All attributes of one row (span ID or log item ID), loaded on Enter.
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

    /// Spans in tree order, each followed by its log lines (oldest first); orphan lines last.
    pub fn set(&mut self, spans: Vec<Span>, logs: Vec<LogLine>) {
        let mut placed = vec![false; logs.len()];
        let mut rows = Vec::with_capacity(spans.len() + logs.len());
        for (i, span) in spans.iter().enumerate() {
            rows.push(Row::Span(i));
            for (j, line) in logs.iter().enumerate() {
                if !placed[j] && field(line, "span_id") == span.id {
                    placed[j] = true;
                    rows.push(Row::Log(j));
                }
            }
        }
        rows.extend((0..logs.len()).filter(|j| !placed[*j]).map(Row::Log));
        self.spans = spans;
        self.logs = logs;
        self.rows = rows;
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn current(&self) -> Option<Row> {
        self.rows.get(self.cursor.index).copied()
    }

    pub fn span(&self, row: Row) -> Option<&Span> {
        match row {
            Row::Span(i) => self.spans.get(i),
            Row::Log(_) => None,
        }
    }

    pub fn log(&self, row: Row) -> Option<&LogLine> {
        match row {
            Row::Log(i) => self.logs.get(i),
            Row::Span(_) => None,
        }
    }

    /// The ID attributes are loaded by: span ID or log item ID.
    pub fn row_id(&self, row: Row) -> String {
        match (self.span(row), self.log(row)) {
            (Some(s), _) => s.id.clone(),
            (_, Some(l)) => field(l, "sentry.item_id"),
            _ => String::new(),
        }
    }

    /// Where `[2]` lands when opened from a log line: that line, else its span.
    pub fn position_of(&self, item_id: &str, span_id: &str) -> usize {
        let line = self.rows.iter().position(|r| {
            self.log(*r)
                .is_some_and(|l| field(l, "sentry.item_id") == item_id)
        });
        let span = || {
            self.rows
                .iter()
                .position(|r| self.span(*r).is_some_and(|s| s.id == span_id))
        };
        line.or_else(span).unwrap_or(0)
    }

    pub fn row_text(&self, index: usize, width: usize) -> String {
        let Some(row) = self.rows.get(index).copied() else {
            return String::new();
        };
        let (head, text) = match (self.span(row), self.log(row)) {
            (Some(s), _) => (
                format!(
                    "{}{} {:>6} ",
                    "  ".repeat(s.depth),
                    s.op,
                    duration(s.duration_ms)
                ),
                s.description.clone(),
            ),
            (_, Some(l)) => {
                // Under its span, one level deeper; orphan lines at the left edge.
                let depth = self.parent_depth(l).map_or(0, |d| d + 1);
                (
                    format!(
                        "{}log {:<5} ",
                        "  ".repeat(depth),
                        field(l, "severity").to_uppercase()
                    ),
                    field(l, "message").replace(['\n', '\r'], " "),
                )
            }
            _ => return String::new(),
        };
        format!(
            "{head}{}",
            fit(&text, width.saturating_sub(head.chars().count() + 2))
        )
    }

    fn parent_depth(&self, line: &LogLine) -> Option<usize> {
        let id = field(line, "span_id");
        self.spans.iter().find(|s| s.id == id).map(|s| s.depth)
    }

    /// `[3]`: the row, then every attribute once loaded (Enter); JSON values first, indented.
    pub fn detail_rows(&self) -> Vec<String> {
        let Some(row) = self.current() else {
            return vec![String::new()];
        };
        let mut rows = match (self.span(row), self.log(row)) {
            (Some(s), _) => vec![
                s.description.clone(),
                format!("{} | {} | {}", s.op, s.project, duration(s.duration_ms)),
            ],
            (_, Some(l)) => field(l, "message").lines().map(str::to_owned).collect(),
            _ => return vec![String::new()],
        };
        rows.push(String::new());
        match &self.item {
            Some((id, attrs)) if *id == self.row_id(row) => rows.extend(attribute_rows(attrs)),
            _ => {
                if let Some(l) = self.log(row) {
                    rows.extend(
                        FIELDS
                            .iter()
                            .chain(&["project"])
                            .filter(|f| **f != "message")
                            .map(|f| format!("{f:<15} {}", field(l, f))),
                    );
                    rows.push(String::new());
                }
                rows.push(if self.item_loading {
                    "Loading all attributes…".into()
                } else if self.span(row).is_some() {
                    "[Enter] in [2] loads all attributes (a request's body is in event.serialized_request)".into()
                } else {
                    "[Enter] in [2] loads all attributes".into()
                });
            }
        }
        rows
    }
}

/// JSON values (the request) first, pretty-printed and indented, then the plain ones aligned.
fn attribute_rows(attrs: &[(String, String)]) -> Vec<String> {
    let width = attrs.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    let mut rows = Vec::new();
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
    rows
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

    fn span(id: &str, depth: usize) -> Span {
        Span {
            id: id.into(),
            parent: String::new(),
            project: "api".into(),
            op: "http.server".into(),
            description: "POST /register".into(),
            duration_ms: 1500.0,
            start: 0.0,
            depth,
        }
    }

    fn log(item: &str, span: &str, message: &str) -> LogLine {
        serde_json::from_value(serde_json::json!({
            "sentry.item_id": item, "span_id": span, "severity": "info", "message": message
        }))
        .unwrap()
    }

    #[test]
    fn logs_sit_under_their_span_and_orphans_last() {
        let mut trace = Trace::default();
        trace.set(
            vec![span("s1", 0), span("s2", 1)],
            vec![log("l1", "", "boot"), log("l2", "s2", "inside")],
        );
        assert_eq!(
            trace.rows,
            [Row::Span(0), Row::Span(1), Row::Log(1), Row::Log(0)]
        );
        assert!(
            trace
                .row_text(0, 60)
                .starts_with("http.server   1.5s POST /register")
        );
        assert!(trace.row_text(2, 60).starts_with("    log INFO  inside"));
        assert!(trace.row_text(3, 60).starts_with("log INFO  boot"));
        assert_eq!(trace.position_of("l2", ""), 2);
        assert_eq!(trace.position_of("none", "s2"), 1);
    }

    #[test]
    fn detail_expands_json_first_and_only_for_its_row() {
        let mut trace = Trace::default();
        trace.set(vec![span("s1", 0)], vec![log("l1", "", "a\nb")]);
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
        assert!(rows.iter().any(|r| r.trim() == "\"a\": 1"));
        assert!(rows.iter().any(|r| r.starts_with("asgi.type")));
        // On the log row the span's attributes are not shown; its message is.
        trace.cursor.index = 1;
        let rows = trace.detail_rows();
        assert_eq!(&rows[..2], ["a", "b"]);
        assert!(!rows.iter().any(|r| r.starts_with("asgi.type")));
    }
}
