pub use crate::contracts::State;
use crate::{Result, contracts::config::JournalConfig as Config};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub config: Config,
    pub provider_version: String,
    pub started: u64,
    pub updated: u64,
    pub state: State,
    pub exit_code: Option<u32>,
    pub signal: Option<String>,
    pub diagnostic: Option<String>,
    /// Provider conversation this session can be resumed with, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// A past or running session as listed on Home.
#[derive(Clone, Debug)]
pub struct Recent {
    pub config: Config,
    pub updated: u64,
    pub state: State,
    /// Another Fleetui still holds this session's lock.
    pub running: bool,
    resume: Option<String>,
    /// The provider's name for the conversation, when known.
    pub title: Option<String>,
    /// Found in the provider's own history rather than started by Fleetui.
    pub external: bool,
}
impl Recent {
    /// Conversation ID to pass to the provider's resume option, if one is known.
    pub fn resume_id(&self) -> Option<&str> {
        self.resume.as_deref()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn sample(id: &str, cwd: &str, claude: bool, running: bool) -> Self {
        let mut config: Config =
            serde_json::from_str(include_str!("../../../tests/fixtures/legacy-config.json"))
                .unwrap();
        config.cwd = cwd.into();
        config.provider = Some(if claude {
            crate::contracts::provider::Provider::Claude
        } else {
            crate::contracts::provider::Provider::Codex
        });
        Self {
            config,
            updated: now().saturating_sub(7200),
            state: if running {
                State::Running
            } else {
                State::Interrupted
            },
            running,
            resume: Some(format!("conversation-{id}")),
            title: None,
            external: false,
        }
    }
    fn from_record(record: Record, running: bool) -> Self {
        // Some clients take the journal ID as their conversation ID (Claude's --session-id).
        let claude = record
            .config
            .provider
            .is_some_and(|p| p.client().session_id_is_conversation());
        let resume = record
            .conversation
            .or_else(|| record.config.resume.clone())
            .or_else(|| (claude && record.state != State::Failed).then(|| record.id.clone()));
        Self {
            config: record.config,
            updated: record.updated,
            state: record.state,
            running,
            resume,
            title: None,
            external: false,
        }
    }
    pub fn external(base: &Config, conversation: super::history::Conversation) -> Self {
        let mut config = base.clone();
        if config.provider != Some(conversation.provider) {
            config.model = None;
        }
        config.provider = Some(conversation.provider);
        config.cwd = conversation.cwd;
        config.prompt = None;
        config.resume = None;
        Self {
            config,
            updated: conversation.updated,
            state: State::Exited,
            running: false,
            resume: Some(conversation.id),
            title: conversation.title,
            external: true,
        }
    }
}

/// Most recently updated sessions first: running ones and those that can be resumed,
/// one row per conversation.
pub fn recent(directory: &Path, limit: usize) -> Vec<Recent> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut records: Vec<(Record, PathBuf)> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .filter_map(|path| {
            let record = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
            Some((record, path))
        })
        .collect();
    records.sort_by(|a, b| {
        b.0.updated
            .cmp(&a.0.updated)
            .then(b.0.started.cmp(&a.0.started))
    });
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    for (record, path) in records {
        if result.len() == limit {
            break;
        }
        // A lock we cannot take belongs to a live Fleetui (possibly this one).
        let running = record.state.active()
            && lock_file(&path.with_extension("lock"))
                .and_then(|lock| try_lock(&lock))
                .is_ok_and(|locked| !locked);
        let recent = Recent::from_record(record, running);
        let key = recent.resume_id().map(str::to_owned);
        if !recent.running && key.is_none() {
            continue;
        }
        if let Some(key) = key
            && !seen.insert(key)
        {
            continue;
        }
        result.push(recent);
    }
    result
}

pub struct Journal {
    path: PathBuf,
    _lock: File,
    pub record: Record,
}

pub use crate::contracts::{new_id, now};

impl Journal {
    pub fn directory() -> Result<PathBuf> {
        let base = if let Some(path) = std::env::var_os("XDG_STATE_HOME").filter(|s| !s.is_empty())
        {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err("XDG_STATE_HOME must be absolute".into());
            }
            path
        } else {
            PathBuf::from(std::env::var_os("HOME").ok_or("HOME or XDG_STATE_HOME must be set")?)
                .join(".local/state")
        };
        let directory = base.join("fleetui");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        // Refuse shared or substituted state directories; never chmod someone else's data.
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(&directory)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err("fleetui state directory must be owned by you with mode 0700".into());
        }
        Ok(directory)
    }
    pub fn recover(directory: &Path) -> Result<usize> {
        let mut count = 0;
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let lock = lock_file(&path.with_extension("lock"))?;
            if !try_lock(&lock)? {
                continue;
            }
            let mut record: Record = serde_json::from_slice(&fs::read(&path)?)?;
            if record.state.active() {
                record.state = State::Interrupted;
                record.updated = now();
                record.diagnostic = Some("Previous host ended without a final journal update; process identity is not inferred".into());
                save(&path, &record)?;
                count += 1;
            }
        }
        Ok(count)
    }
    pub fn create(directory: &Path, config: Config, version: String) -> Result<Self> {
        let id = new_id()?;
        let path = directory.join(format!("{id}.json"));
        let lock = lock_file(&path.with_extension("lock"))?;
        if !try_lock(&lock)? {
            return Err("session journal is locked".into());
        }
        let journal = Self {
            path,
            _lock: lock,
            record: Record {
                id,
                config,
                provider_version: version,
                started: now(),
                updated: now(),
                state: State::Starting,
                exit_code: None,
                signal: None,
                diagnostic: None,
                conversation: None,
            },
        };
        journal.save()?;
        Ok(journal)
    }
    pub fn save(&self) -> Result<()> {
        save(&self.path, &self.record)
    }
    /// Remember the provider conversation so Home can resume it later.
    pub fn set_conversation(&mut self, id: &str) -> Result<()> {
        if self.record.conversation.as_deref() == Some(id) {
            return Ok(());
        }
        self.record.conversation = Some(id.to_owned());
        self.save()
    }
}
fn lock_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?)
}
fn try_lock(file: &File) -> Result<bool> {
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error.into())
    }
}
fn save(path: &Path, record: &Record) -> Result<()> {
    crate::contracts::atomic_write(path, &serde_json::to_vec_pretty(record)?, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_journal_recovers_and_preserves_config_and_resume_context() {
        let directory = std::env::temp_dir().join(format!("fleetui-legacy-{}", new_id().unwrap()));
        fs::create_dir(&directory).unwrap();
        let fixture = include_bytes!("../../../tests/fixtures/legacy-journal.json");
        let original: serde_json::Value = serde_json::from_slice(fixture).unwrap();
        let path = directory.join("legacy.json");
        fs::write(&path, fixture).unwrap();
        assert_eq!(Journal::recover(&directory).unwrap(), 1);
        let record: Record = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(record.state, State::Interrupted);
        assert_eq!(
            serde_json::to_value(&record.config).unwrap(),
            original["config"]
        );
        let runtime = crate::contracts::config::Config::from(record.config);
        let serialized = crate::contracts::config::JournalConfig::from(&runtime);
        assert_eq!(
            serde_json::to_value(serialized).unwrap(),
            original["config"]
        );
        assert_eq!(record.id, original["id"].as_str().unwrap());
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn recovery_skips_locked_records_and_interrupts_abandoned_ones() {
        let directory = std::env::temp_dir().join(format!("fleetui-journal-{}", new_id().unwrap()));
        fs::create_dir(&directory).unwrap();
        let config =
            serde_json::from_str(include_str!("../../../tests/fixtures/legacy-config.json"))
                .unwrap();
        let journal = Journal::create(&directory, config, "test".into()).unwrap();
        assert_eq!(Journal::recover(&directory).unwrap(), 0);
        let path = journal.path.clone();
        drop(journal);
        assert_eq!(Journal::recover(&directory).unwrap(), 1);
        let record: Record = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(record.state, State::Interrupted);
        assert_eq!(Journal::recover(&directory).unwrap(), 0);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn recent_lists_resumable_and_running_sessions_newest_first_once_per_conversation() {
        let directory = std::env::temp_dir().join(format!("fleetui-recent-{}", new_id().unwrap()));
        fs::create_dir(&directory).unwrap();
        let config = || -> Config {
            serde_json::from_str(include_str!("../../../tests/fixtures/legacy-config.json"))
                .unwrap()
        };
        let write =
            |id: &str, provider: &str, updated: u64, state: State, conversation: Option<&str>| {
                let mut config = config();
                config.provider = serde_json::from_value(serde_json::json!(provider)).unwrap();
                let record = Record {
                    id: id.into(),
                    config,
                    provider_version: "test".into(),
                    started: updated,
                    updated,
                    state,
                    exit_code: None,
                    signal: None,
                    diagnostic: None,
                    conversation: conversation.map(Into::into),
                };
                save(&directory.join(format!("{id}.json")), &record).unwrap();
            };
        write("codex-old", "codex", 1, State::Exited, Some("conv-a"));
        write("codex-new", "codex", 5, State::Exited, Some("conv-a"));
        write("codex-unknown", "codex", 6, State::Exited, None);
        write("claude", "claude", 4, State::Interrupted, None);
        write("claude-failed", "claude", 7, State::Failed, None);
        let live = Journal::create(&directory, config(), "test".into()).unwrap();
        let recent = recent(&directory, 10);
        // The live session (no conversation yet), the newest record of conv-a,
        // then the Claude session resumable by its journal ID.
        let resume: Vec<_> = recent.iter().map(Recent::resume_id).collect();
        assert_eq!(resume, [None, Some("conv-a"), Some("claude")]);
        assert!(recent[0].running && !recent[1].running);
        assert_eq!(super::recent(&directory, 1).len(), 1);
        drop(live);
        fs::remove_dir_all(directory).unwrap();
    }
}
