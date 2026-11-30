//! Context slice: which hosts and accounts exist, and which remotes the local
//! checkout has. Reads gh/glab configuration without touching tokens.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::shared::cli::{self, CliError};
use crate::shared::identity::{HostRef, Provider, parse_remote};

/// A host gtui can talk to and whether its CLI exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostEntry {
    pub host: HostRef,
    pub cli_installed: bool,
}

/// Known hosts of both providers: from CLI configuration, `GH_HOST` /
/// `GITLAB_HOST`, the defaults, and hosts the user assigned explicitly.
pub fn discover(assigned: &BTreeMap<String, Provider>) -> Vec<HostEntry> {
    let mut hosts: Vec<HostRef> = Vec::new();
    let mut add = |provider: Provider, host: String| {
        let host = host.trim().trim_end_matches('/').to_lowercase();
        if !host.is_empty() && !hosts.iter().any(|h| h.host == host) {
            hosts.push(HostRef::new(provider, host));
        }
    };
    for host in gh_config_hosts() {
        add(Provider::GitHub, host);
    }
    if let Ok(host) = std::env::var("GH_HOST") {
        add(Provider::GitHub, host);
    }
    for host in glab_config_hosts() {
        add(Provider::GitLab, host);
    }
    if let Ok(host) = std::env::var("GITLAB_HOST") {
        add(Provider::GitLab, strip_scheme(&host).to_owned());
    }
    for (host, provider) in assigned {
        add(*provider, host.clone());
    }
    add(Provider::GitHub, "github.com".into());
    add(Provider::GitLab, "gitlab.com".into());

    let gh = installed("gh");
    let glab = installed("glab");
    let mut entries: Vec<HostEntry> = hosts
        .into_iter()
        .map(|host| HostEntry {
            cli_installed: match host.provider {
                Provider::GitHub => gh,
                Provider::GitLab => glab,
            },
            host,
        })
        .collect();
    entries.sort_by(|a, b| a.host.cmp(&b.host));
    entries
}

fn strip_scheme(host: &str) -> &str {
    host.split_once("://").map_or(host, |(_, rest)| rest)
}

fn installed(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn config_dir(var: &str, app: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(var) {
        return Some(PathBuf::from(dir));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join(app))
}

fn gh_config_hosts() -> Vec<String> {
    config_dir("GH_CONFIG_DIR", "gh")
        .and_then(|dir| std::fs::read_to_string(dir.join("hosts.yml")).ok())
        .map(|text| yaml_keys(&text, None))
        .unwrap_or_default()
}

fn glab_config_hosts() -> Vec<String> {
    config_dir("GLAB_CONFIG_DIR", "glab-cli")
        .and_then(|dir| std::fs::read_to_string(dir.join("config.yml")).ok())
        .map(|text| yaml_keys(&text, Some("hosts")))
        .unwrap_or_default()
}

/// Mapping keys one level below `section` (or at the top level). Only key
/// names are read; values such as tokens are never kept.
fn yaml_keys(text: &str, section: Option<&str>) -> Vec<String> {
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let mut keys = Vec::new();
    let mut inside = section.is_none();
    let mut level: Option<usize> = if section.is_none() { Some(0) } else { None };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = indent_of(line);
        if let Some(name) = section
            && indent == 0
        {
            inside = trimmed == format!("{name}:");
            level = None;
            continue;
        }
        if !inside {
            continue;
        }
        let level = *level.get_or_insert(indent);
        if indent == level && trimmed.ends_with(':') && !trimmed.contains(' ') {
            keys.push(trimmed.trim_end_matches(':').trim_matches('"').to_owned());
        }
    }
    keys
}

/// Login of the account the CLI really uses for `host`.
pub fn account(host: &HostRef) -> Result<String, CliError> {
    let user = cli::api_json(host.provider, &host.host, "user")?;
    let login = match host.provider {
        Provider::GitHub => cli::s(&user, "login"),
        Provider::GitLab => cli::s(&user, "username"),
    };
    if login.is_empty() {
        Err(CliError::Other("the CLI returned no account name".into()))
    } else {
        Ok(login.to_owned())
    }
}

/// Command that hands the terminal to the official login.
pub fn login_command(host: &HostRef) -> (String, Vec<String>) {
    (
        host.provider.cli().to_owned(),
        vec![
            "auth".into(),
            "login".into(),
            "--hostname".into(),
            host.host.clone(),
        ],
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
    pub host: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    pub root: PathBuf,
    pub branch: Option<String>,
    pub remotes: Vec<Remote>,
}

impl Checkout {
    /// Distinct remote identities (host + path); origin and upstream may differ.
    pub fn identities(&self) -> Vec<&Remote> {
        let mut seen: Vec<&Remote> = Vec::new();
        for remote in &self.remotes {
            if !seen
                .iter()
                .any(|r| r.host == remote.host && r.path == remote.path)
            {
                seen.push(remote);
            }
        }
        seen
    }
}

/// The git checkout containing `dir`, if any.
pub fn checkout(dir: &Path) -> Option<Checkout> {
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let root = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?);
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD");
    let remotes = parse_remotes(&git(&["remote", "-v"]).unwrap_or_default());
    Some(Checkout {
        root,
        branch,
        remotes,
    })
}

fn parse_remotes(text: &str) -> Vec<Remote> {
    text.lines()
        // Partial clones append the filter: `(fetch) [blob:none]`.
        .filter(|line| line.split_whitespace().nth(2) == Some("(fetch)"))
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?.to_owned();
            let url = parts.next()?.to_owned();
            let (host, path) = parse_remote(&url)?;
            Some(Remote {
                name,
                url,
                host,
                path,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_host_keys() {
        let gh = "github.com:\n    users:\n        alex:\n    user: alex\nghe.example.com:\n    oauth_token: secret\n";
        assert_eq!(yaml_keys(gh, None), vec!["github.com", "ghe.example.com"]);
        let glab = "git_protocol: ssh\nhosts:\n    gitlab.com:\n        # comment\n        token: x\n        api_host: gitlab.com\n    gitlab.example.com:\n        user: me\nother: 1\n";
        assert_eq!(
            yaml_keys(glab, Some("hosts")),
            vec!["gitlab.com", "gitlab.example.com"]
        );
    }

    #[test]
    fn remotes_with_distinct_identities() {
        let text = "origin\tgit@github.com:me/payments.git (fetch)\norigin\tgit@github.com:me/payments.git (push)\nupstream\thttps://github.com/team/payments (fetch) [blob:none]\nmirror\thttps://github.com/me/payments.git (fetch)\n";
        let checkout = Checkout {
            root: PathBuf::from("/x"),
            branch: None,
            remotes: parse_remotes(text),
        };
        assert_eq!(checkout.remotes.len(), 3);
        let ids: Vec<_> = checkout
            .identities()
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(ids, vec!["origin", "upstream"]);
    }
}
