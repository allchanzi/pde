//! The spans of one trace, across every project of the org, as a tree.

use serde_json::Value;

use crate::context::org_base;
use crate::logs::{LogLine, field};
use crate::sentry::{ApiResult, Client, Org, decode};

/// One span of a trace with its depth in the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub id: String,
    pub parent: String,
    pub project: String,
    pub op: String,
    pub description: String,
    pub duration_ms: f64,
    pub start: f64,
    pub depth: usize,
}

/// Pages of 100 spans; a bigger trace is cut there.
const MAX_PAGES: usize = 10;

/// Every span of `trace` seen in `period`, parents before children, siblings by start, and
/// whether it was cut at `MAX_PAGES` pages (the first 1000 spans by start).
pub fn spans(
    c: &Client,
    host: &str,
    org: &Org,
    trace: &str,
    period: &str,
) -> ApiResult<(Vec<Span>, bool)> {
    let url = format!(
        "{}/api/0/organizations/{}/events/",
        org_base(org, host),
        org.slug
    );
    let mut rows: Vec<LogLine> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut params = vec![
            ("dataset", "spans".to_owned()),
            // -1: every project, since a trace crosses services.
            ("project", "-1".into()),
            ("query", format!("trace:{trace}")),
            ("statsPeriod", period.to_owned()),
            ("sort", "precise.start_ts".into()),
            ("per_page", "100".into()),
        ];
        for f in [
            "id",
            "parent_span",
            "project",
            "span.op",
            "span.description",
            "span.duration",
            "precise.start_ts",
        ] {
            params.push(("field", f.into()));
        }
        if let Some(cursor) = cursor.take() {
            params.push(("cursor", cursor));
        }
        let (body, next) = c.get(&url, &params)?;
        rows.extend(decode::<Vec<LogLine>>(body["data"].clone())?);
        match next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    // A cursor left over means pages remain.
    Ok((tree(rows.iter().map(span).collect()), cursor.is_some()))
}

/// The request span (the transaction's root, e.g. `http.server`) holding `span`, with its
/// project. Asked via `span` or its children, since Sentry may not keep `span` itself.
pub fn request_span(
    c: &Client,
    host: &str,
    org: &Org,
    span: &str,
    period: &str,
) -> ApiResult<Option<(String, String)>> {
    let url = format!(
        "{}/api/0/organizations/{}/events/",
        org_base(org, host),
        org.slug
    );
    let mut params = vec![
        ("dataset", "spans".to_owned()),
        ("project", "-1".into()),
        ("query", format!("(id:{span} OR parent_span:{span})")),
        ("statsPeriod", period.to_owned()),
        ("per_page", "1".into()),
    ];
    for f in ["id", "project", "transaction.span_id"] {
        params.push(("field", f.into()));
    }
    let (body, _) = c.get(&url, &params)?;
    let rows: Vec<LogLine> = decode(body["data"].clone())?;
    Ok(rows.first().and_then(|r| {
        let id = field(r, "transaction.span_id");
        (!id.is_empty()).then(|| (id, field(r, "project")))
    }))
}

fn span(row: &LogLine) -> Span {
    let number = |k: &str| row.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    Span {
        id: field(row, "id"),
        parent: field(row, "parent_span"),
        project: field(row, "project"),
        op: field(row, "span.op"),
        description: field(row, "span.description"),
        duration_ms: number("span.duration"),
        start: number("precise.start_ts"),
        depth: 0,
    }
}

/// Depth-first from the spans whose parent is not in the trace, children by start time.
fn tree(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by(|a, b| a.start.total_cmp(&b.start));
    let ids: std::collections::HashSet<String> = spans.iter().map(|s| s.id.clone()).collect();
    let mut out = Vec::with_capacity(spans.len());
    let mut stack: Vec<(String, usize)> = Vec::new();
    // Roots pushed in reverse so the earliest is visited first; same for children.
    for root in spans.iter().rev().filter(|s| !ids.contains(&s.parent)) {
        stack.push((root.id.clone(), 0));
    }
    let mut seen = std::collections::HashSet::new();
    while let Some((id, depth)) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(span) = spans.iter().find(|s| s.id == id) else {
            continue;
        };
        out.push(Span {
            depth,
            ..span.clone()
        });
        for child in spans.iter().rev().filter(|s| s.parent == id) {
            stack.push((child.id.clone(), depth + 1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str, parent: &str, start: f64) -> Span {
        Span {
            id: id.into(),
            parent: parent.into(),
            project: String::new(),
            op: String::new(),
            description: String::new(),
            duration_ms: 0.0,
            start,
            depth: 0,
        }
    }

    #[test]
    fn tree_orders_parents_first_and_children_by_start() {
        let out = tree(vec![
            s("c2", "root", 3.0),
            s("c1", "root", 2.0),
            s("root", "outside", 1.0),
            s("g", "c2", 4.0),
        ]);
        let got: Vec<(&str, usize)> = out.iter().map(|s| (s.id.as_str(), s.depth)).collect();
        assert_eq!(got, [("root", 0), ("c1", 1), ("c2", 1), ("g", 2)]);
    }
}
