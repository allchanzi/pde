//! Provider, host and repository identities. Every remote call names its target
//! explicitly; nothing falls back to the CLI's current directory or default host.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Provider {
    GitHub,
    GitLab,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::GitHub => "GH",
            Self::GitLab => "GL",
        }
    }

    pub fn cli(self) -> &'static str {
        match self {
            Self::GitHub => "gh",
            Self::GitLab => "glab",
        }
    }

    pub fn requests_title(self) -> &'static str {
        match self {
            Self::GitHub => "Pull requests",
            Self::GitLab => "Merge requests",
        }
    }

    pub fn request_label(self, number: u64) -> String {
        match self {
            Self::GitHub => format!("PR #{number}"),
            Self::GitLab => format!("MR !{number}"),
        }
    }

    /// Provider implied by a well-known host; any other host needs an explicit choice.
    pub fn well_known(host: &str) -> Option<Self> {
        match host {
            "github.com" => Some(Self::GitHub),
            "gitlab.com" => Some(Self::GitLab),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HostRef {
    pub provider: Provider,
    pub host: String,
}

impl HostRef {
    pub fn new(provider: Provider, host: impl Into<String>) -> Self {
        Self {
            provider,
            host: host.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoRef {
    pub provider: Provider,
    pub host: String,
    /// Full namespace and name; GitLab subgroups are kept, never shortened.
    pub path: String,
}

impl RepoRef {
    pub fn new(provider: Provider, host: impl Into<String>, path: &str) -> Self {
        Self {
            provider,
            host: host.into(),
            path: clean_path(path),
        }
    }

    pub fn host_ref(&self) -> HostRef {
        HostRef::new(self.provider, self.host.clone())
    }

    /// `host/namespace/name`, the identity shown in the header.
    pub fn full(&self) -> String {
        format!("{}/{}", self.host, self.path)
    }

    pub fn owner(&self) -> &str {
        self.path.split('/').next().unwrap_or(&self.path)
    }

    pub fn web_url(&self) -> String {
        format!("https://{}/{}", self.host, self.path)
    }

    /// GitLab project id usable in API paths: the URL-encoded full path.
    pub fn gl_id(&self) -> String {
        encode(&self.path)
    }
}

fn clean_path(path: &str) -> String {
    let path = path.trim().trim_matches('/');
    path.strip_suffix(".git").unwrap_or(path).to_owned()
}

/// Host and repository path of a git remote URL (https, ssh or scp-like).
pub fn parse_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        // An ssh port is not part of the web identity; an https port is.
        let host = if scheme.starts_with("http") {
            host
        } else {
            host.split(':').next()?
        };
        (host.to_owned(), path)
    } else {
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') {
            return None;
        }
        (authority.rsplit('@').next()?.to_owned(), path)
    };
    let path = clean_path(path);
    let segments = path.split('/').filter(|s| !s.is_empty()).count();
    (!host.is_empty() && segments >= 2).then(|| (host.to_lowercase(), path))
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_remote_forms() {
        assert_eq!(
            parse_remote("git@github.com:team/payments.git"),
            Some(("github.com".into(), "team/payments".into()))
        );
        assert_eq!(
            parse_remote("https://gitlab.example.com/platform/sub/payments"),
            Some(("gitlab.example.com".into(), "platform/sub/payments".into()))
        );
        assert_eq!(
            parse_remote("ssh://git@gitlab.example.com:2222/platform/payments.git/"),
            Some(("gitlab.example.com".into(), "platform/payments".into()))
        );
        assert_eq!(parse_remote("/local/path/repo"), None);
        assert_eq!(parse_remote("https://github.com/only"), None);
    }

    #[test]
    fn gitlab_id_keeps_subgroups() {
        let repo = RepoRef::new(Provider::GitLab, "gitlab.com", "a/b/c");
        assert_eq!(repo.gl_id(), "a%2Fb%2Fc");
        assert_eq!(repo.owner(), "a");
    }
}
