//! `[3] Page` screen state: rendered preview text, or the page's blocks as a list.

use serde_json::Value;

pub use notion_core::features::page::*;

use crate::ui::tui::shared::list::Cursor;

/// What a row is: a block (selectable in blocks mode) or a continuation line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Block(usize),
    More,
    None,
}

pub struct Row {
    pub text: String,
    pub target: Target,
    pub muted: bool,
}

pub struct Page {
    pub id: String,
    pub title: String,
    pub url: String,
    pub props: String,
    pub blocks: Vec<Block>,
    pub next: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
    pub seq: u64,
    pub blocks_mode: bool,
}

impl Page {
    pub fn new(id: String, title: String, url: String, object: &Value, seq: u64) -> Self {
        Self {
            id,
            title,
            url,
            props: props_line(object),
            blocks: Vec::new(),
            next: None,
            loading: true,
            error: None,
            cursor: Cursor::default(),
            seq,
            blocks_mode: false,
        }
    }

    pub fn set_blocks(&mut self, children: Vec<Value>, next: Option<String>, append: bool) {
        if !append {
            self.blocks.clear();
        }
        self.blocks
            .extend(children.iter().map(|b| parse_block(b, 0)));
        self.next = next;
        self.loading = false;
        self.error = None;
        self.snap();
    }

    /// Insert children right after their parent, one level deeper.
    pub fn insert_children(&mut self, parent: &str, children: Vec<Value>) {
        let Some(at) = self.blocks.iter().position(|b| b.id == parent) else {
            return;
        };
        let depth = self.blocks[at].depth + 1;
        self.blocks[at].expanded = true;
        let parsed: Vec<Block> = children.iter().map(|c| parse_block(c, depth)).collect();
        self.blocks.splice(at + 1..at + 1, parsed);
    }

    pub fn collapse(&mut self, index: usize) {
        let depth = self.blocks[index].depth;
        let end = (index + 1..self.blocks.len())
            .find(|&i| self.blocks[i].depth <= depth)
            .unwrap_or(self.blocks.len());
        self.blocks.drain(index + 1..end);
        self.blocks[index].expanded = false;
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if !self.props.is_empty() {
            rows.push(Row {
                text: self.props.clone(),
                target: Target::None,
                muted: true,
            });
            rows.push(Row {
                text: String::new(),
                target: Target::None,
                muted: false,
            });
        }
        if let Some(error) = &self.error {
            rows.push(Row {
                text: error.clone(),
                target: Target::None,
                muted: false,
            });
        } else if self.loading && self.blocks.is_empty() {
            rows.push(Row {
                text: "Loading page…".into(),
                target: Target::None,
                muted: true,
            });
        } else if self.blocks.is_empty() {
            rows.push(Row {
                text: "Empty page".into(),
                target: Target::None,
                muted: true,
            });
        }
        for (i, b) in self.blocks.iter().enumerate() {
            let indent = "  ".repeat(b.depth);
            let fold = match (b.has_children, b.expanded) {
                (true, true) => "[-] ",
                (true, false) => "[+] ",
                _ => "",
            };
            let text = if self.blocks_mode {
                let flag = if b.read_only {
                    "  READ ONLY"
                } else if b.rich {
                    "  RICH"
                } else {
                    ""
                };
                format!("{indent}{:<5} {fold}{}{flag}", b.label, b.text)
            } else {
                format!("{indent}{fold}{}", b.text)
            };
            rows.push(Row {
                text,
                target: Target::Block(i),
                muted: b.kind == "divider",
            });
            let pad = if self.blocks_mode { 6 } else { 2 };
            rows.extend(b.extra.iter().map(|l| Row {
                text: format!("{indent}{}{l}", " ".repeat(pad)),
                target: Target::None,
                muted: b.kind == "code",
            }));
        }
        if self.next.is_some() {
            rows.push(Row {
                text: "[Enter] Load more blocks".into(),
                target: Target::More,
                muted: true,
            });
        }
        rows
    }

    pub fn current(&self) -> Target {
        self.rows()
            .get(self.cursor.index)
            .map_or(Target::None, |r| r.target)
    }

    pub fn block(&self) -> Option<&Block> {
        match self.current() {
            Target::Block(i) => self.blocks.get(i),
            _ => None,
        }
    }

    /// In blocks mode the cursor visits blocks only; in preview it scrolls every row.
    pub fn nav(&mut self, nav: tuikit::Nav) {
        let rows = self.rows();
        if !self.blocks_mode {
            self.cursor.nav(nav, rows.len());
            return;
        }
        let selectable: Vec<usize> = (0..rows.len())
            .filter(|&i| rows[i].target != Target::None)
            .collect();
        if selectable.is_empty() {
            return;
        }
        let pos = selectable
            .iter()
            .position(|&i| i >= self.cursor.index)
            .unwrap_or(selectable.len() - 1);
        let mut probe = Cursor::default();
        probe.index = pos;
        probe.nav(nav, selectable.len());
        self.cursor.index = selectable[probe.index];
    }

    pub fn snap(&mut self) {
        if !self.blocks_mode {
            return;
        }
        let rows = self.rows();
        if rows
            .get(self.cursor.index)
            .is_some_and(|r| r.target != Target::None)
        {
            return;
        }
        if let Some(i) = (self.cursor.index..rows.len())
            .chain((0..self.cursor.index).rev())
            .find(|&i| rows[i].target != Target::None)
        {
            self.cursor.index = i;
        }
    }

    pub fn set_checked(&mut self, block_id: &str, checked: bool, edited: String) {
        if let Some(b) = self.blocks.iter_mut().find(|b| b.id == block_id) {
            b.checked = Some(checked);
            b.text = format!("[{}]{}", if checked { "x" } else { " " }, &b.text[3..]);
            b.last_edited = edited;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(kind: &str, s: &str) -> Value {
        json!({"id": format!("{kind}-{s}"), "type": kind, "has_children": false,
            kind: {"rich_text": [{"type": "text", "plain_text": s, "annotations": {"bold": false, "color": "default"}, "href": null}]}})
    }

    #[test]
    fn renders_blocks_and_expands_children() {
        let mut page = Page::new("p".into(), "T".into(), String::new(), &json!({}), 1);
        let mut toggle = text("toggle", "More");
        toggle["has_children"] = json!(true);
        let mut todo = text("to_do", "Ship");
        todo["to_do"]["checked"] = json!(false);
        page.blocks_mode = true;
        page.set_blocks(
            vec![
                text("heading_2", "Notes"),
                toggle,
                todo,
                json!({"id": "x", "type": "ai_block", "ai_block": {}}),
            ],
            None,
            false,
        );
        let rows: Vec<String> = page.rows().into_iter().map(|r| r.text).collect();
        assert_eq!(rows[0], "H2    ## Notes");
        assert_eq!(rows[1], "TOGG  [+] More");
        assert_eq!(rows[3], "?     [unsupported: ai_block]  READ ONLY");
        page.insert_children("toggle-More", vec![text("paragraph", "inner\nsecond")]);
        let rows: Vec<String> = page.rows().into_iter().map(|r| r.text).collect();
        assert_eq!(rows[2], "  TEXT  inner");
        assert_eq!(rows[3], "        second");
        page.set_checked("to_do-Ship", true, String::new());
        assert_eq!(page.blocks[3].text, "[x] Ship");
        page.collapse(1);
        assert_eq!(page.blocks.len(), 4);
    }
}
