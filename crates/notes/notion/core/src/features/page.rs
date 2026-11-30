//! Page: a page's properties and blocks, and the to-do toggle.

use serde::Serialize;
use serde_json::{Value, json};

use crate::shared::notion::{
    ApiError, ApiResult, Client, is_rich, page as results, plain, property_text,
};

#[derive(Clone, Debug, Serialize)]
pub struct Block {
    pub id: String,
    pub kind: &'static str,
    pub label: &'static str,
    pub text: String,
    pub extra: Vec<String>,
    pub depth: usize,
    pub has_children: bool,
    pub expanded: bool,
    pub rich: bool,
    pub read_only: bool,
    pub checked: Option<bool>,
    pub url: Option<String>,
    /// Page or database a child/link block points to: (id, is_database).
    pub link: Option<(String, bool)>,
    pub last_edited: String,
}

/// Blocks that only open something else, so Enter must not expand them.
fn opens_target(kind: &str) -> bool {
    matches!(kind, "child_page" | "child_database" | "link_to_page")
}

pub fn parse_block(v: &Value, depth: usize) -> Block {
    let kind_text = v["type"].as_str().unwrap_or("unsupported").to_owned();
    let data = &v[kind_text.as_str()];
    let rich = &data["rich_text"];
    let body = plain(rich);
    let mut lines = body.split('\n').map(str::to_owned);
    let first = lines.next().unwrap_or_default();
    let mut extra: Vec<String> = lines.collect();
    let file_url = data["file"]["url"]
        .as_str()
        .or(data["external"]["url"].as_str())
        .map(str::to_owned);
    let caption = plain(&data["caption"]);
    let (kind, label, text): (&'static str, &'static str, String) = match kind_text.as_str() {
        "paragraph" => ("paragraph", "TEXT", first),
        "heading_1" => ("heading_1", "H1", format!("# {first}")),
        "heading_2" => ("heading_2", "H2", format!("## {first}")),
        "heading_3" => ("heading_3", "H3", format!("### {first}")),
        "bulleted_list_item" => ("bulleted_list_item", "BULL", format!("- {first}")),
        "numbered_list_item" => ("numbered_list_item", "NUM", format!("1. {first}")),
        "to_do" => (
            "to_do",
            "TODO",
            format!(
                "[{}] {first}",
                if data["checked"] == true { "x" } else { " " }
            ),
        ),
        "toggle" => ("toggle", "TOGG", first),
        "quote" => ("quote", "QUOT", format!("| {first}")),
        "callout" => (
            "callout",
            "CALL",
            format!("{} {first}", data["icon"]["emoji"].as_str().unwrap_or("!")),
        ),
        "code" => {
            extra = body.split('\n').map(str::to_owned).collect();
            (
                "code",
                "CODE",
                data["language"].as_str().unwrap_or("code").to_owned(),
            )
        }
        "divider" => ("divider", "LINE", "────────".into()),
        "child_page" => (
            "child_page",
            "PAGE",
            format!("> {}", data["title"].as_str().unwrap_or("Untitled")),
        ),
        "child_database" => (
            "child_database",
            "DB",
            format!("> {}", data["title"].as_str().unwrap_or("Untitled")),
        ),
        "link_to_page" => ("link_to_page", "LINK", "> linked page".into()),
        "image" | "file" | "pdf" | "video" | "audio" => {
            ("file", "FILE", format!("[{kind_text}] {caption}"))
        }
        "bookmark" | "embed" | "link_preview" => (
            "bookmark",
            "URL",
            data["url"].as_str().unwrap_or_default().to_owned(),
        ),
        "equation" => (
            "equation",
            "EQ",
            data["expression"].as_str().unwrap_or_default().to_owned(),
        ),
        "table" => (
            "table",
            "TABL",
            format!("[table] {} columns", data["table_width"]),
        ),
        "table_row" => (
            "table_row",
            "ROW",
            data["cells"]
                .as_array()
                .map(|c| c.iter().map(plain).collect::<Vec<_>>().join(" | "))
                .unwrap_or_default(),
        ),
        "column_list" => ("column_list", "COLS", "Columns".into()),
        "column" => ("column", "COL", "Column".into()),
        "synced_block" => ("synced_block", "SYNC", "Synced block".into()),
        "table_of_contents" => ("toc", "TOC", "Table of contents".into()),
        _ => ("unsupported", "?", format!("[unsupported: {kind_text}]")),
    };
    let link = match kind_text.as_str() {
        "child_page" => v["id"].as_str().map(|id| (id.to_owned(), false)),
        "child_database" => v["id"].as_str().map(|id| (id.to_owned(), true)),
        "link_to_page" => data["page_id"]
            .as_str()
            .map(|id| (id.to_owned(), false))
            .or_else(|| data["database_id"].as_str().map(|id| (id.to_owned(), true))),
        _ => None,
    };
    let url = file_url.or_else(|| data["url"].as_str().map(str::to_owned));
    Block {
        id: v["id"].as_str().unwrap_or_default().to_owned(),
        kind,
        label,
        text,
        extra,
        depth,
        has_children: v["has_children"] == true && !opens_target(kind),
        expanded: false,
        rich: is_rich(rich),
        read_only: matches!(kind, "synced_block" | "unsupported" | "toc"),
        checked: (kind == "to_do").then(|| data["checked"] == true),
        url,
        link,
        last_edited: v["last_edited_time"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// `Status TODO | Due 2026-11-24 | Owner Alex` from every non-title property.
pub fn props_line(object: &Value) -> String {
    object["properties"]
        .as_object()
        .map(|p| {
            p.iter()
                .filter(|(_, v)| v["type"] != "title")
                .map(|(k, v)| format!("{k} {}", property_text(v)))
                .take(6)
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .unwrap_or_default()
}

pub fn get(c: &Client, id: &str) -> ApiResult<Value> {
    c.get(&format!("/pages/{id}"), &[])
}

pub fn block(c: &Client, id: &str) -> ApiResult<Block> {
    c.get(&format!("/blocks/{id}"), &[])
        .map(|v| parse_block(&v, 0))
}

/// One page of a block's (or page's) children.
pub fn children(
    c: &Client,
    id: &str,
    cursor: Option<String>,
) -> ApiResult<(Vec<Value>, Option<String>)> {
    let query = [("page_size", "100".to_owned())]
        .into_iter()
        .chain(cursor.map(|c| ("start_cursor", c)))
        .collect::<Vec<_>>();
    c.get(&format!("/blocks/{id}/children"), &query)
        .map(|b| results(&b))
}

/// Checks Notion's last edit first, so a stale screen never overwrites someone's change.
/// Returns the new checked state and last edit time.
pub fn toggle_todo(
    c: &Client,
    id: &str,
    last_edited: &str,
    checked: bool,
) -> ApiResult<(bool, String)> {
    c.get(&format!("/blocks/{id}"), &[]).and_then(|now| {
        if now["last_edited_time"].as_str() != Some(last_edited)
            || now["to_do"]["checked"] != checked
        {
            return Err(ApiError::Conflict);
        }
        let done = c.patch(
            &format!("/blocks/{id}"),
            &json!({ "to_do": { "checked": !checked } }),
        )?;
        Ok((
            !checked,
            done["last_edited_time"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks() {
        let todo = json!({"id": "t", "type": "to_do", "has_children": false, "last_edited_time": "e",
            "to_do": {"checked": true, "rich_text": [{"type": "text", "plain_text": "Ship", "annotations": {"bold": false, "color": "default"}, "href": null}]}});
        let b = parse_block(&todo, 0);
        assert_eq!(
            (b.text.as_str(), b.checked, b.last_edited.as_str()),
            ("[x] Ship", Some(true), "e")
        );
        let link = parse_block(
            &json!({"id": "c", "type": "child_page", "has_children": true, "child_page": {"title": "Sub"}}),
            0,
        );
        assert_eq!(link.link, Some(("c".into(), false)));
        assert!(!link.has_children);
    }
}
