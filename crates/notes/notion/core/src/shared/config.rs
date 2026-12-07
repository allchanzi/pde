use std::path::PathBuf;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

pub fn dir() -> Option<PathBuf> {
    let base = env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("ntui"))
}

/// `NOTION_TOKEN`, else the `token` file in the config directory, which must be private.
pub fn token() -> anyhow::Result<(String, &'static str)> {
    if let Some(token) = env("NOTION_TOKEN") {
        return Ok((token.trim().to_owned(), "NOTION_TOKEN"));
    }
    let path = dir().context("no config directory")?.join("token");
    let Ok(text) = std::fs::read_to_string(&path) else {
        bail!(
            "No Notion token: set NOTION_TOKEN or write it to {} (chmod 600)",
            path.display()
        );
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)?.permissions().mode();
        if mode & 0o077 != 0 {
            bail!(
                "{} is readable by others (mode {:o}); run chmod 600",
                path.display(),
                mode & 0o777
            );
        }
    }
    Ok((text.trim().to_owned(), "token file"))
}

/// A page or data source remembered locally (Inbox, pins, recent).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ref {
    pub id: String,
    pub title: String,
    pub data_source: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub inbox: Option<Ref>,
    #[serde(default)]
    pub pinned: Vec<Ref>,
    #[serde(default)]
    pub recent: Vec<Ref>,
    /// Data source ID -> what was typed in its quick capture when Esc closed it.
    #[serde(default)]
    pub capture_drafts:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// Data source ID -> filter template name -> field label -> value.
    #[serde(default)]
    pub filter_templates: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    >,
}

/// A broken file is reported, not replaced, so saving cannot wipe it.
pub fn load() -> anyhow::Result<State> {
    let Some(path) = dir().map(|d| d.join("state.json")) else {
        return Ok(State::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("invalid {}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

pub fn save(state: &State) -> anyhow::Result<()> {
    let dir = dir().context("no config directory")?;
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("state.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(state)?)?;
    std::fs::rename(tmp, dir.join("state.json"))?;
    Ok(())
}

impl State {
    /// Most recent first, without duplicates, at most 10.
    pub fn visit(&mut self, item: Ref) {
        self.recent.retain(|r| r.id != item.id);
        self.recent.insert(0, item);
        self.recent.truncate(10);
    }

    /// Returns true when the item is pinned afterwards.
    pub fn toggle_pin(&mut self, item: Ref) -> bool {
        if let Some(i) = self.pinned.iter().position(|r| r.id == item.id) {
            self.pinned.remove(i);
            false
        } else {
            self.pinned.push(item);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str) -> Ref {
        Ref {
            id: id.into(),
            title: id.into(),
            data_source: false,
        }
    }

    #[test]
    fn recent_moves_to_front_and_pins_toggle() {
        let mut s = State::default();
        for id in ["a", "b", "a"] {
            s.visit(r(id));
        }
        assert_eq!(
            s.recent.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(s.toggle_pin(r("a")));
        assert!(!s.toggle_pin(r("a")));
        assert!(s.pinned.is_empty());
    }
}
