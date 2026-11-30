//! Read-only diff: a list of files, each opening its own text. Binary and
//! truncated files are marked instead of pretending to show a text diff.
use crate::shared::doc::{Cell, Detail, Open, Row, TextLine, Tone};
use crate::shared::text::sanitize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub lines: Vec<String>,
    pub binary: bool,
    /// The provider cut this file's diff.
    pub partial: bool,
}

impl FileDiff {
    fn counts(&self) -> (usize, usize) {
        let added = self
            .lines
            .iter()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
            .count();
        let removed = self
            .lines
            .iter()
            .filter(|l| l.starts_with('-') && !l.starts_with("---"))
            .count();
        (added, removed)
    }
}

/// Splits a unified `git diff` into files.
pub fn parse_unified(text: &str) -> Vec<FileDiff> {
    let text = sanitize(text);
    let mut files: Vec<FileDiff> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest
                .split(" b/")
                .nth(1)
                .map(str::to_owned)
                .unwrap_or_else(|| rest.trim_start_matches("a/").to_owned());
            files.push(FileDiff {
                path,
                lines: vec![line.to_owned()],
                binary: false,
                partial: false,
            });
            continue;
        }
        if let Some(file) = files.last_mut() {
            if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                file.binary = true;
            }
            file.lines.push(line.to_owned());
        }
    }
    files
}

pub fn line_tone(line: &str) -> Tone {
    if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff --git") {
        Tone::Heading
    } else if line.starts_with('+') {
        Tone::Added
    } else if line.starts_with('-') {
        Tone::Removed
    } else if line.starts_with("@@") {
        Tone::Accent
    } else if line.starts_with("index ")
        || line.starts_with("new file")
        || line.starts_with("deleted file")
    {
        Tone::Muted
    } else {
        Tone::Normal
    }
}

/// The `Diff files` list detail.
pub fn files_detail(
    label: &str,
    files: Vec<FileDiff>,
    web: Option<String>,
    partial: bool,
) -> Detail {
    let partial = partial || files.iter().any(|f| f.partial);
    let rows: Vec<Row> = files
        .into_iter()
        .enumerate()
        .map(|(i, file)| {
            let (added, removed) = file.counts();
            let state = if file.binary {
                "BINARY".to_owned()
            } else if file.partial {
                "PARTIAL".to_owned()
            } else {
                format!("+{added} -{removed}")
            };
            let body: Vec<TextLine> = if file.binary {
                vec![TextLine::tone(
                    "Binary file: no text diff is shown.",
                    Tone::Muted,
                )]
            } else {
                let mut lines: Vec<TextLine> = file
                    .lines
                    .iter()
                    .map(|l| TextLine::tone(l.clone(), line_tone(l)))
                    .collect();
                if file.partial {
                    lines.insert(
                        0,
                        TextLine::tone("Partial diff: the provider cut this file.", Tone::Warn),
                    );
                }
                lines
            };
            let child = Detail::raw(format!("diff:{i}"), file.path.clone(), body);
            Row::new(
                format!("diff:{}", file.path),
                file.path.clone(),
                vec![
                    Cell::middle(file.path.clone()),
                    Cell::fixed(
                        state,
                        12,
                        if file.binary {
                            Tone::Muted
                        } else {
                            Tone::Accent
                        },
                    ),
                ],
            )
            .open(Open::Child(Box::new(child)))
        })
        .collect();
    let mut header = vec![TextLine::tone(
        format!(
            "{} file{} · Enter opens a file · no checkout is made",
            rows.len(),
            if rows.len() == 1 { "" } else { "s" }
        ),
        Tone::Muted,
    )];
    let mut rows = rows;
    if partial {
        header.push(TextLine::tone(
            "Partial diff: some content is missing; see Open web.",
            Tone::Warn,
        ));
    }
    if let Some(url) = web.filter(|_| partial || rows.is_empty()) {
        rows.push(
            Row::new(
                "web",
                "Open web",
                vec![Cell::flex("Open web: full diff in the browser")],
            )
            .open(Open::Web(url.clone()))
            .url(Some(url)),
        );
    }
    Detail::list(
        format!("diff:{label}"),
        format!("{label} diff files"),
        header,
        rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_files_and_marks_binary() {
        let text = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\ndiff --git a/logo.png b/logo.png\nBinary files a/logo.png and b/logo.png differ\n";
        let files = parse_unified(text);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "src/a.rs");
        assert_eq!(files[0].counts(), (1, 1));
        assert!(files[1].binary);
        let detail = files_detail("PR #42", files, Some("https://x".into()), false);
        let crate::shared::doc::Body::List { rows, .. } = detail.body else {
            panic!("list expected");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].cells[1].text, "BINARY");
    }
}
