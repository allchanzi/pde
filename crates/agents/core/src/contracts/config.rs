//! Legacy journal configuration DTO; preserve its serialized field layout.
use super::provider::Provider;
use crate::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct JournalConfig {
    pub cwd: PathBuf,
    pub provider: Option<Provider>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub resume: Option<String>,
    // Not part of the legacy layout: written only when set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<PathBuf>,
    /// Launch settings by key (`mode`, ...), stored as top-level fields.
    #[serde(flatten, deserialize_with = "read_settings")]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub vim: bool,
    #[serde(default = "default_window_prefix")]
    pub vim_window_prefix: char,
    #[serde(default = "default_escape_prefix")]
    pub vim_escape_prefix: char,
    #[serde(default = "default_leader")]
    pub vim_leader: char,
    #[serde(default = "default_menu_key", deserialize_with = "read_menu_key")]
    pub menu_key: char,
    #[serde(default = "default_help_key", deserialize_with = "read_help_key")]
    pub help_key: char,
    #[serde(default)]
    pub footer_plain: bool,
    // Not part of the legacy layout: written only when changed from the default.
    #[serde(default = "default_notify", skip_serializing_if = "is_default_notify")]
    pub notify: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LaunchParameters {
    pub cwd: PathBuf,
    pub provider: Option<Provider>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub resume: Option<String>,
    /// Directories besides `cwd` the agent may use (`--add-dir`).
    pub folders: Vec<PathBuf>,
    /// Launch settings by key; see `LaunchParameters::setting`.
    pub settings: BTreeMap<String, String>,
}
impl LaunchParameters {
    /// A client setting's value, or its default when unset or unknown.
    pub fn setting(&self, key: &str) -> &str {
        let setting = crate::clients::find_setting(key);
        match self.settings.get(key) {
            Some(value) if setting.is_none_or(|s| s.options.contains(&value.as_str())) => value,
            _ => setting.map_or("", |s| s.options[0]),
        }
    }
}
/// Other fields are not settings; keep only the strings that name a known setting.
fn read_settings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error> {
    let fields = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
    Ok(fields
        .into_iter()
        .filter(|(key, _)| crate::clients::find_setting(key).is_some())
        .filter_map(|(key, value)| Some((key, value.as_str()?.to_owned())))
        .collect())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UiSettings {
    #[serde(default)]
    pub vim: bool,
    #[serde(default = "default_window_prefix")]
    pub vim_window_prefix: char,
    #[serde(default = "default_escape_prefix")]
    pub vim_escape_prefix: char,
    #[serde(default = "default_leader")]
    pub vim_leader: char,
    #[serde(default = "default_menu_key", deserialize_with = "read_menu_key")]
    pub menu_key: char,
    #[serde(default = "default_help_key", deserialize_with = "read_help_key")]
    pub help_key: char,
    #[serde(default)]
    pub footer_plain: bool,
    #[serde(default = "default_notify")]
    pub notify: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(from = "JournalConfig", into = "JournalConfig")]
pub struct Config {
    pub launch: LaunchParameters,
    pub ui: UiSettings,
}
impl From<JournalConfig> for Config {
    fn from(config: JournalConfig) -> Self {
        Self {
            launch: LaunchParameters {
                cwd: config.cwd,
                provider: config.provider,
                model: config.model,
                prompt: config.prompt,
                resume: config.resume,
                folders: config.folders,
                settings: config.settings,
            },
            ui: UiSettings {
                vim: config.vim,
                vim_window_prefix: config.vim_window_prefix,
                vim_escape_prefix: config.vim_escape_prefix,
                vim_leader: config.vim_leader,
                menu_key: config.menu_key,
                help_key: config.help_key,
                footer_plain: config.footer_plain,
                notify: config.notify,
            },
        }
    }
}
impl From<Config> for JournalConfig {
    fn from(config: Config) -> Self {
        Self::from(&config)
    }
}
impl From<&Config> for JournalConfig {
    fn from(config: &Config) -> Self {
        let launch = config.launch.clone();
        let ui = config.ui.clone();
        Self {
            cwd: launch.cwd,
            provider: launch.provider,
            model: launch.model,
            prompt: launch.prompt,
            resume: launch.resume,
            folders: launch.folders,
            settings: launch.settings,
            vim: ui.vim,
            vim_window_prefix: ui.vim_window_prefix,
            vim_escape_prefix: ui.vim_escape_prefix,
            vim_leader: ui.vim_leader,
            menu_key: ui.menu_key,
            help_key: ui.help_key,
            footer_plain: ui.footer_plain,
            notify: ui.notify,
        }
    }
}

/// How Factory alerts when the agent needs you: terminal, system, bell or off.
pub fn default_notify() -> String {
    "terminal".into()
}
fn is_default_notify(value: &str) -> bool {
    value == default_notify()
}
pub fn default_window_prefix() -> char {
    'w'
}
pub fn default_escape_prefix() -> char {
    '\\'
}
pub fn default_leader() -> char {
    ' '
}
pub fn control_prefix(value: &str) -> Result<char> {
    let value = value
        .strip_prefix("ctrl-")
        .or_else(|| value.strip_prefix("Ctrl+"))
        .unwrap_or(value);
    let mut chars = value.chars();
    let ch = chars
        .next()
        .ok_or("expected a control-key character")?
        .to_ascii_lowercase();
    if chars.next().is_some() || !(ch.is_ascii_lowercase() || matches!(ch, '\\' | ']' | '^' | '_'))
    {
        return Err("expected a control-key character".into());
    }
    Ok(ch)
}
// Alt+a and Alt+h never arrive inside tmux or Zellij: PDE binds them to pane focus.
pub fn default_menu_key() -> char {
    'e'
}
pub fn default_help_key() -> char {
    'i'
}
pub fn alt_key(value: &str) -> Result<char> {
    let value = value
        .strip_prefix("alt-")
        .or_else(|| value.strip_prefix("Alt+"))
        .ok_or("expected alt-LETTER (Alt+m and Alt+y are reserved)")?;
    let mut chars = value.chars();
    let letter = chars
        .next()
        .ok_or("missing Alt letter")?
        .to_ascii_lowercase();
    if chars.next().is_some() || !letter.is_ascii_lowercase() || matches!(letter, 'm' | 'y') {
        return Err("expected alt-LETTER (Alt+m and Alt+y are reserved)".into());
    }
    Ok(letter)
}
// Older journals stored function-key numbers. They remain recoverable, but never
// restore function-key bindings: migrate them to the new default Alt shortcuts.
fn read_key<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    default: char,
) -> std::result::Result<char, D::Error> {
    match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Number(_) => Ok(default),
        serde_json::Value::String(value) => {
            let mut chars = value.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if ch.is_ascii_lowercase() && !matches!(ch, 'm' | 'y') => Ok(ch),
                _ => Err(serde::de::Error::custom("expected an Alt shortcut letter")),
            }
        }
        _ => Err(serde::de::Error::custom("expected an Alt shortcut letter")),
    }
}
fn read_menu_key<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<char, D::Error> {
    read_key(d, default_menu_key())
}
fn read_help_key<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<char, D::Error> {
    read_key(d, default_help_key())
}
