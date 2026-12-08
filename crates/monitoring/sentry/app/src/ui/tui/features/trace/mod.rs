//! `[3]` tabs of a log line: `Log line | Span | Trace`. Span is the request span of the line
//! (the transaction's root, which holds the request); Trace is the whole trace as a tree,
//! each log line under its span, lines without a span at the end.

use ratatui::style::{Modifier, Style};
use ratatui::text::Span as Text;

use crate::ui::tui::shared::styled::{self, Styled};
use crate::ui::tui::shared::theme;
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

/// A line of the Trace tab: its colored text with what `y` copies, and the tree row it shows.
pub struct Line {
    pub styled: Styled,
    pub row: Option<Row>,
}

impl Line {
    pub fn text(&self) -> String {
        self.styled.text()
    }
}

/// A row of the Trace tab opened with Enter: its attributes are listed under it.
pub struct TraceOpen {
    pub row: Row,
    pub id: String,
    /// `None` while they load.
    pub attrs: Option<Result<Attrs, String>>,
}

/// Description and message text kept on a tree row.
const ROW_TEXT: usize = 160;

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

    /// Depth of a row in the tree: a span's own, a log line one below its span, orphans 0.
    fn depth(&self, row: Row) -> usize {
        match row {
            Row::Span(i) => self.spans[i].depth,
            Row::Log(j) => {
                let id = field(&self.logs[j], "span_id");
                self.spans
                    .iter()
                    .find(|s| s.id == id)
                    .map_or(0, |s| s.depth + 1)
            }
        }
    }

    /// Tree guides of every row: `│  ` where an ancestor has later siblings, then `├─ ` or
    /// `└─ ` before the row itself; roots have none.
    fn guides(&self) -> Vec<String> {
        let depths: Vec<usize> = self.rows.iter().map(|r| self.depth(*r)).collect();
        // A row is the last of its siblings when the next row at its depth or above is above.
        let last: Vec<bool> = (0..depths.len())
            .map(|k| {
                depths[k + 1..]
                    .iter()
                    .find(|d| **d <= depths[k])
                    .is_none_or(|d| *d < depths[k])
            })
            .collect();
        let mut open: Vec<bool> = Vec::new();
        depths
            .iter()
            .zip(&last)
            .map(|(&d, &is_last)| {
                open.truncate(d);
                let mut guide: String = (1..d)
                    .map(|l| {
                        if open.get(l) == Some(&true) {
                            "│  "
                        } else {
                            "   "
                        }
                    })
                    .collect();
                if d > 0 {
                    guide.push_str(if is_last { "└─ " } else { "├─ " });
                }
                open.resize(d + 1, false);
                open[d] = !is_last;
                guide
            })
            .collect()
    }

    /// One tree row: guide, then a span's op, duration and description, or a log line's
    /// severity and message, each in its color.
    fn row_spans(&self, row: Row, guide: &str) -> Vec<Text<'static>> {
        let mut out = vec![Text::styled(guide.to_owned(), theme::muted())];
        match row {
            Row::Span(i) => {
                let s = &self.spans[i];
                out.push(Text::styled(format!("{} ", s.op), op_style(&s.op)));
                out.push(Text::styled(
                    format!("{} ", duration(s.duration_ms)),
                    duration_style(s.duration_ms),
                ));
                out.push(Text::styled(
                    clip(&s.description),
                    Style::new().fg(theme::TEXT),
                ));
            }
            Row::Log(j) => {
                let l = &self.logs[j];
                let severity = field(l, "severity");
                out.push(Text::styled(
                    format!("{} ", severity_label(&severity)),
                    severity_style(&severity),
                ));
                out.push(Text::styled(
                    clip(&field(l, "message").replace(['\n', '\r'], " ")),
                    Style::new().fg(theme::TEXT),
                ));
            }
        }
        out
    }

    /// The summary above the tree, and what to do when it is empty.
    fn head(&self, period: &str) -> Vec<Styled> {
        let count = |n: usize, cut: bool, what: &str| {
            if cut {
                format!("{n}+ {what} (first {n})")
            } else {
                format!("{n} {what}")
            }
        };
        let mut out = vec![
            Styled::new(vec![
                Text::styled("trace ", theme::muted()),
                Text::styled(self.id.clone(), styled::title()),
                Text::styled(
                    format!(
                        "  {} · {}",
                        count(self.spans.len(), self.cut_spans, "spans"),
                        count(self.logs.len(), self.cut_logs, "logs")
                    ),
                    theme::muted(),
                ),
            ])
            .yank(self.id.clone()),
            Styled::blank(),
        ];
        if let Some(error) = &self.error {
            out.push(Styled::plain(error.clone(), theme::error()));
        } else if self.loading {
            out.push(Styled::plain("Loading spans and logs…", theme::muted()));
        } else if self.rows.is_empty() {
            for text in [
                format!("Nothing of this trace in last {period}."),
                "New lines take about a minute to index: [r]efresh,".into(),
                "or search a longer period: [F].".into(),
            ] {
                out.push(Styled::plain(text, theme::muted()));
            }
        }
        out
    }

    /// The Trace tab: the summary, then the tree with `▶` on row `mark` and the opened
    /// row's attributes under it, indented past its guide.
    pub fn tab_lines(&self, period: &str, mark: usize, open: Option<&TraceOpen>) -> Vec<Line> {
        let mut out: Vec<Line> = self
            .head(period)
            .into_iter()
            .map(|styled| Line { styled, row: None })
            .collect();
        for ((k, row), guide) in self.rows.iter().enumerate().zip(self.guides()) {
            let marker = if k == mark {
                Text::styled("▶ ", theme::warn().add_modifier(Modifier::BOLD))
            } else {
                Text::raw("  ")
            };
            let mut spans = vec![marker];
            spans.extend(self.row_spans(*row, &guide));
            out.push(Line {
                styled: Styled::new(spans).yank(self.row_yank(*row)),
                row: Some(*row),
            });
            let Some(open) = open.filter(|o| o.row == *row) else {
                continue;
            };
            let pad = " ".repeat(guide.chars().count() + 4);
            let lines = match &open.attrs {
                None => vec![Styled::plain("Loading…", theme::muted())],
                Some(Err(e)) => vec![Styled::plain(e.clone(), theme::error())],
                Some(Ok(attrs)) => styled::attributes(attrs),
            };
            out.extend(lines.into_iter().map(|mut s| {
                s.line.spans.insert(0, Text::raw(pad.clone()));
                Line {
                    styled: s,
                    row: None,
                }
            }));
            out.push(Line {
                styled: Styled::blank(),
                row: None,
            });
        }
        out
    }

    /// What `y` copies on a tree row: a span's description, a log line's message.
    fn row_yank(&self, row: Row) -> String {
        match row {
            Row::Span(i) => self.spans[i].description.clone(),
            Row::Log(j) => field(&self.logs[j], "message"),
        }
    }
}

/// The Span tab: the span's name and summary, then the request and other attributes.
pub fn span_lines(span: &SpanItem) -> Vec<Styled> {
    let note = |text: String| Styled::plain(text, theme::muted());
    let attrs = match &span.attrs {
        None => return vec![note("Loading the span…".into())],
        Some(Err(e)) => return vec![Styled::plain(format!("Span: {e}"), theme::error())],
        Some(Ok(None)) => {
            return vec![
                note(format!(
                    "Sentry has no span of this request (log line's span {}).",
                    span.id
                )),
                Styled::blank(),
                note(
                    "Only some requests keep their spans (sampling); this one kept just its logs."
                        .into(),
                ),
            ];
        }
        Some(Ok(Some(attrs))) => attrs,
    };
    let get = |k: &str| attr(attrs, k);
    let description = get("span.description");
    let mut out = vec![Styled::plain(description.clone(), styled::title()).yank(description)];
    let op = get("span.op");
    let ms = get("span.duration").parse::<f64>().unwrap_or(0.0);
    let mut summary = vec![
        Text::styled(op.clone(), op_style(&op)),
        Text::styled(" · ", theme::muted()),
        Text::styled(duration(ms), duration_style(ms)),
    ];
    let status = get("span.status_code");
    if !status.is_empty() {
        let style = match status.chars().next() {
            Some('5') => theme::error(),
            Some('4') => theme::warn(),
            _ => Style::new().fg(theme::GREEN),
        };
        summary.push(Text::styled(" · ", theme::muted()));
        summary.push(Text::styled(status, style));
    }
    out.push(Styled::new(summary));
    let request = get("transaction.span_id");
    out.push(Styled::plain(
        if request != span.id && !request.is_empty() {
            format!(
                "request span {request} · log line written in span {} inside it",
                span.id
            )
        } else {
            format!("request span {request}")
        },
        theme::muted(),
    ));
    out.push(Styled::blank());
    out.extend(styled::attributes(attrs));
    out
}

fn clip(text: &str) -> String {
    if text.chars().count() <= ROW_TEXT {
        text.to_owned()
    } else {
        text.chars().take(ROW_TEXT - 1).chain(['…']).collect()
    }
}

/// Server requests stand out, outgoing calls and queries in their own color, the rest muted.
fn op_style(op: &str) -> Style {
    match op {
        "http.server" | "navigation" | "pageload" => {
            Style::new().fg(theme::BLUE).add_modifier(Modifier::BOLD)
        }
        _ if op.starts_with("http") => Style::new().fg(theme::CYAN),
        _ if op.starts_with("db") || op.starts_with("cache") => Style::new().fg(theme::YELLOW),
        _ => theme::muted(),
    }
}

/// Slow steps in yellow, very slow in red.
fn duration_style(ms: f64) -> Style {
    if ms >= 1000.0 {
        theme::error()
    } else if ms >= 300.0 {
        theme::warn()
    } else {
        theme::muted()
    }
}

fn severity_label(severity: &str) -> String {
    match severity {
        "warning" => "WARN".into(),
        "" => "LOG".into(),
        other => other.to_uppercase(),
    }
}

fn severity_style(severity: &str) -> Style {
    match severity {
        "error" | "fatal" => theme::error(),
        "warning" | "warn" => theme::warn(),
        "info" => Style::new().fg(theme::GREEN),
        _ => theme::muted(),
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

    /// Rows above the tree in the Trace tab: the summary and a blank line.
    const TRACE_HEAD: usize = 2;

    fn span(id: &str, parent: &str, depth: usize) -> Span {
        Span {
            id: id.into(),
            parent: parent.into(),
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

    fn texts(trace: &Trace, mark: usize, open: Option<&TraceOpen>) -> Vec<String> {
        trace
            .tab_lines("24h", mark, open)
            .iter()
            .map(Line::text)
            .collect()
    }

    #[test]
    fn tabs_wrap_both_ways() {
        assert_eq!(LogTab::Line.step(false), LogTab::Span);
        assert_eq!(LogTab::Trace.step(false), LogTab::Line);
        assert_eq!(LogTab::Line.step(true), LogTab::Trace);
    }

    #[test]
    fn tree_has_guides_and_logs_sit_under_their_span() {
        let mut trace = Trace::default();
        trace.set(
            vec![span("s1", "", 0), span("s2", "s1", 1), span("s3", "s1", 1)],
            vec![log("l1", "", "boot"), log("l2", "s2", "inside")],
        );
        assert_eq!(
            trace.rows,
            [
                Row::Span(0),
                Row::Span(1),
                Row::Log(1),
                Row::Span(2),
                Row::Log(0)
            ]
        );
        let lines = texts(&trace, 2, None);
        assert_eq!(
            &lines[TRACE_HEAD..],
            [
                "  http.server 1.5s POST /register",
                "  ├─ http.server 1.5s POST /register",
                "▶ │  └─ INFO inside",
                "  └─ http.server 1.5s POST /register",
                "  INFO boot",
            ]
        );
        assert_eq!(trace.position_of("l2", ""), 2);
        assert_eq!(trace.position_of("none", "s3"), 3);
    }

    #[test]
    fn opened_row_lists_attributes_and_rows_copy_their_text() {
        let mut trace = Trace::default();
        trace.set(vec![span("s1", "", 0)], vec![log("l1", "s1", "inside")]);
        let open = TraceOpen {
            row: Row::Span(0),
            id: "s1".into(),
            attrs: Some(Ok(vec![("k".into(), "v".into())])),
        };
        let lines = trace.tab_lines("24h", 1, Some(&open));
        assert_eq!(lines[TRACE_HEAD].row, Some(Row::Span(0)));
        assert_eq!(
            lines[TRACE_HEAD].styled.yank.as_deref(),
            Some("POST /register")
        );
        assert_eq!(lines[TRACE_HEAD + 1].text(), "    k  v");
        assert_eq!(lines[TRACE_HEAD + 1].styled.yank.as_deref(), Some("v"));
        let log_line = lines.iter().find(|l| l.row == Some(Row::Log(0))).unwrap();
        assert_eq!(log_line.text(), "▶ └─ INFO inside");
        assert_eq!(log_line.styled.yank.as_deref(), Some("inside"));
    }

    #[test]
    fn summary_says_when_cut_or_empty() {
        let mut trace = Trace::default();
        trace.set(vec![span("s1", "", 0)], Vec::new());
        trace.cut_spans = true;
        assert!(texts(&trace, 0, None)[0].contains("1+ spans (first 1) · 0 logs"));
        let empty = Trace::default();
        assert!(
            texts(&empty, 0, None)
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
                    r#"{"method":"POST","url":"http://api/register","data":{"a":1}}"#.into(),
                ),
                ("span.description".into(), "POST /register".into()),
                ("span.op".into(), "http.server".into()),
                ("span.status_code".into(), "201".into()),
            ]))),
        };
        let rows: Vec<String> = span_lines(&item).iter().map(Styled::text).collect();
        assert_eq!(rows[0], "POST /register");
        assert_eq!(rows[1], "http.server · 0ms · 201");
        assert_eq!(
            rows[2],
            "request span s1 · log line written in span inner inside it"
        );
        assert_eq!(rows[4], "── Request ──────────");
        assert_eq!(rows[5], "POST http://api/register");
        assert!(rows.contains(&"  a: 1".to_owned()));
        assert!(rows.iter().any(|r| r.starts_with("asgi.type")));
    }
}
