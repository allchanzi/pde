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
        // Manual (the default) asks for everything.
        let manual = parse(&[]).unwrap().launch;
        let codex = Provider::Codex.argv(&manual, "id");
        assert_eq!(pair(&codex, "--sandbox").unwrap(), "read-only");
        assert_eq!(pair(&codex, "--ask-for-approval").unwrap(), "on-request");
        let claude = Provider::Claude.argv(&manual, "id");
        assert_eq!(pair(&claude, "--permission-mode").unwrap(), "manual");
        assert_eq!(pair(&claude, "--session-id").unwrap(), "id");
        assert!(pair(&claude, "--allowedTools").is_none());

        // Auto uses each client's own auto mode; folders reach both.
        let auto = parse(&["--mode", "auto", "--add-dir", "/tmp"])
            .unwrap()
            .launch;
        let codex = Provider::Codex.argv(&auto, "id");
        assert!(codex.contains(&OsString::from("--approve-for-me")));
        assert!(pair(&codex, "--sandbox").is_none());
        assert_eq!(pair(&codex, "--add-dir").unwrap(), "/tmp");
        let claude = Provider::Claude.argv(&auto, "id");
        assert_eq!(pair(&claude, "--permission-mode").unwrap(), "auto");
        assert_eq!(pair(&claude, "--add-dir").unwrap(), "/tmp");

        // Custom capabilities; they are ignored outside custom mode.
        let custom = |mode| {
            parse(&[
                "--mode",
                mode,
                "--files",
                "allow",
                "--bash",
                "deny",
                "--network",
                "allow",
                "--mcp",
                "deny",
            ])
            .unwrap()
            .launch
        };
        let claude = Provider::Claude.argv(&custom("custom"), "id");
        assert_eq!(pair(&claude, "--permission-mode").unwrap(), "manual");
        assert_eq!(
            pair(&claude, "--allowedTools").unwrap(),
            "Edit,Write,NotebookEdit,WebFetch,WebSearch"
        );
        assert_eq!(pair(&claude, "--disallowedTools").unwrap(), "Bash");
        assert!(claude.contains(&OsString::from("--strict-mcp-config")));
        let codex = Provider::Codex.argv(&custom("custom"), "id");
        assert_eq!(pair(&codex, "--sandbox").unwrap(), "workspace-write");
        assert_eq!(pair(&codex, "--ask-for-approval").unwrap(), "never");
        assert!(codex.contains(&OsString::from("--search")));
        let claude = Provider::Claude.argv(&custom("manual"), "id");
        assert!(pair(&claude, "--allowedTools").is_none());
        assert!(!claude.contains(&OsString::from("--strict-mcp-config")));

        assert!(parse(&["--mode", "plan"]).is_err());
        assert!(parse(&["--add-dir", "/nonexistent-factory-dir"]).is_err());
    }
}
