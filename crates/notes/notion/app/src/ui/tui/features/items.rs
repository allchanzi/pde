//! `[2] Items` screen state: the loaded rows, cursor, filter and row text.

use serde_json::Value;

pub use notion_core::features::items::*;
use notion_core::shared::notion::property_text;

use crate::ui::tui::shared::list::Cursor;

#[derive(Default)]
pub struct Items {
    pub container: Option<Container>,
    pub stack: Vec<(Container, usize, Filter)>,
    pub items: Vec<Item>,
    pub next: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
    pub seq: u64,
    /// Data source properties, when the container is one.
    pub schema: Option<Value>,
    pub filter: Filter,
    pub stale: Vec<String>, // ids that no longer match the filter after an edit
}

impl Items {
    pub fn len(&self) -> usize {
        self.items.len() + usize::from(self.next.is_some())
    }

    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.cursor.index)
    }

    pub fn on_more_row(&self) -> bool {
        self.next.is_some() && self.cursor.index == self.items.len()
    }

    pub fn set(&mut self, items: Vec<Item>, next: Option<String>, append: bool) {
        if append {
            let first = self.items.len();
            self.items.extend(items);
            self.cursor.index = first;
        } else {
            let kept = self.current().map(|i| i.id.clone());
            let old = self.cursor.index;
            self.items = items;
            self.cursor.index = kept
                .and_then(|id| self.items.iter().position(|i| i.id == id))
                .unwrap_or(old);
        }
        self.next = next;
        self.stale.clear();
        self.cursor.clamp(self.len());
    }

    /// Up to three schema columns: status/select, date, people.
    pub fn columns(&self) -> Vec<String> {
        let Some(schema) = self.schema.as_ref().and_then(Value::as_object) else {
            return Vec::new();
        };
        let first = |kinds: &[&str]| {
            schema
                .iter()
                .find(|(_, p)| kinds.contains(&p["type"].as_str().unwrap_or_default()))
                .map(|(n, _)| n.clone())
        };
        [
            first(&["status", "select"]),
            first(&["date"]),
            first(&["people"]),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn checkbox_columns(&self) -> Vec<String> {
        self.schema
            .as_ref()
            .and_then(Value::as_object)
            .map(|s| {
                s.iter()
                    .filter(|(_, p)| p["type"] == "checkbox")
                    .map(|(n, _)| n.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn row_text(&self, index: usize, width: usize) -> String {
        let Some(item) = self.items.get(index) else {
            return "[Enter] Load more".into();
        };
        let columns = self.columns();
        let stale = if self.stale.contains(&item.id) {
            "  NO LONGER MATCHES"
        } else {
            ""
        };
        // The checkbox that `x` writes is always visible, so the target is never a guess.
        let checkbox = match self.checkbox_columns().as_slice() {
            [name] if matches!(self.container, Some(Container::DataSource(_))) => {
                let on = item.object["properties"][name.as_str()]["checkbox"] == true;
                match (on, tuikit::Theme::get().ascii) {
                    (true, false) => "☑ ",
                    (false, false) => "☐ ",
                    (true, true) => "[x] ",
                    (false, true) => "[ ] ",
                }
            }
            _ => "",
        };
        if matches!(self.container, Some(Container::DataSource(_))) && !columns.is_empty() {
            let props = &item.object["properties"];
            let status = columns.first().filter(|c| {
                matches!(
                    props[c.as_str()]["type"].as_str(),
                    Some("status" | "select")
                )
            });
            let lead = status
                .map(|c| format!("{:<9} ", fit(&property_text(&props[c.as_str()]), 9)))
                .unwrap_or_default();
            // Narrow panels keep status and title; the other columns return from 60 cells.
            let shown = if width < 60 { 0 } else { columns.len() };
            let rest: Vec<String> = columns
                .iter()
                .take(shown)
                .skip(usize::from(status.is_some()))
                .map(|c| format!("{:<10}", fit(&property_text(&props[c.as_str()]), 10)))
                .collect();
            let tail = format!("  {}{stale}", rest.join(" "));
            let room = width.saturating_sub(
                checkbox.chars().count() + lead.chars().count() + tail.chars().count(),
            );
            return format!("{checkbox}{lead}{}{tail}", fit(&item.title, room));
        }
        let parent = match &self.container {
            Some(Container::Search(_)) => parent_label(&item.object),
            _ => String::new(),
        };
        let room = width
            .saturating_sub(6 + checkbox.chars().count() + parent.chars().count() + stale.len());
        format!(
            "{checkbox}{}  {}{parent}{stale}",
            item.kind(),
            fit(&item.title, room)
        )
    }
}

fn parent_label(object: &Value) -> String {
    match object["parent"]["type"].as_str() {
        Some("workspace") => "  workspace".into(),
        Some("data_source_id" | "database_id") => "  in data source".into(),
        Some("page_id") => "  in page".into(),
        _ => String::new(),
    }
}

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
