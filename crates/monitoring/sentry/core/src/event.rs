//! One Sentry event, parsed into stack frames, breadcrumbs, tags and context.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::context::org_base;
use crate::sentry::{ApiResult, Client, Org};

#[derive(Clone, Debug, Serialize)]
pub struct Frame {
    pub file: String,
    pub function: String,
    pub line: Option<u64>,
    pub in_app: bool,
    pub context: Vec<(u64, String)>,
    pub local: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EventView {
    pub id: String,
    pub title: String,
    pub meta: String,
    pub frames: Vec<Frame>,
    pub breadcrumbs: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub context: Vec<(String, String)>,
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// How to find frames on disk: configured prefixes first, then the git root.
pub struct Locator<'a> {
    pub mappings: &'a [(String, String)],
    pub root: Option<&'a Path>,
}

impl Locator<'_> {
    pub fn find(
        &self,
        abs: Option<&str>,
        file: &str,
        exists: &dyn Fn(&Path) -> bool,
    ) -> Option<PathBuf> {
        for (prefix, local) in self.mappings {
            if let Some(rest) = abs.and_then(|a| a.strip_prefix(prefix.as_str())) {
                let path = Path::new(local).join(rest.trim_start_matches('/'));
                if exists(&path) {
                    return Some(path);
                }
            }
        }
        let root = self.root?;
        for candidate in [abs, Some(file)].into_iter().flatten() {
            let mut cleaned = candidate;
            for prefix in ["webpack://", "app:///", "app://", "file://"] {
                cleaned = cleaned.strip_prefix(prefix).unwrap_or(cleaned);
            }
            // Try ever shorter suffixes: /srv/app/src/x.py -> src/x.py, which matches a checkout.
            let parts: Vec<&str> = cleaned
                .split('/')
                .filter(|p| !p.is_empty() && *p != ".")
                .collect();
            for start in 0..parts.len() {
                let path = root.join(parts[start..].join("/"));
                if exists(&path) {
                    return Some(path);
                }
            }
        }
        None
    }
}

pub fn parse(event: &Value, locator: &Locator, exists: &dyn Fn(&Path) -> bool) -> EventView {
    let entries = event["entries"].as_array().cloned().unwrap_or_default();
    let entry = |kind: &str| {
        entries
            .iter()
            .find(|e| e["type"] == kind)
            .map(|e| e["data"].clone())
    };

    let exception = entry("exception").and_then(|d| {
        d["values"].as_array().and_then(|v| {
            v.iter()
                .rev()
                .find(|x| x["stacktrace"].is_object())
                .cloned()
        })
    });
    let stack = exception
        .as_ref()
        .map(|e| e["stacktrace"].clone())
        .or_else(|| {
            entry("threads").and_then(|d| {
                d["values"]
                    .as_array()?
                    .iter()
                    .find(|t| t["crashed"] == true || t["stacktrace"].is_object())
                    .map(|t| t["stacktrace"].clone())
            })
        });
    let title = match &exception {
        Some(e) => format!("{}: {}", text(&e["type"]), text(&e["value"])),
        None => text(&event["title"]),
    };

    let frames = stack
        .and_then(|s| s["frames"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .rev() // most recent call first, as Sentry shows it
        .map(|f| {
            let file = [&f["filename"], &f["absPath"], &f["module"]]
                .into_iter()
                .map(text)
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| "?".into());
            let abs = f["absPath"].as_str();
            Frame {
                local: locator.find(abs, &file, exists),
                file,
                function: text(&f["function"]),
                line: f["lineNo"].as_u64(),
                in_app: f["inApp"] == true,
                context: f["context"]
                    .as_array()
                    .map(|c| {
                        c.iter()
                            .filter_map(|l| Some((l[0].as_u64()?, text(&l[1]))))
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();

    let breadcrumbs = entry("breadcrumbs")
        .and_then(|d| d["values"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(|b| {
            let ts = text(&b["timestamp"]);
            let clock = ts.get(11..19).unwrap_or(&ts).to_owned();
            let message = match text(&b["message"]) {
                m if m.is_empty() => text(&b["data"]),
                m => m,
            };
            format!(
                "{clock} {:<7} {:<14} {message}",
                text(&b["level"]).to_uppercase(),
                text(&b["category"])
            )
        })
        .collect();

    let tags = event["tags"]
        .as_array()
        .map(|t| {
            t.iter()
                .map(|t| (text(&t["key"]), text(&t["value"])))
                .collect()
        })
        .unwrap_or_default();

    let mut context = Vec::new();
    for (name, value) in [("user", &event["user"]), ("sdk", &event["sdk"])] {
        flatten(name, value, &mut context);
    }
    if let Some(contexts) = event["contexts"].as_object() {
        for (name, value) in contexts {
            flatten(name, value, &mut context);
        }
    }

    let release = match &event["release"] {
        Value::Object(r) => r.get("version").map(text).unwrap_or_default(),
        other => text(other),
    };
    let tag = |key: &str| {
        event["tags"]
            .as_array()?
            .iter()
            .find(|t| t["key"] == key)
            .map(|t| text(&t["value"]))
    };
    let meta = [
        Some(
            text(&event["dateCreated"])
                .replace('T', " ")
                .chars()
                .take(19)
                .collect::<String>(),
        ),
        (!release.is_empty()).then(|| format!("release {release}")),
        tag("environment"),
        tag("browser"),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" - ");

    EventView {
        id: text(&event["eventID"]),
        title,
        meta,
        frames,
        breadcrumbs,
        tags,
        context,
    }
}

fn flatten(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter().filter(|(k, _)| k.as_str() != "type") {
                flatten(&format!("{prefix}.{key}"), v, out);
            }
        }
        Value::Null => {}
        other => out.push((prefix.to_owned(), text(other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_prefix_wins_over_git_root() {
        let mappings = vec![("/app/".to_owned(), "/srv/checkout".to_owned())];
        let locator = Locator {
            mappings: &mappings,
            root: Some(Path::new("/code/shop")),
        };
        let found = locator.find(Some("/app/src/x.py"), "src/x.py", &|_| true);
        assert_eq!(found.as_deref(), Some(Path::new("/srv/checkout/src/x.py")));
        let none = Locator {
            mappings: &[],
            root: None,
        }
        .find(Some("/app/x"), "x", &|_| true);
        assert!(none.is_none());
    }
}

/// Newest event of an issue, raw; parse it with [`parse`].
pub fn latest(c: &Client, host: &str, org: &Org, issue: &str) -> ApiResult<Value> {
    let url = format!(
        "{}/api/0/organizations/{}/issues/{issue}/events/latest/",
        org_base(org, host),
        org.slug
    );
    c.get(&url, &[]).map(|(v, _)| v)
}

pub fn get(c: &Client, host: &str, org: &Org, project: &str, id: &str) -> ApiResult<Value> {
    let url = format!(
        "{}/api/0/projects/{}/{project}/events/{id}/",
        org_base(org, host),
        org.slug
    );
    c.get(&url, &[]).map(|(v, _)| v)
}

/// (event id, date) of an issue's events, newest first.
pub fn ids(c: &Client, host: &str, org: &Org, issue: &str) -> ApiResult<Vec<(String, String)>> {
    let url = format!(
        "{}/api/0/organizations/{}/issues/{issue}/events/",
        org_base(org, host),
        org.slug
    );
    // shortcut: newest 100 events only; J stops at the end of that page.
    c.get(&url, &[]).map(|(v, _)| {
        v.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| {
                        let id = e["eventID"]
                            .as_str()
                            .or(e["id"].as_str())
                            .unwrap_or_default()
                            .to_owned();
                        (id, e["dateCreated"].as_str().unwrap_or_default().to_owned())
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// What opening an issue reports as each request finishes.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Event(EventView),
    EventIds(Vec<(String, String)>),
}

/// Opening an issue: its newest event, then the list of its events.
pub fn open(
    c: &Client,
    host: &str,
    org: &Org,
    issue: &str,
    locator: &Locator,
    mut emit: impl FnMut(Progress),
) -> ApiResult<()> {
    let value = latest(c, host, org, issue)?;
    emit(Progress::Event(parse(&value, locator, &|p| p.is_file())));
    emit(Progress::EventIds(ids(c, host, org, issue)?));
    Ok(())
}
