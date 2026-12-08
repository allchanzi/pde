//! `[3]` tabs of a log line: `Log line | Span | Trace`. Span is the span the line was written
//! in (a server span holds the request); Trace is the whole trace as a tree, each log line
//! under its span, lines without a span at the end.

use serde_json::Value;

use crate::ui::tui::features::issues::fit;
use sentry_core::logs::{LogLine, field};
use sentry_core::trace::Span;

/// The tab `[3]` shows for the log line under the cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogTab {
    #[default]
    Line,
    Span,
    Trace,
}

impl LogTab {
    pub const ALL: [LogTab; 3] = [LogTab::Line, LogTab::Span, LogTab::Trace];

    pub fn label(self) -> &'static str {
        match self {
            LogTab::Line => "Log line",
            LogTab::Span => "Span",
            LogTab::Trace => "Trace",
        }
    }

    /// The next tab, or the previous one with `back`, wrapping around.
    pub fn step(self, back: bool) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if back { (i + n - 1) % n } else { (i + 1) % n }]
    }
}

/// A row of the Trace tab: an index into `spans` or `logs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Span(usize),
    Log(usize),
}

/// The request span of a log line (kept by the line's span ID): the root span of the line's
/// transaction, e.g. `http.server`, which holds the request.
pub struct SpanItem {
    pub id: String,
    /// `None` while it loads; `Ok(None)` when Sentry kept no span of that request.
    pub attrs: Option<Result<Option<Attrs>, String>>,
}

/// Attributes of one trace item, by name, values as text.
pub type Attrs = Vec<(String, String)>;

/// Value of one attribute, empty when missing.
pub fn attr(attrs: &[(String, String)], key: &str) -> String {
    attrs
        .iter()
        .find(|(n, _)| n == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// One loaded trace (trace ID); `rows` is empty until it arrives.
#[derive(Default)]
pub struct Trace {
    pub id: String,
    pub spans: Vec<Span>,
    pub logs: Vec<LogLine>,
    pub rows: Vec<Row>,
    pub loading: bool,
    pub error: Option<String>,
    pub seq: u64,
    /// Sentry had more spans / log lines than were read.
    pub cut_spans: bool,
    pub cut_logs: bool,
}

/// A line of the Span or Trace tab: its text, the tree row it shows, and what `y` copies.
#[derive(Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub row: Option<Row>,
    pub yank: Option<String>,
}

impl Line {
    fn text(text: String) -> Self {
        Self {
            text,
            row: None,
            yank: None,
        }
    }
}

/// Rows above the tree in the Trace tab.
pub const TRACE_HEAD: usize = 2;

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

    /// The row of a log line (item ID), else of its span; 0 when neither is in the trace.
    pub fn position_of(&self, item_id: &str, span_id: &str) -> usize {
        let line = self.rows.iter().position(|r| match r {
            Row::Log(j) => field(&self.logs[*j], "sentry.item_id") == item_id,
            Row::Span(_) => false,
        });
        let span = || {
            self.rows.iter().position(|r| match r {
                Row::Span(i) => self.spans[*i].id == span_id,
                Row::Log(_) => false,
            })
        };
        line.or_else(span).unwrap_or(0)
    }

    pub fn row_text(&self, row: Row, width: usize) -> String {
        let (head, text) = match row {
            Row::Span(i) => {
                let s = &self.spans[i];
                (
                    format!(
                        "{}{} {:>6} ",
                        "  ".repeat(s.depth),
                        s.op,
                        duration(s.duration_ms)
                    ),
                    s.description.clone(),
                )
            }
            Row::Log(j) => {
                let l = &self.logs[j];
                // Under its span, one level deeper; orphan lines at the left edge.
                let id = field(l, "span_id");
                let depth = self
                    .spans
                    .iter()
                    .find(|s| s.id == id)
                    .map_or(0, |s| s.depth + 1);
                (
                    format!(
                        "{}log {:<5} ",
                        "  ".repeat(depth),
                        field(l, "severity").to_uppercase()
                    ),
                    field(l, "message").replace(['\n', '\r'], " "),
                )
            }
        };
        format!(
            "{head}{}",
            fit(&text, width.saturating_sub(head.chars().count() + 2))
        )
    }

    /// The Trace tab: `TRACE_HEAD` rows of summary, then the tree.
    pub fn tab_rows(&self, period: &str, width: usize) -> Vec<String> {
        let count = |n: usize, cut: bool, what: &str| {
            if cut {
                format!("{n}+ {what} (first {n})")
            } else {
                format!("{n} {what}")
            }
        };
        let mut rows = vec![
            format!(
                "trace {} - {}, {}",
                self.id,
                count(self.spans.len(), self.cut_spans, "spans"),
                count(self.logs.len(), self.cut_logs, "logs")
            ),
            String::new(),
        ];
        if let Some(error) = &self.error {
            rows.push(error.clone());
        } else if self.loading {
            rows.push("Loading spans and logs…".into());
        } else if self.rows.is_empty() {
            rows.push(format!("Nothing of this trace in last {period}."));
            rows.push("New lines take about a minute to index: [r]efresh,".into());
            rows.push("or search a longer period: [F].".into());
        }
        rows.extend(self.rows.iter().map(|r| self.row_text(*r, width)));
        rows
    }

    /// What `y` copies on a tree row: a span's description, a log line's message.
    fn row_yank(&self, row: Row) -> String {
        match row {
            Row::Span(i) => self.spans[i].description.clone(),
            Row::Log(j) => field(&self.logs[j], "message"),
        }
    }
}

/// A row of the Trace tab opened with Enter: its attributes are listed under it.
pub struct TraceOpen {
    pub row: Row,
    pub id: String,
    /// `None` while they load.
    pub attrs: Option<Result<Attrs, String>>,
}

impl Trace {
    /// The Trace tab, each line with the tree row it shows: the summary, then the tree with
    /// `▶` on row `mark` and the opened row's attributes under it.
    pub fn tab_lines(
        &self,
        period: &str,
        width: usize,
        mark: usize,
        open: Option<&TraceOpen>,
    ) -> Vec<Line> {
        let head = self.tab_rows(period, width);
        let head_len = if self.rows.is_empty() {
            head.len()
        } else {
            TRACE_HEAD
        };
        let mut out: Vec<Line> = head.into_iter().take(head_len).map(Line::text).collect();
        for (k, row) in self.rows.iter().enumerate() {
            let mark = if k == mark { "▶ " } else { "  " };
            out.push(Line {
                text: format!("{mark}{}", self.row_text(*row, width)),
                row: Some(*row),
                yank: Some(self.row_yank(*row)),
            });
            let Some(open) = open.filter(|o| o.row == *row) else {
                continue;
            };
            let lines = match &open.attrs {
                None => vec![("Loading…".to_owned(), None)],
                Some(Err(e)) => vec![(e.clone(), None)],
                Some(Ok(attrs)) => attribute_lines(attrs),
            };
            out.extend(lines.into_iter().map(|(text, yank)| Line {
                text: format!("      {text}"),
                row: None,
                yank,
            }));
            out.push(Line::text(String::new()));
        }
        out
    }
}

/// The Span tab: the span's name, then its attributes (JSON first), with what `y` copies.
pub fn span_lines(span: &SpanItem) -> Vec<(String, Option<String>)> {
    let plain = |rows: Vec<String>| rows.into_iter().map(|r| (r, None)).collect();
    let attrs = match &span.attrs {
        None => return plain(vec!["Loading the span…".into()]),
        Some(Err(e)) => return plain(vec![format!("Span: {e}")]),
        Some(Ok(None)) => {
            return plain(vec![
                format!(
                    "Sentry has no span of this request (log line's span {}).",
                    span.id
                ),
                String::new(),
                "Only some requests keep their spans (sampling); this one kept just its logs."
                    .into(),
            ]);
        }
        Some(Ok(Some(attrs))) => attrs,
    };
    let get = |k: &str| attr(attrs, k);
    let mut rows = vec![
        get("span.description"),
        format!(
            "{} | request span {}",
            get("span.op"),
            get("transaction.span_id")
        ),
    ];
    if get("transaction.span_id") != span.id {
        rows.push(format!(
            "the log line was written in span {} inside it",
            span.id
        ));
    }
    rows.push(String::new());
    let mut lines: Vec<(String, Option<String>)> = rows
        .into_iter()
        .map(|r| {
            let yank = (!r.is_empty()).then(|| r.clone());
            (r, yank)
        })
        .collect();
    lines.extend(attribute_lines(attrs));
    lines
}

/// JSON values (the request) first, pretty-printed and indented, then the plain ones aligned.
/// Each line carries what `y` copies there: a plain value, or the whole JSON of its block.
pub fn attribute_lines(attrs: &[(String, String)]) -> Vec<(String, Option<String>)> {
    let width = attrs.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    let mut rows = Vec::new();
    let mut plain = Vec::new();
    for (k, v) in attrs {
        match serde_json::from_str::<Value>(v) {
            Ok(json @ (Value::Object(_) | Value::Array(_))) => {
                let pretty = serde_json::to_string_pretty(&json).unwrap_or_default();
                rows.push((format!("{k}:"), Some(pretty.clone())));
                rows.extend(
                    pretty
                        .lines()
                        .map(|l| (format!("  {l}"), Some(pretty.clone()))),
                );
                rows.push((String::new(), None));
            }
            _ => plain.push((format!("{k:<width$} {v}"), Some(v.clone()))),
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
    fn tabs_wrap_both_ways() {
        assert_eq!(LogTab::Line.step(false), LogTab::Span);
        assert_eq!(LogTab::Trace.step(false), LogTab::Line);
        assert_eq!(LogTab::Line.step(true), LogTab::Trace);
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
        let rows = trace.tab_rows("24h", 60);
        assert_eq!(rows.len(), TRACE_HEAD + 4);
        assert!(rows[TRACE_HEAD].starts_with("http.server   1.5s POST /register"));
        assert!(rows[TRACE_HEAD + 2].starts_with("    log INFO  inside"));
        assert!(rows[TRACE_HEAD + 3].starts_with("log INFO  boot"));
        assert_eq!(trace.position_of("l2", ""), 2);
        assert_eq!(trace.position_of("none", "s2"), 1);
    }

    #[test]
    fn tab_lines_mark_the_line_and_list_the_opened_row() {
        let mut trace = Trace::default();
        trace.set(vec![span("s1", 0)], vec![log("l1", "s1", "inside")]);
        let open = TraceOpen {
            row: Row::Span(0),
            id: "s1".into(),
            attrs: Some(Ok(vec![("k".into(), "v".into())])),
        };
        let lines = trace.tab_lines("24h", 60, 1, Some(&open));
        assert_eq!(lines[TRACE_HEAD].row, Some(Row::Span(0)));
        assert!(lines[TRACE_HEAD].text.starts_with("  http.server"));
        assert_eq!(lines[TRACE_HEAD].yank.as_deref(), Some("POST /register"));
        assert_eq!(lines[TRACE_HEAD + 1].text, "      k v");
        assert_eq!(lines[TRACE_HEAD + 1].yank.as_deref(), Some("v"));
        let log_line = lines.iter().find(|l| l.row == Some(Row::Log(0))).unwrap();
        assert!(log_line.text.starts_with("▶   log INFO  inside"));
        assert_eq!(log_line.yank.as_deref(), Some("inside"));
        // A cut trace says so in its summary.
        trace.cut_spans = true;
        assert!(trace.tab_rows("24h", 60)[0].contains("1+ spans (first 1), 1 logs"));
        // An empty trace says what to do next.
        let empty = Trace::default();
        assert!(
            empty
                .tab_rows("24h", 60)
                .iter()
                .any(|r| r.contains("[r]efresh"))
        );
    }

    #[test]
    fn span_tab_puts_the_request_first() {
        let item = SpanItem {
            id: "inner".into(),
            attrs: Some(Ok(Some(vec![
                ("transaction.span_id".into(), "s1".into()),
                ("asgi.type".into(), "http".into()),
                (
                    "event.serialized_request".into(),
                    r#"{"data":{"a":1}}"#.into(),
                ),
                ("span.description".into(), "POST /register".into()),
            ]))),
        };
        let lines = span_lines(&item);
        let json = lines
            .iter()
            .find(|l| l.0 == "event.serialized_request:")
            .unwrap();
        assert!(json.1.as_deref().unwrap().contains("\"a\": 1"));
        let rows: Vec<String> = lines.into_iter().map(|l| l.0).collect();
        assert_eq!(rows[0], "POST /register");
        assert_eq!(rows[2], "the log line was written in span inner inside it");
        assert_eq!(rows[4], "event.serialized_request:");
        assert!(rows.iter().any(|r| r.trim() == "\"a\": 1"));
        assert!(rows.iter().any(|r| r.starts_with("asgi.type")));
    }
}
