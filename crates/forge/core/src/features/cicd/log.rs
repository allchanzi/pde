//! Job log cleanup: ANSI escapes, GitHub timestamps and GitLab section markers
//! are removed; very long logs keep their end with a visible limit.
use crate::shared::doc::{TextLine, Tone};
use crate::shared::text::sanitize;

pub const MAX_LINES: usize = 20_000;

/// Removes GitLab `section_start:…:name\r` / `section_end:…\r` markers.
fn strip_sections(line: &str) -> String {
    let mut out = line.to_owned();
    for marker in ["section_start:", "section_end:"] {
        while let Some(at) = out.find(marker) {
            let end = out[at..].find('\r').map_or(out.len(), |i| at + i + 1);
            out.replace_range(at..end, "");
        }
    }
    out
}

/// Drops the `2026-11-09T23:21:51.1234567Z ` prefix of GitHub log lines.
fn strip_timestamp(line: &str) -> &str {
    let bytes = line.as_bytes();
    let looks_like = bytes.len() > 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[..4].iter().all(u8::is_ascii_digit);
    if !looks_like {
        return line;
    }
    match line.find("Z ") {
        Some(i) if i < 40 => &line[i + 2..],
        _ => line,
    }
}

fn tone(line: &str) -> Tone {
    let lower = line.to_lowercase();
    if line.starts_with("##[group]") || line.starts_with("##[endgroup]") || line.starts_with('$') {
        Tone::Accent
    } else if line.starts_with("##[error]")
        || lower.starts_with("error")
        || lower.contains("job failed")
    {
        Tone::Bad
    } else if line.starts_with("##[warning]") || lower.starts_with("warning") {
        Tone::Warn
    } else if lower.contains("job succeeded") {
        Tone::Good
    } else {
        Tone::Normal
    }
}

/// Clean lines and, when the start was cut, a notice naming the limit.
pub fn lines(raw: &str, github: bool) -> (Vec<TextLine>, Option<String>) {
    let cleaned: Vec<String> = raw
        .split('\n')
        .map(|line| {
            let line = if github {
                line.to_owned()
            } else {
                strip_sections(line)
            };
            let line = sanitize(&line);
            if github {
                strip_timestamp(&line).to_owned()
            } else {
                line
            }
        })
        .collect();
    let total = cleaned.len();
    let start = total.saturating_sub(MAX_LINES);
    let notice = (start > 0).then(|| {
        format!("Showing the last {MAX_LINES} of {total} lines; search covers this part only.")
    });
    let lines = cleaned[start..]
        .iter()
        .map(|line| TextLine::tone(line.clone(), tone(line)))
        .collect();
    (lines, notice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_github_lines() {
        let (lines, notice) = lines(
            "2026-11-09T23:21:51.1234567Z ##[group]Run tests\n2026-11-09T23:21:52.0Z ok",
            true,
        );
        assert_eq!(lines[0].text(), "##[group]Run tests");
        assert_eq!(lines[0].spans[0].1, Tone::Accent);
        assert_eq!(lines[1].text(), "ok");
        assert!(notice.is_none());
    }

    #[test]
    fn cleans_gitlab_sections() {
        let raw = "\u{1b}[0Ksection_start:1700000000:step_script\r\u{1b}[0K\u{1b}[32;1mExecuting step\u{1b}[0;m\n\u{1b}[0Ksection_end:1700000001:step_script\r\u{1b}[0KJob succeeded";
        let (lines, _) = lines(raw, false);
        assert_eq!(lines[0].text(), "Executing step");
        assert_eq!(lines[1].text(), "Job succeeded");
        assert_eq!(lines[1].spans[0].1, Tone::Good);
    }

    #[test]
    fn long_logs_keep_the_end() {
        let raw = (0..MAX_LINES + 5)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let (lines, notice) = lines(&raw, false);
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0].text(), "5");
        assert!(notice.unwrap().contains("last 20000"));
    }
}
