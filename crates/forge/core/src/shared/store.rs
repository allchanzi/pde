//! Local state that survives restarts: pinned and recent repositories, the
//! remembered remote per checkout and explicit provider choices for hosts.
//! Nothing here changes git remotes or gh/glab defaults.
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::identity::{Provider, RepoRef};

const RECENT_LIMIT: usize = 12;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Store {
    pub pinned: Vec<RepoRef>,
    pub recent: Vec<RepoRef>,
    /// Checkout path → chosen remote URL.
    pub checkout_remote: BTreeMap<String, String>,
    /// Host → provider chosen by the user for hosts with unknown names.
    pub host_provider: BTreeMap<String, Provider>,
    /// Local drafts: host/account/repo/object/action → field values.
    pub drafts: BTreeMap<String, BTreeMap<String, String>>,
    /// Writes that were running; still listed after a forced exit.
    pub pending: Vec<PendingOp>,
    /// Image engine chosen explicitly for pulls.
    pub engine: Option<String>,
    /// Repository (`host/path`) → local path created by a clone.
    pub local_paths: BTreeMap<String, String>,
    /// Filter form title -> template name -> field key -> value.
    pub filter_templates: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
}

/// A write that had started; on the next start it is shown as unverified.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingOp {
    pub id: u64,
    pub action: String,
    pub target: String,
    pub started: i64,
}

impl Store {
    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
            })?;
        Some(base.join("gtui").join("state.json"))
    }

    /// A missing or unreadable file gives an empty store; gtui still works.
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no state directory (HOME is not set)")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn touch_recent(&mut self, repo: &RepoRef) {
        self.recent.retain(|r| r != repo);
        self.recent.insert(0, repo.clone());
        self.recent.truncate(RECENT_LIMIT);
    }

    /// Pins or unpins; returns whether the repository is now pinned.
    pub fn toggle_pin(&mut self, repo: &RepoRef) -> bool {
        if self.pinned.contains(repo) {
            self.pinned.retain(|r| r != repo);
            false
        } else {
            self.pinned.push(repo.clone());
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_is_unique_and_bounded() {
        let mut store = Store::default();
        for i in 0..20 {
            store.touch_recent(&RepoRef::new(
                Provider::GitHub,
                "github.com",
                &format!("a/{i}"),
            ));
        }
        let first = RepoRef::new(Provider::GitHub, "github.com", "a/5");
        store.touch_recent(&first);
        assert_eq!(store.recent.len(), RECENT_LIMIT);
        assert_eq!(store.recent[0], first);
        assert_eq!(store.recent.iter().filter(|r| **r == first).count(), 1);
        assert!(store.toggle_pin(&first));
        assert!(!store.toggle_pin(&first));
    }
}
