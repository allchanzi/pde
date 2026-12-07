use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Where the token came from; the token itself is never shown.
pub struct Auth {
    pub token: String,
    pub url: String,
    pub org: Option<String>,
    pub project: Option<String>,
    pub source: &'static str,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// `SENTRY_*` variables first, then `~/.sentryclirc`, the file `sentry-cli` uses.
pub fn auth() -> anyhow::Result<Auth> {
    let rc = home()
        .and_then(|h| std::fs::read_to_string(h.join(".sentryclirc")).ok())
        .map(|t| parse_ini(&t))
        .unwrap_or_default();
    let (token, source) = match (env("SENTRY_AUTH_TOKEN"), rc.get("auth.token")) {
        (Some(token), _) => (token, "SENTRY_AUTH_TOKEN"),
        (None, Some(token)) => (token.clone(), "~/.sentryclirc"),
        (None, None) => bail!("No Sentry token: set SENTRY_AUTH_TOKEN or run `sentry-cli login`"),
    };
    let url = env("SENTRY_URL")
        .or_else(|| rc.get("defaults.url").cloned())
        .unwrap_or_else(|| "https://sentry.io".into());
    Ok(Auth {
        token,
        url: url.trim_end_matches('/').to_owned(),
        org: env("SENTRY_ORG").or_else(|| rc.get("defaults.org").cloned()),
        project: env("SENTRY_PROJECT").or_else(|| rc.get("defaults.project").cloned()),
        source,
    })
}

/// `[section] key = value` into `section.key`.
pub fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut section = String::new();
    let mut out = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with(['#', ';']) || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_owned();
        } else if let Some((key, value)) = line.split_once('=') {
            out.insert(format!("{section}.{}", key.trim()), value.trim().to_owned());
        }
    }
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// Event path prefix -> local directory, tried before the git root.
    #[serde(default)]
    pub path_mappings: Vec<(String, String)>,
    /// Repository root -> last Sentry project used there.
    #[serde(default)]
    pub projects: BTreeMap<String, Saved>,
    /// Command with `{file}` and `{line}`; defaults to $VISUAL/$EDITOR.
    #[serde(default)]
    pub editor_command: Option<String>,
    /// Form title -> template name -> field label -> value.
    #[serde(default)]
    pub filter_templates: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Saved {
    pub org: String,
    pub project: String,
    #[serde(default)]
    pub environment: Option<String>,
}

fn config_path() -> Option<PathBuf> {
    let base = env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))?;
    Some(base.join("sentui").join("config.json"))
}

/// A broken config is reported, not silently replaced, so saving cannot wipe it.
pub fn load() -> anyhow::Result<Config> {
    let Some(path) = config_path() else {
        return Ok(Config::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("invalid {}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

pub fn save(config: &Config) -> anyhow::Result<()> {
    let path = config_path().context("no config directory")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(config)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn git_root(dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_sentryclirc_sections() {
        let ini = super::parse_ini(
            "# c\n[auth]\ntoken = abc\n\n[defaults]\nurl=https://s.example.com\norg = acme\n",
        );
        assert_eq!(ini["auth.token"], "abc");
        assert_eq!(ini["defaults.url"], "https://s.example.com");
        assert_eq!(ini["defaults.org"], "acme");
    }
}
