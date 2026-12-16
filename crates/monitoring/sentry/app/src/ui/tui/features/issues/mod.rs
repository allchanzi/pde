//! `[2] Issues`: one page at a time, cursor kept by issue ID across refreshes.

use crate::ui::tui::shared::list::Cursor;
use crate::ui::tui::shared::time;
use sentry_core::sentry::Issue;
use serde_json::Value;

#[derive(Default)]
pub struct Issues {
    pub items: Vec<Issue>,
    pub next: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
    pub seq: u64,
    pub updated: Option<String>,
}

impl Issues {
    /// Issue rows plus the `Load more` row.
    pub fn len(&self) -> usize {
        self.items.len() + usize::from(self.next.is_some())
    }

    pub fn current(&self) -> Option<&Issue> {
        self.items.get(self.cursor.index)
    }

    pub fn on_more_row(&self) -> bool {
        self.next.is_some() && self.cursor.index == self.items.len()
    }

    /// New first page: the cursor stays on the same issue, or on the row that took its place.
    pub fn replace(&mut self, items: Vec<Issue>, next: Option<String>) -> Option<String> {
        let kept = self.current().map(|i| i.id.clone());
        let old_index = self.cursor.index;
        let gone = kept
            .as_ref()
            .filter(|id| !items.iter().any(|i| &i.id == *id))
            .and_then(|_| self.current().map(|i| i.short_id.clone()));
        self.items = items;
        self.next = next;
        self.cursor.index = kept
            .and_then(|id| self.items.iter().position(|i| i.id == id))
            .unwrap_or(old_index);
        self.cursor.clamp(self.len());
        gone
    }

    /// Appended page: the cursor moves to the first new issue.
    pub fn append(&mut self, items: Vec<Issue>, next: Option<String>) {
        let first = self.items.len();
        self.items.extend(items);
        self.next = next;
        self.cursor.index = first.min(self.len().saturating_sub(1));
    }

    pub fn row_text(&self, index: usize, width: usize) -> String {
        let Some(issue) = self.items.get(index) else {
            return "  [Enter] Load more".into();
        };
        // Narrow panels keep level, title and state; counts and age come back from 60 cells.
        let (head, tail) = if width < 60 {
            (
                format!(
                    "{:<4}",
                    &level_label(&issue.level)[..3.min(level_label(&issue.level).len())]
                ),
                format!(" {:<10}", state_label(issue)),
            )
        } else {
            (
                format!("{:<5} ", level_label(&issue.level)),
                format!(
                    " {:>5} {:>4}u  {:<10} {:>4}",
                    count(&issue.count),
                    count(&issue.user_count),
                    state_label(issue),
                    time::ago(&issue.last_seen)
                ),
            )
        };
        let room = width.saturating_sub(head.len() + tail.len() + 2);
        format!("{head}{}{tail}", fit(&issue.title, room))
    }
}

/// Column names over the rows of `row_text`, which shows counts and age only from 60 cells.
pub fn header(width: usize) -> Option<String> {
    if width < 60 {
        return None;
    }
    let tail = format!(" {:>5} {:>5}  {:<10} {:>4}", "ev", "users", "state", "age");
    let room = width.saturating_sub(6 + tail.len() + 2);
    Some(format!("{:<6}{}{tail}", "level", fit("title", room)))
}

/// Sentry sends counts as strings or numbers depending on the endpoint.
pub fn count(value: &Value) -> String {
    let n = match value {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    };
    match n {
        Some(n) if n >= 1_000_000 => format!("{:.1}m", n as f64 / 1e6),
        Some(n) if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        Some(n) => n.to_string(),
        None => "?".into(),
    }
}

pub fn level_label(level: &str) -> &'static str {
    match level {
        "fatal" => "FATAL",
        "error" => "ERROR",
        "warning" => "WARN",
        "info" => "INFO",
        "debug" => "DEBUG",
        _ => "?",
    }
}

/// Resolution wins over substatus, so a resolved row reads RESOLVED until refresh.
pub fn state_label(issue: &Issue) -> String {
    match issue.status.as_str() {
        "resolved" => "RESOLVED".into(),
        "ignored" | "archived" => "ARCHIVED".into(),
        _ => match issue.substatus.as_deref() {
            Some(s) if s.starts_with("archived") => "ARCHIVED".into(),
            Some(s) => s.to_uppercase(),
            None => "UNRESOLVED".into(),
        },
    }
}

/// Pad or cut to exactly `width` characters, marking a cut with `…`.
pub fn fit(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        format!("{text:<width$}")
    } else if width == 0 {
        String::new()
    } else {
        text.chars().take(width - 1).chain(['…']).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(id: &str) -> Issue {
        serde_json::from_value(serde_json::json!({"id": id, "shortId": id, "status": "unresolved", "substatus": "new"})).unwrap()
    }

    #[test]
    fn refresh_keeps_cursor_on_same_issue_or_next_row() {
        let mut list = Issues::default();
        list.replace(vec![issue("a"), issue("b"), issue("c")], None);
        list.cursor.index = 1;
        list.replace(vec![issue("x"), issue("a"), issue("b"), issue("c")], None);
        assert_eq!(list.current().unwrap().id, "b");
        let gone = list.replace(vec![issue("x"), issue("a"), issue("c")], None);
        assert_eq!(gone.as_deref(), Some("b"));
        assert_eq!(list.current().unwrap().id, "c");
    }

    #[test]
    fn labels_do_not_depend_on_color() {
        let mut i = issue("a");
        assert_eq!(state_label(&i), "NEW");
        i.status = "resolved".into();
        assert_eq!(state_label(&i), "RESOLVED");
        assert_eq!(fit("abcdef", 4), "abc…");
    }

    #[test]
    fn formats_counts() {
        assert_eq!(count(&Value::String("1234".into())), "1.2k");
        assert_eq!(count(&serde_json::json!(84)), "84");
        assert_eq!(count(&Value::Null), "?");
    }
}
