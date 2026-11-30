//! Read-only Markdown → styled terminal lines. Covers the subset design
//! documents use: headings, lists, quotes, fenced code, rules, tables and
//! inline bold/italic/code/links. Unknown syntax is shown as written.
use super::theme::Theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

fn inline(text: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let flush = |plain: &mut String, spans: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            spans.push(Span::styled(std::mem::take(plain), base));
        }
    };
    let find = |from: usize, pattern: &[char]| -> Option<usize> {
        (from..chars.len().saturating_sub(pattern.len() - 1))
            .find(|&j| chars[j..j + pattern.len()] == *pattern)
    };
    while i < chars.len() {
        let rest = &chars[i..];
        if rest[0] == '`'
            && let Some(end) = find(i + 1, &['`'])
        {
            flush(&mut plain, &mut spans);
            spans.push(Span::styled(
                chars[i + 1..end].iter().collect::<String>(),
                base.fg(theme.green),
            ));
            i = end + 1;
            continue;
        }
        if rest.starts_with(&['*', '*']) || rest.starts_with(&['_', '_']) {
            let marker = [rest[0], rest[0]];
            if let Some(end) = find(i + 2, &marker)
                && end > i + 2
            {
                flush(&mut plain, &mut spans);
                spans.extend(inline(
                    &chars[i + 2..end].iter().collect::<String>(),
                    base.add_modifier(Modifier::BOLD),
                    theme,
                ));
                i = end + 2;
                continue;
            }
        }
        if (rest[0] == '*' || rest[0] == '_')
            && rest.get(1).is_some_and(|c| !c.is_whitespace())
            && (i == 0 || !chars[i - 1].is_alphanumeric())
            && let Some(end) = find(i + 1, &[rest[0]])
            && end > i + 1
        {
            flush(&mut plain, &mut spans);
            spans.extend(inline(
                &chars[i + 1..end].iter().collect::<String>(),
                base.add_modifier(Modifier::ITALIC),
                theme,
            ));
            i = end + 1;
            continue;
        }
        if rest[0] == '['
            && let Some(close) = find(i + 1, &[']', '('])
            && let Some(end) = find(close + 2, &[')'])
        {
            flush(&mut plain, &mut spans);
            let label: String = chars[i + 1..close].iter().collect();
            let url: String = chars[close + 2..end].iter().collect();
            spans.push(Span::styled(
                label,
                base.fg(theme.blue).add_modifier(Modifier::UNDERLINED),
            ));
            spans.push(Span::styled(
                format!(" ({url})"),
                Style::new().fg(theme.subtle),
            ));
            i = end + 1;
            continue;
        }
        plain.push(rest[0]);
        i += 1;
    }
    flush(&mut plain, &mut spans);
    spans
}

/// Styled lines for `text`; `width` sizes horizontal rules.
/// Render buffered `| a | b |` rows with aligned columns.
fn table(rows: &mut Vec<String>, lines: &mut Vec<Line<'static>>, theme: &Theme) {
    if rows.is_empty() {
        return;
    }
    let border = Style::new().fg(theme.subtle);
    let separator = |row: &str| row.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
    let cells: Vec<Option<Vec<String>>> = rows
        .iter()
        .map(|row| {
            (!separator(row)).then(|| {
                row.trim()
                    .trim_matches('|')
                    .split('|')
                    .map(|c| c.trim().to_owned())
                    .collect()
            })
        })
        .collect();
    let columns = cells.iter().flatten().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in cells.iter().flatten() {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(Span::raw(cell.as_str()).width());
        }
    }
    for (index, row) in cells.iter().enumerate() {
        match row {
            None => lines.push(Line::styled(
                widths
                    .iter()
                    .map(|w| "─".repeat(w + 2))
                    .collect::<Vec<_>>()
                    .join("┼"),
                border,
            )),
            Some(row) => {
                let mut spans = Vec::new();
                for (column, width) in widths.iter().enumerate() {
                    if column > 0 {
                        spans.push(Span::styled("│", border));
                    }
                    let cell = row.get(column).map(String::as_str).unwrap_or("");
                    let pad = width.saturating_sub(Span::raw(cell).width());
                    let style = if index == 0 {
                        Style::new().fg(theme.blue).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(theme.text)
                    };
                    spans.push(Span::raw(" "));
                    spans.extend(inline(cell, style, theme));
                    spans.push(Span::raw(" ".repeat(pad + 1)));
                }
                lines.push(Line::from(spans));
            }
        }
    }
    rows.clear();
}

pub(crate) fn render(text: &str, theme: &Theme, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut rows: Vec<String> = Vec::new();
    let mut fence: Option<String> = None;
    let body = Style::new().fg(theme.text);
    let rule = "─".repeat(usize::from(width.clamp(3, 120)));
    for raw in text.lines() {
        let trimmed = raw.trim_start();
        if fence.is_none() && trimmed.starts_with('|') {
            rows.push(trimmed.to_owned());
            continue;
        }
        table(&mut rows, &mut lines, theme);
        if let Some(marker) = &fence {
            if trimmed.starts_with(marker.as_str()) {
                fence = None;
                lines.push(Line::styled(
                    "  └─".to_owned(),
                    Style::new().fg(theme.subtle),
                ));
            } else {
                lines.push(Line::from(vec![
                    Span::styled("  │ ", Style::new().fg(theme.subtle)),
                    Span::styled(raw.to_owned(), Style::new().fg(theme.green)),
                ]));
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker: String = trimmed
                .chars()
                .take_while(|c| *c == '`' || *c == '~')
                .collect();
            let language = trimmed[marker.len()..].trim();
            fence = Some(marker);
            lines.push(Line::styled(
                format!(
                    "  ┌─ {}",
                    if language.is_empty() {
                        "code"
                    } else {
                        language
                    }
                ),
                Style::new().fg(theme.subtle),
            ));
            continue;
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            let title = trimmed[level..].trim().trim_end_matches('#').trim();
            // One blank line before a heading, never two.
            if lines
                .last()
                .is_some_and(|l: &Line| l.spans.iter().any(|s| !s.content.trim().is_empty()))
            {
                lines.push(Line::raw(""));
            }
            let style = match level {
                1 => Style::new()
                    .fg(theme.blue)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                2 => Style::new().fg(theme.blue).add_modifier(Modifier::BOLD),
                _ => Style::new().fg(theme.pink).add_modifier(Modifier::BOLD),
            };
            let mut spans = vec![];
            if level == 2 {
                spans.push(Span::styled("▍", Style::new().fg(theme.blue)));
            }
            spans.extend(inline(title, style, theme));
            lines.push(Line::from(spans));
            continue;
        }
        if !trimmed.is_empty()
            && trimmed.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '))
            && trimmed.chars().filter(|c| !c.is_whitespace()).count() >= 3
        {
            lines.push(Line::styled(rule.clone(), Style::new().fg(theme.subtle)));
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            let mut spans = vec![Span::styled("▎ ", Style::new().fg(theme.blue))];
            spans.extend(inline(
                quote.trim_start(),
                Style::new().fg(theme.subtle).add_modifier(Modifier::ITALIC),
                theme,
            ));
            lines.push(Line::from(spans));
            continue;
        }
        let indent = raw.len() - trimmed.len();
        let pad = " ".repeat(indent);
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            let (mark, item) = if let Some(rest) = item.strip_prefix("[ ] ") {
                ("☐ ", rest)
            } else if let Some(rest) = item
                .strip_prefix("[x] ")
                .or_else(|| item.strip_prefix("[X] "))
            {
                ("☑ ", rest)
            } else {
                ("• ", item)
            };
            let mut spans = vec![Span::styled(
                format!("{pad}  {mark}"),
                Style::new().fg(theme.blue),
            )];
            spans.extend(inline(item, body, theme));
            lines.push(Line::from(spans));
            continue;
        }
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && trimmed[digits..].starts_with(". ") {
            let mut spans = vec![Span::styled(
                format!("{pad}  {}. ", &trimmed[..digits]),
                Style::new().fg(theme.blue),
            )];
            spans.extend(inline(&trimmed[digits + 2..], body, theme));
            lines.push(Line::from(spans));
            continue;
        }
        lines.push(Line::from(inline(raw, body, theme)));
    }
    table(&mut rows, &mut lines, theme);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }
    #[test]
    fn markdown_structure_becomes_readable_text_with_styles() {
        let theme = Theme::default();
        let lines = render(
            "# Title\n## Goals\nUse **bold**, *it*, `code` and [docs](https://x).\n- item\n  - [x] done\n1. first\n> note\n---\n```rust\nfn a() {}\n```\n| a | b |\n|---|---|\n| 1 | 2 |",
            &theme,
            20,
        );
        let shown = text(&lines);
        assert_eq!(shown[0], "Title");
        assert_eq!(shown[2], "▍Goals");
        assert_eq!(shown[3], "Use bold, it, code and docs (https://x).");
        assert_eq!(shown[4], "  • item");
        assert_eq!(shown[5], "    ☑ done");
        assert_eq!(shown[6], "  1. first");
        assert_eq!(shown[7], "▎ note");
        assert!(shown[8].starts_with("───"));
        assert_eq!(shown[9], "  ┌─ rust");
        assert_eq!(shown[10], "  │ fn a() {}");
        assert_eq!(shown[11], "  └─");
        assert_eq!(shown[12].trim_end(), " a │ b");
        assert_eq!(shown[13], "───┼───");
        assert_eq!(shown[14].trim_end(), " 1 │ 2");
        let bold = lines[3].spans.iter().find(|s| s.content == "bold").unwrap();
        assert!(bold.style.add_modifier.contains(Modifier::BOLD));
        let code = lines[3].spans.iter().find(|s| s.content == "code").unwrap();
        assert_eq!(code.style.fg, Some(theme.green));
        // Unbalanced markers and snake_case stay literal.
        assert_eq!(
            text(&render("a * b and snake_case_name", &theme, 10))[0],
            "a * b and snake_case_name"
        );
    }
}
