//! `[1] Places`: entry points into the workspace, plus local pins and history.

use crate::ui::tui::shared::config::{Ref, State};
use crate::ui::tui::shared::list::Cursor;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Search,
    Inbox,
    Header(&'static str),
    Saved(Ref),
    Workspace,
    DataSources,
}

#[derive(Default)]
pub struct Places {
    pub cursor: Cursor,
}

impl Places {
    pub fn rows(state: &State) -> Vec<Row> {
        let mut rows = vec![
            Row::Search,
            Row::Inbox,
            Row::Workspace,
            Row::DataSources,
            Row::Header("Pinned"),
        ];
        rows.extend(state.pinned.iter().cloned().map(Row::Saved));
        rows.push(Row::Header("Recent"));
        rows.extend(state.recent.iter().cloned().map(Row::Saved));
        rows
    }

    pub fn text(row: &Row, state: &State) -> String {
        match row {
            Row::Search => "Search…".into(),
            Row::Inbox => match &state.inbox {
                Some(inbox) => format!("Inbox: {}", inbox.title),
                None => "Inbox: not set (Space , in a data source)".into(),
            },
            Row::Workspace => "Workspace".into(),
            Row::DataSources => "Data sources".into(),
            Row::Header(name) => {
                let empty = match *name {
                    "Pinned" => state.pinned.is_empty(),
                    _ => state.recent.is_empty(),
                };
                format!("{name}{}", if empty { "  (none)" } else { "" })
            }
            Row::Saved(r) => format!(
                "  {} {}",
                if r.data_source { "DB  " } else { "PAGE" },
                r.title
            ),
        }
    }

    /// Cursor index of a header, for `Space g p` / `Space g r`.
    pub fn header_index(state: &State, name: &str) -> usize {
        Self::rows(state)
            .iter()
            .position(|r| *r == Row::Header(if name == "Pinned" { "Pinned" } else { "Recent" }))
            .unwrap_or(0)
    }
}
