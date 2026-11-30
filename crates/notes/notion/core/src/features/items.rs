//! Items: rows of a data source, child pages of a page or search results, and their filters.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::shared::config::Ref;
use crate::shared::notion::{ApiError, ApiResult, Client, page as results, title, with_cursor};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Container {
    Search(String),
    Workspace,
    DataSources,
    DataSource(Ref),
    Children(Ref),
}

impl Container {
    /// From a kind name (`search`, `workspace`, `data-sources`, `data-source`, `children`) and its
    /// query or id, as the CLI and API take it. Ids stand in for titles until something loads them.
    pub fn from_kind(kind: &str, arg: Option<String>) -> Result<Self, String> {
        let r = |arg: Option<String>| {
            let id = arg
                .filter(|a| !a.trim().is_empty())
                .ok_or(format!("{kind} needs an id"))?;
            Ok(Ref {
                id: id.clone(),
                title: id,
                data_source: kind == "data-source",
            })
        };
        match kind {
            "search" => Ok(Self::Search(arg.unwrap_or_default())),
            "workspace" => Ok(Self::Workspace),
            "data-sources" => Ok(Self::DataSources),
            "data-source" => r(arg).map(Self::DataSource),
            "children" => r(arg).map(Self::Children),
            _ => Err(format!(
                "unknown kind {kind:?}: search, workspace, data-sources, data-source, children"
            )),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Search(q) => format!("Search: {q}"),
            Self::Workspace => "Workspace".into(),
            Self::DataSources => "Data sources".into(),
            Self::DataSource(r) => format!("{} - data source", r.title),
            Self::Children(r) => format!("{} - pages", r.title),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// Data source, or a child database still to be resolved to one.
    pub data_source: bool,
    pub database: bool,
    pub url: String,
    pub object: Value,
}

impl Item {
    pub fn from_object(object: Value) -> Self {
        let is_ds = object["object"] == "data_source";
        let mut t = title(&object);
        if t.is_empty() {
            t = "Untitled".into();
        }
        Self {
            id: object["id"].as_str().unwrap_or_default().to_owned(),
            title: t,
            data_source: is_ds,
            database: false,
            url: object["url"].as_str().unwrap_or_default().to_owned(),
            object,
        }
    }

    /// `child_page` / `child_database` block of a page's children.
    pub fn from_child_block(block: &Value) -> Option<Self> {
        let kind = block["type"].as_str()?;
        let (database, title) = match kind {
            "child_page" => (false, block["child_page"]["title"].as_str()?),
            "child_database" => (true, block["child_database"]["title"].as_str()?),
            _ => return None,
        };
        Some(Self {
            id: block["id"].as_str()?.to_owned(),
            title: if title.is_empty() {
                "Untitled".into()
            } else {
                title.to_owned()
            },
            data_source: false,
            database,
            url: String::new(),
            object: Value::Null,
        })
    }

    pub fn as_ref(&self) -> Ref {
        Ref {
            id: self.id.clone(),
            title: self.title.clone(),
            data_source: self.data_source,
        }
    }

    pub fn kind(&self) -> &'static str {
        if self.data_source || self.database {
            "DB  "
        } else {
            "PAGE"
        }
    }
}

// ---- operations ---------------------------------------------------------------

/// Items of one page and the cursor of the next.
pub type ItemsPage = (Vec<Item>, Option<String>);

/// One page of a container: the data source schema (when asked for and the container is one) and the items.
pub fn load(
    c: &Client,
    container: Container,
    cursor: Option<String>,
    filter: Value,
    want_schema: bool,
) -> (Option<Value>, ApiResult<ItemsPage>) {
    let to_items = |body: ApiResult<Value>| {
        body.map(|b| {
            let (list, next) = results(&b);
            (
                list.into_iter().map(Item::from_object).collect::<Vec<_>>(),
                next,
            )
        })
    };
    let mut schema = None;
    let res = match container {
        Container::Search(q) => to_items(c.post("/search", &with_cursor(json!({ "query": q, "page_size": 50 }), cursor.as_deref()))),
        Container::DataSources => to_items(c.post("/search", &with_cursor(json!({ "filter": { "property": "object", "value": "data_source" }, "page_size": 100 }), cursor.as_deref()))),
        // shortcut: workspace roots come from one page of search; page through it if workspaces grow past 100 pages.
        Container::Workspace => to_items(c.post("/search", &json!({ "filter": { "property": "object", "value": "page" }, "page_size": 100 })))
            .map(|(items, _)| (items.into_iter().filter(|i| i.object["parent"]["type"] == "workspace").collect(), None)),
        Container::Children(r) => {
            let query = [("page_size", "100".to_owned())].into_iter().chain(cursor.map(|c| ("start_cursor", c))).collect::<Vec<_>>();
            c.get(&format!("/blocks/{}/children", r.id), &query).map(|b| {
                let (list, next) = results(&b);
                (list.iter().filter_map(Item::from_child_block).collect(), next)
            })
        }
        Container::DataSource(r) => {
            let ds = if want_schema { c.get(&format!("/data_sources/{}", r.id), &[]).map(Some) } else { Ok(None) };
            match ds {
                Err(e) => Err(e),
                Ok(ds) => {
                    schema = ds.map(|d| d["properties"].clone());
                    let mut body = with_cursor(filter, cursor.as_deref());
                    body["page_size"] = json!(50);
                    to_items(c.post(&format!("/data_sources/{}/query", r.id), &body))
                }
            }
        }
    };
    (schema, res)
}

/// Progress of [`load_all`].
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// One page of results; `schema` comes with the first page of a data source.
    Page {
        items: Vec<Item>,
        schema: Option<Value>,
    },
}

/// Every page of a container, reported page by page (the TUI's "Load more" until the end).
pub fn load_all(
    c: &Client,
    container: Container,
    filter: Value,
    mut on: impl FnMut(Event),
) -> ApiResult<()> {
    let mut cursor = None;
    let mut want_schema = true;
    loop {
        let (schema, res) = load(c, container.clone(), cursor, filter.clone(), want_schema);
        let (items, next) = res?;
        want_schema = false;
        on(Event::Page { items, schema });
        match next {
            Some(next) => cursor = Some(next),
            None => return Ok(()),
        }
    }
}

/// The first data source of a database.
pub fn resolve_database(c: &Client, id: &str, title: &str) -> ApiResult<Ref> {
    c.get(&format!("/databases/{id}"), &[]).and_then(|db| {
        let source = db["data_sources"]
            .as_array()
            .and_then(|a| a.first())
            .cloned()
            .ok_or(ApiError::Status(200, "database has no data source".into()))?;
        let name = source["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(title)
            .to_owned();
        Ok(Ref {
            id: source["id"].as_str().unwrap_or_default().to_owned(),
            title: name,
            data_source: true,
        })
    })
}

/// A page or data source by id, as the reference pins and the Inbox store.
pub fn lookup(c: &Client, id: &str, data_source: bool) -> ApiResult<Ref> {
    let path = if data_source { "data_sources" } else { "pages" };
    let item = Item::from_object(c.get(&format!("/{path}/{id}"), &[])?);
    Ok(item.as_ref())
}

/// Flips a checkbox property, unless Notion's last edit differs from `edited` (what the caller saw).
pub fn toggle_checkbox(
    c: &Client,
    id: &str,
    property: &str,
    checked: bool,
    edited: &Value,
) -> ApiResult<Value> {
    c.get(&format!("/pages/{id}"), &[]).and_then(|now| {
        if now["last_edited_time"] != *edited {
            return Err(ApiError::Conflict);
        }
        c.patch(
            &format!("/pages/{id}"),
            &json!({ "properties": { (property): { "checkbox": !checked } } }),
        )
    })
}

// ---- filters ----------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub property: String,
    pub kind: String,
    pub op: String,
    pub value: String,
}

/// shortcut: two conditions at most; add a condition list when someone needs three.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub conditions: Vec<Condition>,
    pub or: bool,
    pub sort: Option<(String, bool)>, // (property, ascending)
}

pub fn operators(kind: &str) -> &'static [&'static str] {
    match kind {
        "title" | "rich_text" | "url" | "email" | "phone_number" => &[
            "contains",
            "does_not_contain",
            "equals",
            "is_empty",
            "is_not_empty",
        ],
        "number" => &[
            "equals",
            "greater_than",
            "less_than",
            "is_empty",
            "is_not_empty",
        ],
        "select" | "status" => &["equals", "does_not_equal", "is_empty", "is_not_empty"],
        "multi_select" => &["contains", "does_not_contain", "is_empty", "is_not_empty"],
        "checkbox" => &["equals", "does_not_equal"],
        "date" | "created_time" | "last_edited_time" => &[
            "on_or_after",
            "on_or_before",
            "equals",
            "past_week",
            "next_week",
            "is_empty",
            "is_not_empty",
        ],
        _ => &["is_empty", "is_not_empty"],
    }
}

pub fn needs_value(op: &str) -> bool {
    !matches!(op, "is_empty" | "is_not_empty" | "past_week" | "next_week")
}

impl Condition {
    pub fn to_json(&self) -> Result<Value, String> {
        let value = match self.op.as_str() {
            "is_empty" | "is_not_empty" => json!(true),
            "past_week" | "next_week" => json!({}),
            _ if self.kind == "number" => json!(
                self.value
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| format!("{}: not a number", self.property))?
            ),
            _ if self.kind == "checkbox" => json!(matches!(
                self.value.trim().to_lowercase().as_str(),
                "true" | "yes" | "x" | "1"
            )),
            _ if self.value.trim().is_empty() => {
                return Err(format!("{}: value is required", self.property));
            }
            _ => json!(self.value.trim()),
        };
        Ok(
            json!({ "property": self.property, (self.kind.as_str()): { (self.op.as_str()): value } }),
        )
    }

    pub fn describe(&self) -> String {
        let op = self.op.replace('_', " ");
        if needs_value(&self.op) {
            format!("{} {op} {}", self.property, self.value.trim())
        } else {
            format!("{} {op}", self.property)
        }
    }
}

impl Filter {
    /// The `filter` and `sorts` of a data source query.
    pub fn to_json(&self) -> Result<Value, String> {
        let mut body = json!({});
        let conditions = self
            .conditions
            .iter()
            .map(Condition::to_json)
            .collect::<Result<Vec<_>, _>>()?;
        match conditions.len() {
            0 => {}
            1 => body["filter"] = conditions[0].clone(),
            _ => body["filter"] = json!({ (if self.or { "or" } else { "and" }): conditions }),
        }
        if let Some((property, ascending)) = &self.sort {
            body["sorts"] = json!([{ "property": property, "direction": if *ascending { "ascending" } else { "descending" } }]);
        }
        Ok(body)
    }

    pub fn describe(&self) -> String {
        let join = if self.or { " · or " } else { " · " };
        let mut out = self
            .conditions
            .iter()
            .map(Condition::describe)
            .collect::<Vec<_>>()
            .join(join);
        if let Some((p, asc)) = &self.sort {
            out.push_str(&format!(
                "{}sort {p} {}",
                if out.is_empty() { "" } else { " - " },
                if *asc { "asc" } else { "desc" }
            ));
        }
        if out.is_empty() {
            "No filter".into()
        } else {
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(property: &str, kind: &str, op: &str, value: &str) -> Condition {
        Condition {
            property: property.into(),
            kind: kind.into(),
            op: op.into(),
            value: value.into(),
        }
    }

    #[test]
    fn builds_notion_filters() {
        let filter = Filter {
            conditions: vec![
                cond("Status", "status", "does_not_equal", "Done"),
                cond("Due", "date", "past_week", ""),
            ],
            or: false,
            sort: Some(("Due".into(), true)),
        };
        let body = filter.to_json().unwrap();
        assert_eq!(
            body["filter"]["and"][0],
            json!({"property": "Status", "status": {"does_not_equal": "Done"}})
        );
        assert_eq!(
            body["filter"]["and"][1],
            json!({"property": "Due", "date": {"past_week": {}}})
        );
        assert_eq!(body["sorts"][0]["direction"], "ascending");
        assert_eq!(
            filter.describe(),
            "Status does not equal Done · Due past week - sort Due asc"
        );
        assert!(cond("Points", "number", "equals", "x").to_json().is_err());
        assert!(cond("Name", "title", "contains", " ").to_json().is_err());
    }

    #[test]
    fn containers_from_kind() {
        assert_eq!(
            Container::from_kind("workspace", None),
            Ok(Container::Workspace)
        );
        assert!(
            matches!(Container::from_kind("data-source", Some("d".into())), Ok(Container::DataSource(r)) if r.data_source)
        );
        assert!(Container::from_kind("children", None).is_err());
        assert!(Container::from_kind("nope", None).is_err());
    }

    #[test]
    fn child_blocks_become_items() {
        let page = json!({"id": "p1", "type": "child_page", "child_page": {"title": "Draft"}});
        let db = json!({"id": "d1", "type": "child_database", "child_database": {"title": ""}});
        assert_eq!(Item::from_child_block(&page).unwrap().kind(), "PAGE");
        let db = Item::from_child_block(&db).unwrap();
        assert!(db.database && db.title == "Untitled");
        assert!(Item::from_child_block(&json!({"id": "x", "type": "paragraph"})).is_none());
    }
}
