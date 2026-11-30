use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::model::{Mapping, MappingExpr, MappingTarget};
use crate::http::Response;

pub fn parse_mappings(script: &str) -> Vec<Mapping> {
    let aliases = parse_aliases(script);
    script
        .lines()
        .filter_map(|line| parse_mapping_line(line.trim(), &aliases))
        .collect()
}

pub fn apply_mapping(mapping: &Mapping, response: &Response) -> Option<String> {
    eval_expr(&mapping.expr, response)
}

pub fn parse_mapping_expr(input: &str) -> Option<MappingExpr> {
    parse_expr(input, &HashMap::new())
}

pub fn mapping_expr_to_string(expr: &MappingExpr) -> String {
    match expr {
        MappingExpr::Literal(value) => format!("{value:?}"),
        MappingExpr::ResponseBodyPath(path) => format!("res.body.{}", path.join(".")),
        MappingExpr::ResponseHeader(name) => format!("res.getHeader({name:?})"),
        MappingExpr::ResponseStatus => "res.status".to_string(),
        MappingExpr::Concat(items) => items
            .iter()
            .map(mapping_expr_to_string)
            .collect::<Vec<_>>()
            .join(" + "),
    }
}

pub fn render_post_response_block(mappings: &[Mapping]) -> String {
    if mappings.is_empty() {
        return "(no script:post-response block)".to_string();
    }
    let body = mappings
        .iter()
        .map(|mapping| format!("  {}", render_mapping(mapping)))
        .collect::<Vec<_>>()
        .join("\n");
    format!("script:post-response {{\n{body}\n}}")
}

pub fn store_request_mappings(path: &Path, mappings: &[Mapping]) -> Result<()> {
    store_mappings(path, mappings)
}

pub fn store_collection_mappings(path: &Path, mappings: &[Mapping]) -> Result<()> {
    store_mappings(&path.join("collection.bru"), mappings)
}

fn store_mappings(path: &Path, mappings: &[Mapping]) -> Result<()> {
    let raw = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let custom = custom_script_lines(&raw);
    if !custom.is_empty() {
        bail!(
            "{} has custom code in script:post-response ({} lines, e.g. `{}`); edit mappings in the file",
            path.display(),
            custom.len(),
            custom[0]
        );
    }
    let updated = replace_post_response_block(&raw, mappings);
    fs::write(path, updated).with_context(|| format!("writing {}", path.display()))
}

/// Lines of the post-response block that are neither mappings nor aliases; saving
/// would drop them, because the block is rebuilt from mappings only.
fn custom_script_lines(input: &str) -> Vec<String> {
    let Some((start, end)) = locate_top_level_block(input, "script:post-response") else {
        return Vec::new();
    };
    let block = &input[start..end];
    let body = block
        .find('{')
        .map(|open| &block[open + 1..block.rfind('}').unwrap_or(block.len())])
        .unwrap_or_default();
    let aliases = parse_aliases(body);
    body.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && parse_mapping_line(line, &aliases).is_none()
                && parse_aliases(line).is_empty()
        })
        .map(str::to_string)
        .collect()
}

fn parse_aliases(script: &str) -> HashMap<String, Alias> {
    let mut aliases = HashMap::new();

    for line in script.lines() {
        let line = trim_trailing(line.trim());
        let Some(rest) = line
            .strip_prefix("const ")
            .or_else(|| line.strip_prefix("let "))
            .or_else(|| line.strip_prefix("var "))
        else {
            continue;
        };
        let Some((name, expr)) = rest.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let expr = trim_trailing(expr.trim());

        if matches!(expr, "res.body" | "res.getBody()" | "res.getBody();") {
            aliases.insert(name.to_string(), Alias::Body);
            continue;
        }

        if let Some(header) = parse_get_header(expr) {
            aliases.insert(name.to_string(), Alias::Header(header));
        }
    }

    aliases
}

fn parse_mapping_line(line: &str, aliases: &HashMap<String, Alias>) -> Option<Mapping> {
    let call = line
        .find("bru.setEnvVar(")
        .map(|index| {
            (
                MappingTarget::Environment,
                false,
                &line[index + "bru.setEnvVar(".len()..],
            )
        })
        .or_else(|| {
            line.find("bru.setVar(").map(|index| {
                (
                    MappingTarget::Runtime,
                    false,
                    &line[index + "bru.setVar(".len()..],
                )
            })
        })?;

    let (target, _, args_raw) = call;
    let args = split_args(strip_suffix(strip_parens(args_raw)?));
    if args.len() < 2 {
        return None;
    }

    let name = parse_string_literal(args[0].trim())?;
    let expr = parse_expr(args[1].trim(), aliases)?;
    let persist = target == MappingTarget::Environment
        && args
            .get(2)
            .map(|arg| arg.contains("persist") && arg.contains("true"))
            .unwrap_or(false);

    Some(Mapping {
        target,
        name,
        persist,
        expr,
    })
}

fn render_mapping(mapping: &Mapping) -> String {
    let method = match mapping.target {
        MappingTarget::Runtime => "bru.setVar",
        MappingTarget::Environment => "bru.setEnvVar",
    };
    let persist = if mapping.target == MappingTarget::Environment && mapping.persist {
        ", { persist: true }"
    } else {
        ""
    };
    format!(
        "{method}({:?}, {}{});",
        mapping.name,
        mapping_expr_to_string(&mapping.expr),
        persist
    )
}

fn parse_expr(expr: &str, aliases: &HashMap<String, Alias>) -> Option<MappingExpr> {
    let expr = trim_trailing(expr.trim());
    let parts = split_concat(expr);
    if parts.len() > 1 {
        let items = parts
            .into_iter()
            .map(|part| parse_expr(part.trim(), aliases))
            .collect::<Option<Vec<_>>>()?;
        return Some(MappingExpr::Concat(items));
    }

    if let Some(value) = parse_string_literal(expr) {
        return Some(MappingExpr::Literal(value));
    }
    if expr == "res.status" {
        return Some(MappingExpr::ResponseStatus);
    }
    if let Some(alias) = aliases.get(expr) {
        return match alias {
            Alias::Body => None,
            Alias::Header(name) => Some(MappingExpr::ResponseHeader(name.clone())),
        };
    }
    if let Some(header) = parse_header_expr(expr, aliases) {
        return Some(MappingExpr::ResponseHeader(header));
    }
    if let Some(path) = parse_body_expr(expr, aliases) {
        return Some(MappingExpr::ResponseBodyPath(path));
    }

    None
}

fn parse_header_expr(expr: &str, aliases: &HashMap<String, Alias>) -> Option<String> {
    if let Some(header) = parse_get_header(expr) {
        return Some(header);
    }
    let (alias, field) = expr.split_once('.')?;
    match aliases.get(alias.trim()) {
        Some(Alias::Header(_)) => Some(field.trim().to_string()),
        _ => None,
    }
}

fn parse_body_expr(expr: &str, aliases: &HashMap<String, Alias>) -> Option<Vec<String>> {
    let trimmed = expr.trim();
    if let Some(path) = trimmed.strip_prefix("res.body.") {
        return Some(split_path(path));
    }
    let (alias, path) = trimmed.split_once('.')?;
    match aliases.get(alias.trim()) {
        Some(Alias::Body) => Some(split_path(path)),
        _ => None,
    }
}

fn parse_get_header(expr: &str) -> Option<String> {
    let expr = trim_trailing(expr.trim());
    let start = expr.find("res.getHeader(")?;
    let rest = &expr[start + "res.getHeader(".len()..];
    let inner = strip_suffix(strip_parens(rest)?);
    parse_string_literal(inner.trim())
}

fn split_path(path: &str) -> Vec<String> {
    path.split('.')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect()
}

fn eval_expr(expr: &MappingExpr, response: &Response) -> Option<String> {
    match expr {
        MappingExpr::Literal(value) => Some(value.clone()),
        MappingExpr::ResponseHeader(name) => response_header(response, name),
        MappingExpr::ResponseStatus => Some(response.status.to_string()),
        MappingExpr::ResponseBodyPath(path) => response_body_path(response, path),
        MappingExpr::Concat(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&eval_expr(item, response)?);
            }
            Some(out)
        }
    }
}

fn response_header(response: &Response, name: &str) -> Option<String> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

fn response_body_path(response: &Response, path: &[String]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(&response.body).ok()?;
    let mut current = &value;
    for segment in path {
        current = current.get(segment)?;
    }
    match current {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        serde_json::Value::Null => None,
        other => serde_json::to_string(other).ok(),
    }
}

fn split_args(input: &str) -> Vec<&str> {
    split_top_level(input, ',')
}

fn split_concat(input: &str) -> Vec<&str> {
    split_top_level(input, '+')
}

fn split_top_level(input: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;

    for (index, ch) in input.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '(' if !in_single && !in_double => paren_depth += 1,
            ')' if !in_single && !in_double => paren_depth = paren_depth.saturating_sub(1),
            '{' if !in_single && !in_double => brace_depth += 1,
            '}' if !in_single && !in_double => brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }

        if ch == separator && !in_single && !in_double && paren_depth == 0 && brace_depth == 0 {
            parts.push(input[start..index].trim());
            start = index + ch.len_utf8();
        }
    }

    parts.push(input[start..].trim());
    parts
}

fn parse_string_literal(input: &str) -> Option<String> {
    let input = trim_trailing(input.trim());
    if input.len() < 2 {
        return None;
    }
    let quoted = (input.starts_with('"') && input.ends_with('"'))
        || (input.starts_with('\'') && input.ends_with('\''));
    quoted.then(|| input[1..input.len() - 1].to_string())
}

fn strip_parens(input: &str) -> Option<&str> {
    let end = input.rfind(')')?;
    Some(&input[..end])
}

fn strip_suffix(input: &str) -> &str {
    input.trim().trim_end_matches(';').trim()
}

fn trim_trailing(input: &str) -> &str {
    input.trim().trim_end_matches(';').trim()
}

fn replace_post_response_block(input: &str, mappings: &[Mapping]) -> String {
    let replacement = if mappings.is_empty() {
        String::new()
    } else {
        render_post_response_block(mappings)
    };
    replace_block(input, "script:post-response", replacement)
}

/// Replace the top-level block `name` (or append it; an empty replacement removes
/// it), keeping every other block as written.
pub(super) fn replace_block(input: &str, name: &str, replacement: String) -> String {
    if let Some((start, end)) = locate_top_level_block(input, name) {
        let before = input[..start].trim_end();
        let after = input[end..].trim_start();
        return match (before.is_empty(), replacement.is_empty(), after.is_empty()) {
            (_, true, true) => String::new(),
            (_, true, false) => format!("{before}\n\n{after}").trim().to_string() + "\n",
            (true, false, true) => replacement + "\n",
            (_, false, true) => format!("{before}\n\n{replacement}\n"),
            (_, false, false) => format!("{before}\n\n{replacement}\n\n{after}"),
        };
    }

    if replacement.is_empty() {
        input.to_string()
    } else {
        let base = input.trim_end();
        if base.is_empty() {
            replacement + "\n"
        } else {
            format!("{base}\n\n{replacement}\n")
        }
    }
}

fn locate_top_level_block(input: &str, target: &str) -> Option<(usize, usize)> {
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut index = 0usize;

    while index < chars.len() {
        while index < chars.len() && chars[index].1.is_whitespace() {
            index += 1;
        }
        if index >= chars.len() {
            break;
        }

        let name_start = chars[index].0;
        let mut cursor = index;
        while cursor < chars.len() && is_name_char(chars[cursor].1) {
            cursor += 1;
        }
        if cursor == index {
            index += 1;
            continue;
        }
        let name_end = if cursor < chars.len() {
            chars[cursor].0
        } else {
            input.len()
        };
        let name = &input[name_start..name_end];

        while cursor < chars.len() && chars[cursor].1.is_whitespace() {
            cursor += 1;
        }
        if cursor >= chars.len() {
            break;
        }
        let delimiter = chars[cursor].1;
        if !matches!(delimiter, '{' | '[') {
            index = cursor + 1;
            continue;
        }
        let close = if delimiter == '{' { '}' } else { ']' };
        let end = capture_block_end(&chars, cursor, delimiter, close, input.len());
        if name == target {
            return Some((name_start, end));
        }
        index = end_index(&chars, end);
    }

    None
}

fn capture_block_end(
    chars: &[(usize, char)],
    open_index: usize,
    open: char,
    close: char,
    input_len: usize,
) -> usize {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut cursor = open_index;

    while cursor < chars.len() {
        let (_, ch) = chars[cursor];
        cursor += 1;

        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
            continue;
        }
        if ch == open {
            depth += 1;
            continue;
        }
        if ch == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return if cursor < chars.len() {
                    chars[cursor].0
                } else {
                    input_len
                };
            }
        }
    }

    input_len
}

fn end_index(chars: &[(usize, char)], byte_index: usize) -> usize {
    chars
        .iter()
        .position(|(index, _)| *index >= byte_index)
        .unwrap_or(chars.len())
}

fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, ':' | '_' | '-' | '.')
}

#[derive(Debug, Clone)]
enum Alias {
    Body,
    Header(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Response;

    #[test]
    fn parses_simple_post_response_mappings() {
        let script = r#"
const body = res.getBody();
const cookie = res.getHeader("set-cookie");
bru.setVar("TOKEN", body.token);
bru.setEnvVar("AUTH", "Bearer " + body.token, { persist: true });
bru.setVar("COOKIE", cookie);
"#;

        let mappings = parse_mappings(script);
        assert_eq!(mappings.len(), 3);
        assert_eq!(mappings[0].name, "TOKEN");
        assert_eq!(
            mappings[0].expr,
            MappingExpr::ResponseBodyPath(vec!["token".into()])
        );
        assert!(mappings[1].persist);
        assert_eq!(
            mappings[2].expr,
            MappingExpr::ResponseHeader("set-cookie".into())
        );
    }

    #[test]
    fn applies_concat_and_json_paths() {
        let response = Response {
            status: 200,
            status_text: "OK".into(),
            time_ms: 12,
            size: 10,
            headers: vec![("location".into(), "/next".into())],
            body: r#"{"token":"abc","user":{"id":42}}"#.into(),
            content_type: Some("application/json".into()),
        };
        let mapping = Mapping {
            target: MappingTarget::Runtime,
            name: "AUTH".into(),
            persist: false,
            expr: MappingExpr::Concat(vec![
                MappingExpr::Literal("Bearer ".into()),
                MappingExpr::ResponseBodyPath(vec!["token".into()]),
            ]),
        };

        assert_eq!(
            apply_mapping(&mapping, &response).as_deref(),
            Some("Bearer abc")
        );
        assert_eq!(
            response_body_path(&response, &["user".into(), "id".into()]).as_deref(),
            Some("42")
        );
        assert_eq!(
            response_header(&response, "Location").as_deref(),
            Some("/next")
        );
    }

    #[test]
    fn refuses_to_save_over_custom_post_response_code() {
        let dir = std::env::temp_dir().join(format!("rtui-scripts-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("req.bru");
        let custom = "script:post-response {\n  const body = res.getBody();\n  bru.setVar(\"A\", body.a);\n  test(\"ok\", () => expect(res.status).to.equal(200));\n}\n";
        fs::write(&path, custom).unwrap();
        let error = store_request_mappings(&path, &[]).unwrap_err();
        assert!(format!("{error:#}").contains("custom code"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            custom,
            "file must be untouched"
        );

        let known = "script:post-response {\n  const body = res.getBody();\n  bru.setVar(\"A\", body.a);\n}\n";
        fs::write(&path, known).unwrap();
        store_request_mappings(&path, &[]).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("setVar"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replaces_post_response_block_in_bru_file() {
        let input = "meta {\n  name: Demo\n}\n\nscript:post-response {\n  bru.setVar(\"OLD\", res.body.old);\n}\n";
        let mappings = vec![Mapping {
            target: MappingTarget::Runtime,
            name: "TOKEN".into(),
            persist: false,
            expr: MappingExpr::ResponseBodyPath(vec!["token".into()]),
        }];
        let output = replace_post_response_block(input, &mappings);
        assert!(output.contains("bru.setVar(\"TOKEN\", res.body.token);"));
        assert!(!output.contains("OLD"));
    }
}
