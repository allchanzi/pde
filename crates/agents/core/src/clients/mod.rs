//! Assistant CLIs as plugins. Factory works the same for every client; each
//! module here only says how its CLI is launched, configured, hooked and
//! displayed. To add a client: write a module with a `Client` impl, add its
//! `Provider` variant and list it in `Provider::ALL` and `Provider::client`.
//! To remove one, do the reverse.
pub mod capture;
mod claude;
mod claude_jobs;
mod codex;
mod codex_jobs;
mod jobs;

use crate::{Result, contracts::config::LaunchParameters};
pub use jobs::{EVENTS, JobClient, JobStream, PROMPT, conversation, transcript};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::UNIX_EPOCH,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Codex,
    Claude,
}

impl Provider {
    /// Every client in display order; the first is the default.
    pub const ALL: [Provider; 2] = [Self::Codex, Self::Claude];

    pub fn client(self) -> &'static dyn Client {
        match self {
            Self::Codex => &codex::Codex,
            Self::Claude => &claude::Claude,
        }
    }
    /// Position in `ALL`, for per-client arrays such as CLI versions.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }
    /// The CLI executable, also the `--provider` value and the journal name.
    pub fn program(self) -> &'static str {
        self.client().id()
    }
    pub fn name(self) -> &'static str {
        self.client().name()
    }
    pub fn short_name(self) -> &'static str {
        self.client().short_name()
    }
    /// The next (or previous) client, for selection with arrows.
    pub fn step(self, forward: bool) -> Self {
        let len = Self::ALL.len();
        Self::ALL[(self.index() + if forward { 1 } else { len - 1 }) % len]
    }
}

/// Each client's CLI version, or why it is unavailable, indexed by `Provider::index`.
pub type Versions = [std::result::Result<String, String>; Provider::ALL.len()];

/// One launch option shared by every client; each client maps it to its own
/// CLI flags in `argv`. Its first option is the default.
pub struct Setting {
    /// Key in the saved configuration and the journal.
    pub key: &'static str,
    pub flag: &'static str,
    pub metavar: &'static str,
    /// Label on Home and in the settings form.
    pub title: &'static str,
    pub options: &'static [&'static str],
}

const POLICY: &[&str] = &["ask", "allow", "deny"];
const fn policy(key: &'static str, flag: &'static str, title: &'static str) -> Setting {
    Setting {
        key,
        flag,
        metavar: "POLICY",
        title,
        options: POLICY,
    }
}
/// `mode` first; the capability policies after it apply only in `custom` mode.
const SETTINGS: &[Setting] = &[
    Setting {
        key: "mode",
        flag: "--mode",
        metavar: "MODE",
        title: "Mode",
        options: &["manual", "auto", "custom"],
    },
    policy("files", "--files", "File edits"),
    policy("bash", "--bash", "Bash commands"),
    policy("network", "--network", "Network"),
    policy("mcp", "--mcp", "MCP tools"),
];

/// An MCP server a client is configured with.
pub struct McpServer {
    pub name: String,
    pub source: String,
    pub detail: String,
}

/// A conversation the client CLI stored itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub provider: Provider,
    pub id: String,
    pub cwd: PathBuf,
    pub updated: u64,
    pub title: Option<String>,
}

pub trait Client: Sync {
    fn id(&self) -> &'static str;
    /// Full name, in headers ("Claude Code").
    fn name(&self) -> &'static str;
    /// Short name, in narrow columns ("Claude").
    fn short_name(&self) -> &'static str;
    /// What this client cannot enforce of the shared settings, shown under the settings form.
    fn settings_note(&self) -> Option<&'static str> {
        None
    }
    fn argv(&self, launch: &LaunchParameters, id: &str) -> Vec<OsString>;
    /// The CLI takes Factory's session ID as its conversation ID, so a session
    /// can be resumed and observed before the CLI reports an ID itself.
    fn session_id_is_conversation(&self) -> bool {
        false
    }
    /// Free the conversation for `--resume` when something else holds it.
    fn before_resume(&self, _conversation: &str) -> Result<()> {
        Ok(())
    }
    /// Hook events this client has beyond the ones every client reports.
    fn extra_hook_events(&self) -> &'static [&'static str];
    /// CLI arguments that run `command` for each of `events`.
    fn hook_args(&self, events: &[&str], command: &str) -> Result<Vec<String>>;
    /// Coverage text while hooks are enabled but none has arrived yet.
    fn waiting_for_hooks(&self) -> &'static str;
    /// Sub-agent records are read from the client's transcripts.
    fn reads_agent_transcripts(&self) -> bool {
        false
    }
    /// The client's own configuration directory.
    fn home(&self) -> Option<PathBuf>;
    fn skill_roots(&self, cwd: &Path) -> Vec<PathBuf>;
    /// Configured MCP servers, plus notes about sources that could not be read.
    fn mcp_servers(&self, cwd: &Path, cancel: &AtomicBool) -> (Vec<McpServer>, Vec<String>);
    /// How the client runs noninteractive jobs.
    fn jobs(&self) -> &'static dyn JobClient;
    /// Newest interactive conversations stored under `home`, at most `limit`.
    fn conversations(&self, home: &Path, limit: usize) -> Vec<Conversation>;
}

impl Provider {
    pub fn parse(value: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.program() == value)
            .ok_or_else(|| format!("unknown provider {value:?}").into())
    }
}

/// The launch settings, in form order.
pub fn all_settings() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter()
}
pub fn setting(index: usize) -> Option<&'static Setting> {
    SETTINGS.get(index)
}
pub fn setting_count() -> usize {
    SETTINGS.len()
}
pub fn find_setting(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}
/// Capabilities (`files`, `bash`, `network`, `mcp`) set to `policy` in `custom` mode.
pub fn custom<'a>(
    launch: &'a LaunchParameters,
    policy: &'a str,
) -> impl Iterator<Item = &'static str> + 'a {
    let custom = launch.setting("mode") == "custom";
    SETTINGS[1..]
        .iter()
        .map(|s| s.key)
        .filter(move |key| custom && launch.setting(key) == policy)
}

// Helpers for client modules.

pub fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
pub fn home_dir(child: &str) -> Option<PathBuf> {
    env_dir("HOME").map(|home| home.join(child))
}
const JSON_LIMIT: usize = 1024 * 1024;
/// A JSON file of at most 1 MiB.
pub fn json_file(path: &Path) -> Option<Value> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(JSON_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > JSON_LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default()
}
fn modified(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}
/// `.jsonl` files under `dir` up to `depth` levels, newest first.
fn transcripts(dir: &Path, depth: usize) -> Vec<(u64, PathBuf)> {
    let mut files = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((dir, level)) = stack.pop() {
        for path in children(&dir) {
            if path.is_dir() && level < depth {
                stack.push((path, level + 1));
            } else if path.extension().is_some_and(|e| e == "jsonl") {
                files.push((modified(&path), path));
            }
        }
    }
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    files
}
/// Each JSON line of a transcript; invalid UTF-8 or JSON lines are skipped by callers.
fn lines(path: &Path) -> Option<impl Iterator<Item = String>> {
    let mut reader = BufReader::new(File::open(path).ok()?);
    Some(std::iter::from_fn(move || {
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(String::from_utf8_lossy(&line).into_owned()),
        }
    }))
}
/// One readable line of at most 80 characters.
fn title(text: &str) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    Some(if text.chars().count() > 80 {
        format!("{}…", text.chars().take(79).collect::<String>())
    } else {
        text
    })
}
/// Typed prompts, not command wrappers, reminders or tool results.
fn prompt(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.starts_with('<')).then(|| title(text)).flatten()
}
/// Newest `limit` conversations among transcript `files`, read by `read`.
fn newest(
    files: Vec<(u64, PathBuf)>,
    limit: usize,
    read: impl Fn(&Path) -> Option<Conversation>,
) -> Vec<Conversation> {
    files
        .into_iter()
        // Bound the work when most recent transcripts are skipped.
        .take(limit.saturating_mul(4))
        .filter_map(|(updated, path)| {
            let mut found = read(&path)?;
            found.updated = updated;
            Some(found)
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clients_are_distinct_and_their_settings_well_formed() {
        let mut ids: Vec<_> = Provider::ALL.iter().map(|p| p.program()).collect();
        ids.dedup();
        assert_eq!(ids.len(), Provider::ALL.len());
        for provider in Provider::ALL {
            assert_eq!(Provider::parse(provider.program()).unwrap(), provider);
            assert_eq!(
                serde_json::to_value(provider).unwrap(),
                provider.program(),
                "the journal names a client by its program"
            );
            assert_eq!(provider.step(true).step(false), provider);
        }
        let keys: Vec<_> = all_settings().map(|s| s.key).collect();
        for (index, setting) in all_settings().enumerate() {
            assert!(!setting.options.is_empty(), "{} has options", setting.key);
            assert_eq!(keys.iter().position(|k| *k == setting.key), Some(index));
            assert!(setting.flag.starts_with("--"));
        }
    }
}
