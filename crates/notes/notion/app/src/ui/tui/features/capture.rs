//! Quick capture form generated from a data source schema.

use serde_json::Value;

pub use notion_core::features::capture::*;

use notion_core::shared::config::Ref;

use crate::ui::tui::shared::form::{Field, Form};

pub fn form(schema: &Value, target: Ref) -> (Form, Capture) {
    let props = schema.as_object().cloned().unwrap_or_default();
    let (capture, skipped) = Capture::new(schema, target);

    let mut fields: Vec<Field> = capture
        .props
        .iter()
        .map(|(name, kind)| match kind.as_str() {
            "select" | "status" => {
                let mut options = vec![NONE.to_owned()];
                options.extend(
                    props[name][kind.as_str()]["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|o| o["name"].as_str().map(str::to_owned)),
                );
                Field::choice(name.clone(), options, NONE)
            }
            "checkbox" => Field::choice(name.clone(), vec!["No".into(), "Yes".into()], "No"),
            "date" => Field::text(format!("{name} (YYYY-MM-DD)"), ""),
            "multi_select" => Field::text(format!("{name} (a, b)"), ""),
            _ => Field::text(name.clone(), ""),
        })
        .collect();
    fields.push(Field::text("Body", ""));
    let mut form = Form::new(
        format!("Add to {}", capture.target.title),
        format!("{} (data source)", capture.target.title),
        fields,
        vec!["Cancel", "Create", "Create and open"],
    )
    .guard_dirty();
    if !skipped.is_empty() {
        form.note = format!("Edit on web: {}", skipped.join(", "));
    }
    (form, capture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "Name": {"type": "title", "title": {}},
            "Status": {"type": "status", "status": {"options": [{"name": "TODO"}, {"name": "Done"}]}},
            "Due": {"type": "date", "date": {}},
            "Owner": {"type": "people", "people": {}}
        })
    }

    fn type_text(form: &mut Form, text: &str) {
        for c in text.chars() {
            form.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    }

    #[test]
    fn builds_page_from_schema() {
        let (mut form, capture) = form(
            &schema(),
            Ref {
                id: "ds1".into(),
                title: "Tasks".into(),
                data_source: true,
            },
        );
        assert_eq!(form.fields[0].label, "Name");
        assert!(form.note.contains("Owner (people)"));
        assert_eq!(
            capture.payload(|i| form.value(i)).unwrap_err(),
            "Name is required"
        );
        type_text(&mut form, "Check q /j quota");
        let body = capture.payload(|i| form.value(i)).unwrap();
        assert_eq!(body["parent"]["data_source_id"], "ds1");
        assert_eq!(
            body["properties"]["Name"]["title"][0]["text"]["content"],
            "Check q /j quota"
        );
        assert!(body["properties"].get("Status").is_none());
        let due = capture.props.iter().position(|(n, _)| n == "Due").unwrap();
        form.fields[due] = Field::text("Due", "26.11.2026");
        assert_eq!(
            capture.payload(|i| form.value(i)).unwrap_err(),
            "Due: use YYYY-MM-DD"
        );
    }
}
