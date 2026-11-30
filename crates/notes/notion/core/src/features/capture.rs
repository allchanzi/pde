//! Quick capture: the writable properties of a data source schema, and the page they create.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::shared::config::Ref;
use crate::shared::notion::{ApiResult, Client};

/// The "no value" choice of select and status fields.
pub const NONE: &str = "(none)";
const WRITABLE: [&str; 10] = [
    "title",
    "rich_text",
    "select",
    "status",
    "multi_select",
    "date",
    "checkbox",
    "number",
    "url",
    "email",
];

/// The form fields map to these properties; the last field is the page body.
#[derive(Clone, Debug)]
pub struct Capture {
    pub target: Ref,
    pub props: Vec<(String, String)>, // (name, type)
}

impl Capture {
    /// Writable properties (title first, rest in schema order) and the skipped ones as `Name (type)`.
    pub fn new(schema: &Value, target: Ref) -> (Self, Vec<String>) {
        let props = schema.as_object().cloned().unwrap_or_default();
        let mut writable: Vec<(String, String)> = props
            .iter()
            .filter_map(|(n, p)| Some((n.clone(), p["type"].as_str()?.to_owned())))
            .filter(|(_, t)| WRITABLE.contains(&t.as_str()))
            .collect();
        writable.sort_by_key(|(_, t)| t != "title"); // title first, rest in schema order
        let skipped: Vec<String> = props
            .iter()
            .filter(|(n, _)| !writable.iter().any(|(w, _)| w == *n))
            .map(|(n, p)| format!("{n} ({})", p["type"].as_str().unwrap_or("?")))
            .collect();
        (
            Self {
                target,
                props: writable,
            },
            skipped,
        )
    }

    /// [`Capture::payload`] from values by property name; unknown names are an error.
    pub fn payload_named(
        &self,
        values: &BTreeMap<String, String>,
        body: &str,
    ) -> Result<Value, String> {
        if let Some(name) = values
            .keys()
            .find(|n| !self.props.iter().any(|(p, _)| p == *n))
        {
            return Err(format!("{name}: not a writable property"));
        }
        self.payload(|i| match self.props.get(i) {
            Some((name, _)) => values.get(name).cloned().unwrap_or_default(),
            None => body.to_owned(),
        })
    }

    /// Body of `POST /v1/pages`, or the first invalid field.
    /// `value(i)` is field `i` in `props` order, then the body at `props.len()`.
    pub fn payload(&self, value: impl Fn(usize) -> String) -> Result<Value, String> {
        let mut properties = Map::new();
        for (i, (name, kind)) in self.props.iter().enumerate() {
            let raw = value(i);
            let value = raw.trim();
            let text = |v: &str| json!([{ "type": "text", "text": { "content": v } }]);
            let prop = match kind.as_str() {
                "title" if value.is_empty() => return Err(format!("{name} is required")),
                "title" => json!({ "title": text(value) }),
                _ if value.is_empty() || value == NONE => continue,
                "rich_text" => json!({ "rich_text": text(value) }),
                "select" | "status" => json!({ (kind.as_str()): { "name": value } }),
                "multi_select" => {
                    json!({ "multi_select": value.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| json!({ "name": s })).collect::<Vec<_>>() })
                }
                "date" if !is_date(value) => return Err(format!("{name}: use YYYY-MM-DD")),
                "date" => json!({ "date": { "start": value } }),
                "checkbox" => json!({ "checkbox": value == "Yes" }),
                "number" => {
                    json!({ "number": value.parse::<f64>().map_err(|_| format!("{name}: not a number"))? })
                }
                "url" | "email" => json!({ (kind.as_str()): value }),
                _ => continue,
            };
            properties.insert(name.clone(), prop);
        }
        let mut body = json!({ "parent": { "type": "data_source_id", "data_source_id": self.target.id }, "properties": properties });
        let text = value(self.props.len());
        if !text.trim().is_empty() {
            body["children"] = json!([{ "object": "block", "type": "paragraph", "paragraph": { "rich_text": [{ "type": "text", "text": { "content": text.trim() } }] } }]);
        }
        Ok(body)
    }
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// The data source object: title, properties (the schema) and more.
pub fn data_source(c: &Client, id: &str) -> ApiResult<Value> {
    c.get(&format!("/data_sources/{id}"), &[])
}

/// Creates the page built by [`Capture::payload`].
pub fn create(c: &Client, body: &Value) -> ApiResult<Value> {
    c.post("/pages", body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_page_from_named_values() {
        let schema = json!({"Name": {"type": "title", "title": {}}, "Done": {"type": "checkbox", "checkbox": {}}, "Owner": {"type": "people", "people": {}}});
        let target = Ref {
            id: "ds1".into(),
            title: "Tasks".into(),
            data_source: true,
        };
        let (capture, skipped) = Capture::new(&schema, target);
        assert_eq!(skipped, ["Owner (people)"]);
        let mut values = BTreeMap::from([
            ("Name".to_owned(), "Write".to_owned()),
            ("Done".to_owned(), "Yes".to_owned()),
        ]);
        let body = capture.payload_named(&values, "text").unwrap();
        assert_eq!(body["properties"]["Done"]["checkbox"], true);
        assert_eq!(
            body["children"][0]["paragraph"]["rich_text"][0]["text"]["content"],
            "text"
        );
        values.insert("Owner".into(), "x".into());
        assert_eq!(
            capture.payload_named(&values, "").unwrap_err(),
            "Owner: not a writable property"
        );
    }
}
