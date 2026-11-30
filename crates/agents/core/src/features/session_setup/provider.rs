use crate::{
    Result,
    contracts::{config::LaunchParameters as Config, provider::Provider},
};
use std::{ffi::OsString, process::Command};
impl Provider {
    pub fn version(self) -> Result<String> {
        let output = Command::new(self.program())
            .arg("--version")
            .output()
            .map_err(|e| {
                format!(
                    "cannot run {} --version: {e}; install and log in with the official CLI",
                    self.program()
                )
            })?;
        if !output.status.success() {
            return Err(format!("{} --version failed: {}", self.program(), output.status).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
    pub fn compatibility(self, _version: &str) -> &'static str {
        "version is not checked; hooks are attempted for any CLI version"
    }
    pub fn argv(self, config: &Config, id: &str) -> Vec<OsString> {
        self.client().argv(config, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn argv_keeps_values_literal() {
        let config = crate::contracts::config::Config::parse(
            [
                "--cwd",
                "/tmp",
                "--provider",
                "codex",
                "--model",
                "custom ; model",
                "--prompt",
                "-hello $(touch /tmp/nope)",
            ]
            .map(OsString::from),
        )
        .unwrap();
        let args = Provider::Codex.argv(&config.launch, "id");
        assert!(args.contains(&OsString::from("custom ; model")));
        assert_eq!(args.last().unwrap(), "-hello $(touch /tmp/nope)");
        assert_eq!(args[0], "--no-daemon");
        assert!(!args.iter().any(|s| s.to_string_lossy().contains("bypass")));
    }
    #[test]
    fn client_settings_reach_argv_only_for_their_provider() {
        let parse = |args: &[&str]| {
            crate::contracts::config::Config::parse(args.iter().map(OsString::from))
        };
        let pair = |args: &[OsString], flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .map(|i| args[i + 1].clone())
        };
        let codex = parse(&[
            "--provider",
            "codex",
            "--codex-sandbox",
            "workspace-write",
            "--codex-approval",
            "never",
        ])
        .unwrap();
        let args = Provider::Codex.argv(&codex.launch, "id");
        assert_eq!(pair(&args, "--sandbox").unwrap(), "workspace-write");
        assert_eq!(pair(&args, "--ask-for-approval").unwrap(), "never");
        let defaults = Provider::Codex.argv(&parse(&[]).unwrap().launch, "id");
        assert_eq!(pair(&defaults, "--sandbox").unwrap(), "read-only");
        assert_eq!(pair(&defaults, "--ask-for-approval").unwrap(), "on-request");

        let claude = parse(&["--provider", "claude", "--claude-permission-mode", "plan"]).unwrap();
        let args = Provider::Claude.argv(&claude.launch, "id");
        assert_eq!(pair(&args, "--permission-mode").unwrap(), "plan");
        assert_eq!(pair(&args, "--session-id").unwrap(), "id");

        let error = parse(&["--provider", "claude", "--codex-sandbox", "read-only"]).unwrap_err();
        assert_eq!(error.to_string(), "Codex options require --provider codex");
        assert!(parse(&["--claude-permission-mode", "plan"]).is_err());
    }
}
