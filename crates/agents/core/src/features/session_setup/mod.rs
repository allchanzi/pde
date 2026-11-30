use crate::{
    Result,
    contracts::{config::*, provider::Provider},
};
use std::ffi::OsString;
use std::path::PathBuf;
impl Config {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let mut config = Config::from(JournalConfig {
            cwd: std::env::current_dir()?,
            provider: None,
            model: None,
            prompt: None,
            resume: None,
            settings: crate::clients::all_settings()
                .map(|(_, s)| (s.key.to_owned(), s.options[0].to_owned()))
                .collect(),
            vim: true,
            vim_window_prefix: default_window_prefix(),
            vim_escape_prefix: default_escape_prefix(),
            vim_leader: default_leader(),
            menu_key: 'e',
            help_key: 'i',
            footer_plain: false,
            notify: default_notify(),
        });
        let mut args = args.into_iter();
        // Clients whose own options were given; each requires its --provider.
        let mut used = Vec::new();
        while let Some(key) = args.next() {
            let key = key.to_str().ok_or("option name must be UTF-8")?;
            if key == "--workflow" {
                return Err("--workflow belongs to M1; M0 runs one agent terminal".into());
            }
            let setting = crate::clients::all_settings().find(|(_, s)| s.flag == key);
            if setting.is_none()
                && !matches!(
                    key,
                    "--cwd"
                        | "--provider"
                        | "--model"
                        | "--prompt"
                        | "--resume"
                        | "--keymap"
                        | "--menu-key"
                        | "--help-key"
                        | "--vim-window-prefix"
                        | "--vim-escape-prefix"
                        | "--vim-leader"
                        | "--footer-style"
                        | "--notify"
                )
            {
                return Err(format!("unsupported option {key}; use --help").into());
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {key}"))?;
            if key == "--cwd" {
                config.launch.cwd = PathBuf::from(value);
                continue;
            }
            let value = value
                .into_string()
                .map_err(|_| "option value must be UTF-8")?;
            if let Some((provider, setting)) = setting {
                used.push(provider);
                let value = choice(value, setting.options)?;
                config.launch.settings.insert(setting.key.into(), value);
                continue;
            }
            match key {
                "--footer-style" => {
                    config.ui.footer_plain = choice(value, &["powerline", "plain"])? == "plain";
                }
                "--notify" => {
                    config.ui.notify = choice(value, &["terminal", "system", "bell", "off"])?;
                }
                "--vim-window-prefix" => config.ui.vim_window_prefix = control_prefix(&value)?,
                "--vim-escape-prefix" => config.ui.vim_escape_prefix = control_prefix(&value)?,
                "--vim-leader" => {
                    let mut chars = value.chars();
                    config.ui.vim_leader = chars
                        .next()
                        .filter(|c| !c.is_control())
                        .ok_or("leader must be one printable character")?;
                    if chars.next().is_some() {
                        return Err("leader must be one printable character".into());
                    }
                }
                "--keymap" => config.ui.vim = choice(value, &["direct", "vim"])? == "vim",
                "--menu-key" => config.ui.menu_key = alt_key(&value)?,
                "--help-key" => config.ui.help_key = alt_key(&value)?,
                "--provider" => config.launch.provider = Some(Provider::parse(&value)?),
                "--model" => config.launch.model = (!value.is_empty()).then_some(value),
                "--prompt" => config.launch.prompt = (!value.is_empty()).then_some(value),
                "--resume" => {
                    if value.is_empty() || value.starts_with('-') {
                        return Err("--resume requires a conversation ID".into());
                    }
                    config.launch.resume = Some(value);
                }
                _ => unreachable!(),
            }
        }
        if config.ui.vim_window_prefix == config.ui.vim_escape_prefix {
            return Err("Vim prefixes must differ".into());
        }
        if config.ui.menu_key == config.ui.help_key {
            return Err("menu and help keys must differ".into());
        }
        if config.launch.cwd.as_os_str().is_empty() {
            return Err("--cwd DIR is required".into());
        }
        config.launch.cwd = config
            .launch
            .cwd
            .canonicalize()
            .map_err(|e| format!("invalid --cwd: {e}"))?;
        if !config.launch.cwd.is_dir() {
            return Err("--cwd must be a directory".into());
        }
        if let Some(provider) = used
            .into_iter()
            .find(|p| config.launch.provider != Some(*p))
        {
            return Err(format!(
                "{} options require --provider {}",
                provider.short_name(),
                provider.program()
            )
            .into());
        }
        Ok(config)
    }
}

fn choice(value: String, choices: &[&str]) -> Result<String> {
    if choices.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(format!(
            "unsupported value {value:?}; expected {}",
            choices.join(", ")
        )
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_project_and_reserved_key_configuration_are_validated() {
        let default = Config::parse(Vec::<OsString>::new()).unwrap();
        assert_eq!(
            default.launch.cwd,
            std::env::current_dir().unwrap().canonicalize().unwrap()
        );
        assert!(default.ui.vim);
        assert!(!default.ui.footer_plain);
        assert_eq!((default.ui.menu_key, default.ui.help_key), ('e', 'i'));
        let parse = |args: &[&str]| Config::parse(args.iter().map(OsString::from));
        assert!(parse(&["--footer-style", "plain"]).unwrap().ui.footer_plain);
        assert!(
            !parse(&["--footer-style", "powerline"])
                .unwrap()
                .ui
                .footer_plain
        );
        assert!(parse(&["--footer-style", "bad"]).is_err());
        let mut old = serde_json::to_value(&default).unwrap();
        old.as_object_mut().unwrap().remove("footer_plain");
        assert!(
            !serde_json::from_value::<Config>(old)
                .unwrap()
                .ui
                .footer_plain
        );
        assert!(parse(&["--menu-key", "alt-y"]).is_err());
        assert!(parse(&["--menu-key", "alt-i"]).is_err());
        let custom = parse(&[
            "--keymap",
            "vim",
            "--menu-key",
            "alt-j",
            "--help-key",
            "alt-k",
        ])
        .unwrap();
        assert!(custom.ui.vim);
        assert_eq!((custom.ui.menu_key, custom.ui.help_key), ('j', 'k'));
    }
    #[test]
    fn validation_and_snapshot() {
        let parse = |args: &[&str]| Config::parse(args.iter().map(OsString::from));
        assert!(
            parse(&["--workflow", "x"])
                .unwrap_err()
                .to_string()
                .contains("M1")
        );
        assert!(parse(&["--cwd", "/dev/null"]).is_err());
        assert!(
            parse(&[
                "--cwd",
                "/tmp",
                "--provider",
                "claude",
                "--claude-permission-mode",
                "bypassPermissions"
            ])
            .is_err()
        );
        let mut config =
            parse(&["--cwd", "/tmp", "--model", "", "--prompt", "a ; $(false)"]).unwrap();
        let snapshot = config.clone();
        config.launch.prompt = None;
        assert_eq!(snapshot.launch.prompt.as_deref(), Some("a ; $(false)"));
        assert!(snapshot.launch.model.is_none());
    }
}

#[cfg(test)]
mod shortcut_migration_tests {
    use super::*;
    #[test]
    fn old_journals_recover_with_alt_defaults_and_function_bindings_are_rejected() {
        let config = Config::parse(Vec::<OsString>::new()).unwrap();
        let mut value = serde_json::to_value(&config).unwrap();
        value["menu_key"] = serde_json::json!(6);
        value["help_key"] = serde_json::json!(1);
        let recovered: Config = serde_json::from_value(value).unwrap();
        assert_eq!((recovered.ui.menu_key, recovered.ui.help_key), ('e', 'i'));
        let roundtrip: Config =
            serde_json::from_value(serde_json::to_value(recovered).unwrap()).unwrap();
        assert_eq!((roundtrip.ui.menu_key, roundtrip.ui.help_key), ('e', 'i'));
        for key in ["F1", "F6", "alt-m", "alt-y"] {
            assert!(Config::parse([OsString::from("--menu-key"), OsString::from(key)]).is_err());
        }
    }
}

mod provider;

pub fn project_directory(base: &std::path::Path, input: &str) -> Result<PathBuf> {
    if input.is_empty() {
        return Err("Enter a project directory.".into());
    }
    let path = PathBuf::from(input);
    let path = if path.is_absolute() {
        path
    } else {
        base.join(path)
    };
    match path.canonicalize() {
        Ok(path) if path.is_dir() => Ok(path),
        _ => Err("Could not open the directory. Enter an existing path.".into()),
    }
}
