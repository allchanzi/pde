//! `[2] Logs`: Sentry log lines of the project, newest first, searched on the server.

use crate::ui::tui::features::issues::fit;
use crate::ui::tui::shared::list::Cursor;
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
}

impl Logs {
    /// Log rows plus the `Load more` row.
    pub fn len(&self) -> usize {
        self.items.len() + usize::from(self.next.is_some())
    }

    pub fn current(&self) -> Option<&LogLine> {
        self.items.get(self.cursor.index)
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

    /// `[3]`: every field of the line under the cursor, the message split at newlines.
    pub fn detail_rows(&self) -> Vec<String> {
        let Some(line) = self.current() else {
            return vec![String::new()];
        };
        let mut rows: Vec<String> = field(line, "message").lines().map(str::to_owned).collect();
        rows.push(String::new());
        rows.extend(
            FIELDS
                .iter()
                .filter(|f| **f != "message")
                .map(|f| format!("{f:<15} {}", field(line, f))),
        );
        rows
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
        let detail = logs.detail_rows();
        assert_eq!(&detail[..2], ["a", "b"]);
        assert!(
            detail
                .iter()
                .any(|r| r.starts_with("trace") && r.ends_with("t1"))
        );
    }
}
