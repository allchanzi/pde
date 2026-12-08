//! `[2] Logs`: Sentry log lines of the project, newest first, searched on the server.

use crate::ui::tui::features::issues::fit;
use crate::ui::tui::shared::list::Cursor;
use crate::ui::tui::shared::styled::{self, Styled};
use crate::ui::tui::shared::theme;
use crate::ui::tui::shared::time;
use sentry_core::logs::{FIELDS, LogLine, field};

#[derive(Default)]
pub struct Logs {
    pub items: Vec<LogLine>,
    pub next: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
    pub seq: u64,
    pub updated: Option<String>,
    /// Sentry search sent with every page, e.g. `severity:error payment`.
    pub query: String,
    /// Text looked up in the message and every attribute, e.g. an e-mail.
    pub text: String,
    /// Attribute keys the last text search used; its next pages reuse them.
    pub keys: Option<Vec<String>>,
    /// All attributes of one line (item ID), loaded on Enter.
    pub item: Option<(String, Vec<(String, String)>)>,
    pub item_loading: bool,
}

impl Logs {
    /// Log rows plus the `Load more` row.
    pub fn len(&self) -> usize {
        self.items.len() + usize::from(self.next.is_some())
    }

    pub fn current(&self) -> Option<&LogLine> {
        self.items.get(self.cursor.index)
    }

    /// What the list searches, for headers: `text "a@b.c" severity:error`.
    pub fn describe(&self) -> String {
        match (self.text.trim(), self.query.trim()) {
            ("", "") => "all lines".into(),
            (text, "") => format!("text \"{text}\""),
            ("", query) => query.into(),
            (text, query) => format!("text \"{text}\" {query}"),
        }
    }

    pub fn on_more_row(&self) -> bool {
        self.next.is_some() && self.cursor.index == self.items.len()
    }

    pub fn row_text(&self, index: usize, width: usize) -> String {
        let Some(line) = self.items.get(index) else {
            return "  [Enter] Load more".into();
        };
        let head = format!(
            "{:>4} {:<5} ",
            time::ago(&field(line, "timestamp")),
            severity_label(&field(line, "severity"))
        );
        let message = field(line, "message").replace(['\n', '\r'], " ");
        format!(
            "{head}{}",
            fit(&message, width.saturating_sub(head.len() + 2))
        )
    }

    /// `[3]`: the message split at newlines, then every attribute once loaded (Enter),
    /// else the listed fields; colored, each line with what `y` copies.
    pub fn detail_lines(&self) -> Vec<Styled> {
        let Some(line) = self.current() else {
            return vec![Styled::blank()];
        };
        let message = field(line, "message");
        let mut rows: Vec<Styled> = message
            .lines()
            .map(|l| Styled::plain(l.to_owned(), styled::title()).yank(message.clone()))
            .collect();
        rows.push(Styled::blank());
        let id = field(line, "sentry.item_id");
        match &self.item {
            Some((item, attrs)) if *item == id => rows.extend(styled::attributes(attrs)),
            _ => {
                let fields: Vec<(String, String)> = FIELDS
                    .iter()
                    .filter(|f| **f != "message")
                    .map(|f| (f.to_string(), field(line, f)))
                    .collect();
                rows.extend(styled::attributes(&fields));
                rows.push(Styled::blank());
                rows.push(Styled::plain(
                    if self.item_loading {
                        "Loading all attributes…"
                    } else {
                        "[Enter] loads all attributes"
                    },
                    theme::muted(),
                ));
            }
        }
        rows
    }

    /// The text of `detail_lines`, for search.
    pub fn detail_rows(&self) -> Vec<String> {
        self.detail_lines().iter().map(Styled::text).collect()
    }
}

fn severity_label(severity: &str) -> String {
    match severity {
        "warning" => "WARN".into(),
        other => other.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_flatten_message_and_detail_keeps_lines() {
        let line: LogLine = serde_json::from_value(serde_json::json!({
            "severity": "warning", "message": "a\nb", "trace": "t1"
        }))
        .unwrap();
        let logs = Logs {
            items: vec![line],
            next: Some("0:50:0".into()),
            ..Default::default()
        };
        assert!(logs.row_text(0, 40).contains("WARN  a b"));
        assert!(logs.row_text(1, 40).contains("Load more"));
        assert_eq!(logs.describe(), "all lines");
        let detail = logs.detail_rows();
        assert_eq!(&detail[..2], ["a", "b"]);
        assert!(
            detail
                .iter()
                .any(|r| r.starts_with("trace") && r.ends_with("t1"))
        );
        // Loaded attributes of another line are not shown for this one.
        let mut logs = logs;
        logs.item = Some(("other".into(), vec![("user.email".into(), "x".into())]));
        assert!(!logs.detail_rows().iter().any(|r| r.contains("user.email")));
        logs.item = Some((String::new(), vec![("user.email".into(), "a@b.c".into())]));
        assert!(logs.detail_rows().contains(&"user.email  a@b.c".to_owned()));
    }
}
