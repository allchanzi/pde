//! Colored text of `[3]` for log lines, spans and traces: attributes as key / value, JSON
//! values (the request) as an indented tree with keys, strings, numbers, booleans and null
//! told apart by color. Each line also carries what `y` copies on it.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::theme;

/// A colored line of `[3]` and what `y` copies on it.
pub struct Styled {
    pub line: Line<'static>,
    pub yank: Option<String>,
}

impl Styled {
    pub fn new(spans: Vec<Span<'static>>) -> Self {
        Self {
            line: Line::from(spans),
            yank: None,
        }
    }

    pub fn plain(text: impl Into<String>, style: Style) -> Self {
        Self::new(vec![Span::styled(text.into(), style)])
    }

    pub fn blank() -> Self {
        Self::new(Vec::new())
    }

    pub fn yank(mut self, yank: impl Into<String>) -> Self {
        self.yank = Some(yank.into());
        self
    }

    /// The text of the line without colors, for search and tests.
    pub fn text(&self) -> String {
        text(&self.line)
    }
}

pub fn text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

pub fn key() -> Style {
    Style::new().fg(theme::BLUE)
}

pub fn title() -> Style {
    theme::bold()
}

/// `── Request ─────`: a section title.
pub fn section(name: &str) -> Styled {
    Styled::new(vec![
        Span::styled("── ", theme::muted()),
        Span::styled(name.to_owned(), title().fg(theme::CYAN)),
        Span::styled(" ──────────", theme::muted()),
    ])
}

/// Color of a plain attribute value by what it looks like.
pub fn value_style(value: &str) -> Style {
    match value {
        "" | "None" | "null" => theme::muted(),
        "true" | "false" | "True" | "False" => Style::new().fg(theme::PINK),
        _ if value.parse::<f64>().is_ok() => Style::new().fg(theme::YELLOW),
        _ => Style::new().fg(theme::TEXT),
    }
}

/// The value a JSON attribute holds, if it is an object or a list.
pub fn json(value: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(value) {
        Ok(v @ (Value::Object(_) | Value::Array(_))) => Some(v),
        _ => None,
    }
}

/// Attributes: plain ones as an aligned `key value` list first, then each JSON one as its
/// own section; `serialized_request` as `Request` with its method and URL on top.
pub fn attributes(attrs: &[(String, String)]) -> Vec<Styled> {
    let (json_attrs, plain): (Vec<_>, Vec<_>) = attrs.iter().partition(|(_, v)| json(v).is_some());
    let mut out = Vec::new();
    for (k, v) in &json_attrs {
        let value = json(v).expect("partitioned");
        let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
        let start = out.len();
        if k.ends_with("serialized_request") {
            out.extend(request(&value));
        } else {
            out.push(section(k));
            out.extend(tree(&value, 0));
        }
        // Anywhere in a JSON section, y copies the whole value.
        for line in &mut out[start..] {
            line.yank.get_or_insert_with(|| pretty.clone());
        }
        out.push(Styled::blank());
    }
    if !plain.is_empty() {
        if !json_attrs.is_empty() {
            out.push(section("Attributes"));
        }
        out.extend(plain_attributes(&plain));
    }
    out
}

fn plain_attributes(attrs: &[&(String, String)]) -> Vec<Styled> {
    let width = attrs
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    attrs
        .iter()
        .map(|(k, v)| {
            Styled::new(vec![
                Span::styled(format!("{k:<width$}  "), key()),
                Span::styled(v.replace(['\n', '\r'], " "), value_style(v)),
            ])
            .yank(v.clone())
        })
        .collect()
}

/// `Request`: `METHOD url` on top, then the other parts (data, headers, env, …) as trees;
/// headers as `Name: value` lines.
fn request(value: &Value) -> Vec<Styled> {
    let mut out = vec![section("Request")];
    let get = |k: &str| value.get(k).and_then(Value::as_str).unwrap_or_default();
    if !get("url").is_empty() {
        out.push(Styled::new(vec![
            Span::styled(
                format!("{} ", get("method")),
                Style::new().fg(theme::BLUE).add_modifier(Modifier::BOLD),
            ),
            Span::styled(get("url").to_owned(), Style::new().fg(theme::TEXT)),
        ]));
        let query = get("query_string");
        if !query.is_empty() {
            out.push(Styled::new(vec![
                Span::styled("?", theme::muted()),
                Span::styled(query.to_owned(), Style::new().fg(theme::TEXT)),
            ]));
        }
    }
    let Some(parts) = value.as_object() else {
        out.extend(tree(value, 0));
        return out;
    };
    for (k, v) in parts {
        if matches!(k.as_str(), "url" | "method" | "query_string") {
            continue;
        }
        out.push(Styled::blank());
        out.push(Styled::plain(k.clone(), key().add_modifier(Modifier::BOLD)));
        match (k.as_str(), v) {
            ("headers", Value::Array(pairs)) => out.extend(headers(pairs)),
            (_, Value::Object(o)) if o.is_empty() => {
                out.push(Styled::plain("  {}", theme::muted()))
            }
            (_, Value::Object(_) | Value::Array(_)) => out.extend(tree(v, 1)),
            _ => out.push(Styled::new(indent(1, scalar(v)))),
        }
    }
    out
}

/// `[["Accept", "*/*"], …]` as `Accept: */*` lines, names aligned.
fn headers(pairs: &[Value]) -> Vec<Styled> {
    let pair = |p: &Value| match p.as_array().map(Vec::as_slice) {
        Some([Value::String(k), Value::String(v)]) => Some((k.clone(), v.clone())),
        _ => None,
    };
    let Some(pairs) = pairs.iter().map(pair).collect::<Option<Vec<_>>>() else {
        return tree(&Value::Array(pairs.to_vec()), 1);
    };
    // Names with their colon, aligned.
    let width = 1 + pairs
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    pairs
        .into_iter()
        .map(|(k, v)| {
            Styled::new(vec![
                Span::raw("  "),
                Span::styled(format!("{:<width$}  ", format!("{k}:")), key()),
                Span::styled(v.clone(), Style::new().fg(theme::GREEN)),
            ])
            .yank(v)
        })
        .collect()
}

/// Width of a compact list or object kept on one line.
const INLINE: usize = 72;

/// A JSON object or list as indented lines: `key: value`, nested values one level deeper,
/// short lists and objects on one line.
pub fn tree(value: &Value, depth: usize) -> Vec<Styled> {
    match value {
        Value::Object(map) => map
            .iter()
            .flat_map(|(k, v)| entry(Some(k), v, depth))
            .collect(),
        Value::Array(items) => items.iter().flat_map(|v| entry(None, v, depth)).collect(),
        scalar_value => vec![Styled::new(indent(depth, scalar(scalar_value)))],
    }
}

/// One `key: value` (or `- value` in a list) line, with nested values under it.
fn entry(name: Option<&str>, value: &Value, depth: usize) -> Vec<Styled> {
    let mut head = match name {
        Some(k) => vec![
            Span::styled(k.to_owned(), key()),
            Span::styled(": ", theme::muted()),
        ],
        None => vec![Span::styled("- ", theme::muted())],
    };
    let nested = matches!(value, Value::Object(m) if !m.is_empty())
        || matches!(value, Value::Array(a) if !a.is_empty());
    let inline = compact(value);
    if !nested
        || inline
            .iter()
            .map(|s| s.content.chars().count())
            .sum::<usize>()
            <= INLINE
    {
        head.extend(inline);
        return vec![Styled::new(indent(depth, head))];
    }
    let mut out = vec![Styled::new(indent(depth, head))];
    out.extend(tree(value, depth + 1));
    out
}

/// A value on one line: `{a: 1, b: "x"}`, `["a", "b"]`, or a scalar.
fn compact(value: &Value) -> Vec<Span<'static>> {
    let punct = |s: &'static str| Span::styled(s, theme::muted());
    match value {
        Value::Object(map) => {
            let mut out = vec![punct("{")];
            for (i, (k, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(punct(", "));
                }
                out.push(Span::styled(k.clone(), key()));
                out.push(punct(": "));
                out.extend(compact(v));
            }
            out.push(punct("}"));
            out
        }
        Value::Array(items) => {
            let mut out = vec![punct("[")];
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(punct(", "));
                }
                out.extend(compact(v));
            }
            out.push(punct("]"));
            out
        }
        other => scalar(other),
    }
}

/// A string in quotes, a number, a boolean or null, each in its color.
fn scalar(value: &Value) -> Vec<Span<'static>> {
    let span = match value {
        Value::String(s) => Span::styled(format!("\"{s}\""), Style::new().fg(theme::GREEN)),
        Value::Number(n) => Span::styled(n.to_string(), Style::new().fg(theme::YELLOW)),
        Value::Bool(b) => Span::styled(b.to_string(), Style::new().fg(theme::PINK)),
        Value::Null => Span::styled("null", theme::muted()),
        other => Span::raw(other.to_string()),
    };
    vec![span]
}

fn indent(depth: usize, mut spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    if depth > 0 {
        spans.insert(0, Span::raw("  ".repeat(depth)));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[Styled]) -> Vec<String> {
        lines.iter().map(Styled::text).collect()
    }

    #[test]
    fn json_is_a_tree_with_short_values_inline() {
        let value: Value = serde_json::json!({
            "client_code": "MHLP",
            "answers": [{"answer": "a@b.c", "question": "registration_email"}],
            "count": 2, "ok": true, "none": null,
            "long": ["aaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbb", "cccccccccccccccccccc", "dddd"]
        });
        let lines = texts(&tree(&value, 0));
        assert!(lines.contains(
            &r#"answers: [{answer: "a@b.c", question: "registration_email"}]"#.to_owned()
        ));
        assert!(lines.contains(&r#"client_code: "MHLP""#.to_owned()));
        assert!(lines.contains(&"count: 2".to_owned()));
        assert!(lines.contains(&"ok: true".to_owned()));
        assert!(lines.contains(&"none: null".to_owned()));
        // Too long for one line: one item per line under its key.
        assert!(lines.contains(&"long: ".to_owned()));
        assert!(lines.contains(&r#"  - "dddd""#.to_owned()));
    }

    #[test]
    fn request_shows_method_url_and_headers_as_lines() {
        let attrs = vec![
            ("asgi.type".to_owned(), "http".to_owned()),
            (
                "event.serialized_request".to_owned(),
                serde_json::json!({
                    "url": "http://api/register", "method": "POST",
                    "data": {"client_code": "MHLP"},
                    "headers": [["Accept", "*/*"], ["Content-Type", "application/json"]]
                })
                .to_string(),
            ),
        ];
        let lines = attributes(&attrs);
        let text = texts(&lines);
        assert_eq!(text[0], "── Request ──────────");
        assert_eq!(text[1], "POST http://api/register");
        assert!(text.contains(&"  Accept:        */*".to_owned()));
        assert!(text.contains(&r#"  client_code: "MHLP""#.to_owned()));
        assert!(text.contains(&"── Attributes ──────────".to_owned()));
        assert!(text.contains(&"asgi.type  http".to_owned()));
        // y copies the whole request anywhere in it, a header's value on its line.
        assert!(
            lines[1]
                .yank
                .as_deref()
                .unwrap()
                .contains("\"method\": \"POST\"")
        );
        let accept = lines.iter().find(|l| l.text().contains("Accept")).unwrap();
        assert_eq!(accept.yank.as_deref(), Some("*/*"));
        let plain = lines
            .iter()
            .find(|l| l.text().starts_with("asgi.type"))
            .unwrap();
        assert_eq!(plain.yank.as_deref(), Some("http"));
    }

    #[test]
    fn values_are_colored_by_kind() {
        assert_eq!(value_style("201").fg, Some(theme::YELLOW));
        assert_eq!(value_style("true").fg, Some(theme::PINK));
        assert_eq!(value_style("None").fg, Some(theme::SUBTLE));
        assert_eq!(value_style("POST").fg, Some(theme::TEXT));
    }
}
