//! Isolated secret resolution.
//!
//! The TUI never holds mapped secret values. It writes a plan that contains only
//! references (1Password `op://` references, dotenv file + key) and runs
//! `rtui __run <plan>` as a short-lived child, wrapped in `op run` when 1Password
//! references are involved so 1Password injects them into that child's environment.
//! The child resolves the values, performs the request (native HTTP or Bruno CLI),
//! masks the values in what it returns, prints the response as JSON and exits.
//!
//! `rtui env <collection> <environment> -- <command>` runs any command (a shell,
//! `curl`, …) the same way with the mapped values exported as `RTUI_<name>`.
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::bruno::{PreparedRequest, dotenv};
use crate::bruno_cli::{Client, PrivateTempFile, RunSpec};
use crate::http::{self, Response, SendResult};
use crate::secret_map::{self, Binding};
use crate::security::redact_values;

/// Executables used to run the isolated helper.
#[derive(Debug, Clone)]
pub struct Isolation {
    /// The rtui binary itself (`std::env::current_exe`).
    pub exe: PathBuf,
    /// The 1Password CLI.
    pub op: PathBuf,
}

impl Isolation {
    pub fn current() -> Self {
        Self {
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("rtui")),
            op: PathBuf::from("op"),
        }
    }
}

/// What the helper does once values are resolved.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Action {
    /// Send with rtui's native HTTP client; `{{name}}` placeholders are filled in.
    Native(PreparedRequest),
    /// Run Bruno CLI; mapped values are added as environment overrides.
    Bruno {
        client: Box<Client>,
        spec: Box<RunSpec>,
    },
    /// Run a command with values exported as `RTUI_<name>`.
    Exec { program: String, args: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
enum From {
    /// Set by `op run` in this environment variable.
    Environment(String),
    File {
        path: PathBuf,
        key: String,
    },
    Value(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlanVar {
    name: String,
    from: From,
}

/// References only; safe to write to a private temporary file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    vars: Vec<PlanVar>,
    action: Action,
    /// 1Password references per account: `(account, [(env var, reference)])`.
    #[serde(skip)]
    op_groups: BTreeMap<Option<String>, Vec<(String, String)>>,
}

impl Plan {
    pub fn new(bindings: &BTreeMap<String, Binding>, action: Action) -> Self {
        let mut op_groups: BTreeMap<Option<String>, Vec<(String, String)>> = BTreeMap::new();
        let vars = bindings
            .iter()
            .enumerate()
            .map(|(index, (name, binding))| {
                let from = match binding {
                    Binding::OnePassword { reference, account } => {
                        let variable = format!("RTUI_OP_{index}");
                        op_groups
                            .entry(account.clone())
                            .or_default()
                            .push((variable.clone(), reference.clone()));
                        From::Environment(variable)
                    }
                    Binding::EnvFile { path, key, .. } => From::File {
                        path: path.clone(),
                        key: key.clone(),
                    },
                    Binding::Value(value) => From::Value(value.clone()),
                };
                PlanVar {
                    name: name.clone(),
                    from,
                }
            })
            .collect();
        Self {
            vars,
            action,
            op_groups,
        }
    }

    /// Build the command: `[op [--account A] run --env-file F --]… rtui __run plan`.
    /// The returned files must live until the command has finished.
    fn command(&self, isolation: &Isolation) -> Result<(Command, Vec<PrivateTempFile>)> {
        let mut files = Vec::new();
        let mut plan_file = PrivateTempFile::new("plan", "json")?;
        plan_file.write_all(&serde_json::to_vec(self)?)?;
        plan_file.flush()?;
        let mut argv: Vec<OsString> = vec![
            isolation.exe.clone().into(),
            "__run".into(),
            plan_file.path().into(),
        ];
        files.push(plan_file);

        for (account, references) in self.op_groups.iter().rev() {
            let mut refs = PrivateTempFile::new("op-refs", "env")?;
            for (variable, reference) in references {
                let quoted = reference.replace('\\', "\\\\").replace('"', "\\\"");
                writeln!(refs, "{variable}=\"{quoted}\"")?;
            }
            refs.flush()?;
            let mut wrapped: Vec<OsString> = vec![isolation.op.clone().into()];
            if let Some(account) = account {
                wrapped.extend(["--account".into(), account.into()]);
            }
            wrapped.extend([
                "run".into(),
                "--env-file".into(),
                refs.path().into(),
                "--".into(),
            ]);
            wrapped.extend(argv);
            argv = wrapped;
            files.push(refs);
        }

        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        Ok((command, files))
    }

    /// Run a send plan and return the masked response.
    pub fn send(&self, isolation: &Isolation) -> SendResult {
        let (mut command, _files) = self
            .command(isolation)
            .map_err(|error| format!("{error:#}"))?;
        let output = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| spawn_error(&error, isolation, !self.op_groups.is_empty()))?;
        if output.status.success() {
            serde_json::from_slice(&output.stdout)
                .map_err(|error| format!("isolated sender returned invalid output: {error}"))
        } else {
            Err(error_message(&output.stderr))
        }
    }

    /// Run an exec plan with the terminal attached; returns the child's exit code.
    pub fn exec(&self, isolation: &Isolation) -> Result<i32> {
        let (mut command, _files) = self.command(isolation)?;
        let status = command
            .status()
            .map_err(|error| anyhow!(spawn_error(&error, isolation, !self.op_groups.is_empty())))?;
        Ok(status.code().unwrap_or(1))
    }
}

fn spawn_error(error: &std::io::Error, isolation: &Isolation, uses_op: bool) -> String {
    if error.kind() == ErrorKind::NotFound && uses_op {
        format!(
            "1Password CLI ({}) not found • install it or remove op:// mappings",
            isolation.op.display()
        )
    } else {
        format!("starting the isolated sender: {error}")
    }
}

/// The meaningful last line of a child's stderr, without `op`'s log prefix.
fn error_message(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("the isolated sender failed");
    let Some(rest) = line.strip_prefix("[ERROR]").map(str::trim_start) else {
        return line.to_string();
    };
    // `[ERROR] 2026/11/09 10:00:00 message`
    let mut parts = rest.splitn(3, ' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(date), Some(time), Some(message)) if date.contains('/') && time.contains(':') => {
            format!("1Password: {message}")
        }
        _ => format!("1Password: {rest}"),
    }
}

/// Names that are safe as environment variables: `RTUI_` plus `[A-Za-z0-9_]`.
pub fn env_name(name: &str) -> String {
    let sanitized = name
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect::<String>();
    format!("RTUI_{sanitized}")
}

/// Replace `{{name}}` / `{{ name }}` placeholders with resolved values.
fn substitute(input: &str, values: &HashMap<String, String>) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        output.push_str(&rest[..start]);
        match values.get(after[..end].trim()) {
            Some(value) => output.push_str(value),
            None => output.push_str(&rest[start..start + 2 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    output.push_str(rest);
    output
}

/// Values worth masking: very short ones would mangle unrelated text.
fn maskable(values: &HashMap<String, String>) -> Vec<String> {
    let mut secrets = values
        .values()
        .filter(|value| value.chars().count() >= 4)
        .cloned()
        .collect::<Vec<_>>();
    // Longest first, so a value containing another is masked whole.
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
    secrets
}

fn mask_response(mut response: Response, secrets: &[String]) -> Response {
    response.body = redact_values(&response.body, secrets);
    for (_, value) in &mut response.headers {
        *value = redact_values(value, secrets);
    }
    response
}

/// Resolve every variable of a plan. Runs only in the helper process.
fn resolve(vars: &[PlanVar]) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
    let mut files: HashMap<PathBuf, HashMap<String, String>> = HashMap::new();
    let mut values = HashMap::new();
    let mut secrets = HashMap::new();
    for var in vars {
        let value = match &var.from {
            From::Environment(variable) => std::env::var(variable)
                .with_context(|| format!("1Password did not provide a value for {}", var.name))?,
            From::File { path, key } => {
                if !files.contains_key(path) {
                    let raw = fs::read_to_string(path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    files.insert(path.clone(), dotenv::parse(&raw));
                }
                files[path]
                    .get(key)
                    .cloned()
                    .with_context(|| format!("{key} is not defined in {}", path.display()))?
            }
            From::Value(value) => {
                values.insert(var.name.clone(), value.clone());
                continue;
            }
        };
        secrets.insert(var.name.clone(), value.clone());
        values.insert(var.name.clone(), value);
    }
    Ok((values, secrets))
}

/// `rtui __run <plan>`: the isolated helper.
pub fn helper_main(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else {
        eprintln!("usage: rtui __run <plan.json>");
        return ExitCode::from(2);
    };
    match run_helper(Path::new(path)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run_helper(path: &Path) -> Result<ExitCode> {
    let plan: Plan = serde_json::from_slice(&fs::read(path).context("reading the plan")?)
        .context("parsing the plan")?;
    let (values, secrets) = resolve(&plan.vars)?;
    let masks = maskable(&secrets);
    let result = match plan.action {
        Action::Native(mut request) => {
            request.url = substitute(&request.url, &values);
            for (_, value) in request.query.iter_mut().chain(request.headers.iter_mut()) {
                *value = substitute(value, &values);
            }
            request.body = request.body.map(|body| substitute(&body, &values));
            http::execute(request).map_err(|error| format!("{error:#}"))
        }
        Action::Bruno { client, mut spec } => {
            for (name, value) in values {
                // Values typed in the session were added by the TUI and win.
                spec.overrides.entry(name).or_insert(value);
            }
            client.execute(*spec)
        }
        Action::Exec { program, args } => return exec(&program, &args, &values),
    };
    match result {
        Ok(response) => {
            let response = mask_response(response, &masks);
            println!("{}", serde_json::to_string(&response)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => bail!(redact_values(&error, &masks)),
    }
}

fn exec(program: &str, args: &[String], values: &HashMap<String, String>) -> Result<ExitCode> {
    let mut command = Command::new(program);
    command.args(args);
    for (name, value) in values {
        command.env(env_name(name), value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        Err(error).with_context(|| format!("running {program}"))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .with_context(|| format!("running {program}"))?;
        Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
    }
}

/// `rtui __keys <file>`: print the keys of a dotenv file, one per line, never values.
pub fn keys_main(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else {
        eprintln!("usage: rtui __keys <file>");
        return ExitCode::from(2);
    };
    match fs::read_to_string(path) {
        Ok(raw) => {
            let mut keys = dotenv::parse(&raw).into_keys().collect::<Vec<_>>();
            keys.sort();
            for key in keys {
                println!("{key}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{path}: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Keys of a dotenv file, read by the helper so the TUI never loads its values.
pub fn list_keys(isolation: &Isolation, path: &Path) -> Result<Vec<String>, String> {
    let output = Command::new(&isolation.exe)
        .arg("__keys")
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("listing keys of {}: {error}", path.display()))?;
    if !output.status.success() {
        return Err(error_message(&output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect())
}

/// `rtui env <collection> <environment> [-- command…]`.
pub fn env_main(args: &[String]) -> ExitCode {
    match run_env(args) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            eprintln!("rtui env: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run_env(args: &[String]) -> Result<i32> {
    let (Some(collection), Some(environment)) = (args.first(), args.get(1)) else {
        bail!("usage: rtui env <collection-dir> <environment> [-- command [args…]]");
    };
    let mut command = match args.get(2).map(String::as_str) {
        Some("--") => args[3..].to_vec(),
        Some(_) => args[2..].to_vec(),
        None => Vec::new(),
    };
    if command.is_empty() {
        command.push(std::env::var("SHELL").unwrap_or_else(|_| "sh".into()));
    }
    let config_path =
        secret_map::user_config_path().context("cannot locate the rtui config directory")?;
    let config = secret_map::load_user_config(&config_path).map_err(|error| anyhow!(error))?;
    let mapping = config
        .for_collection(Path::new(collection))
        .and_then(|environments| environments.get(environment))
        .with_context(|| {
            format!(
                "{} maps no environment '{environment}' for {collection}",
                config_path.display()
            )
        })?;
    let mut bindings = BTreeMap::new();
    for (source, path) in &mapping.include {
        let raw =
            fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        for key in dotenv::parse(&raw).into_keys() {
            bindings.insert(
                key.clone(),
                Binding::EnvFile {
                    source: source.clone(),
                    path: path.clone(),
                    key,
                },
            );
        }
    }
    bindings.extend(mapping.vars.clone());
    let program = command.remove(0);
    let plan = Plan::new(
        &bindings,
        Action::Exec {
            program,
            args: command,
        },
    );
    plan.exec(&Isolation::current())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitutes_only_known_placeholders() {
        let values = HashMap::from([("token".to_string(), "s3cr3t".to_string())]);
        assert_eq!(
            substitute("Bearer {{token}} {{ token }} {{other}} {{", &values),
            "Bearer s3cr3t s3cr3t {{other}} {{"
        );
    }

    #[test]
    fn groups_1password_references_by_account_and_wraps_the_helper() {
        let bindings = BTreeMap::from([
            (
                "a".to_string(),
                Binding::OnePassword {
                    reference: "op://Prod/item/field".into(),
                    account: Some("team".into()),
                },
            ),
            (
                "b".to_string(),
                Binding::OnePassword {
                    reference: "op://Shared/x/y".into(),
                    account: None,
                },
            ),
            ("c".to_string(), Binding::Value("plain".into())),
        ]);
        let plan = Plan::new(
            &bindings,
            Action::Exec {
                program: "true".into(),
                args: vec![],
            },
        );
        assert_eq!(plan.op_groups.len(), 2);
        let isolation = Isolation {
            exe: "/bin/rtui".into(),
            op: "/bin/op".into(),
        };
        let (command, files) = plan.command(&isolation).unwrap();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(command.get_program(), "/bin/op");
        assert_eq!(args[..2], ["run", "--env-file"]);
        assert!(args.contains(&"--account".to_string()));
        assert!(args.ends_with(&["__run".to_string(), files[0].path().display().to_string()]));
        // The plan holds references only.
        let plan_text = fs::read_to_string(files[0].path()).unwrap();
        assert!(plan_text.contains("RTUI_OP_0") && !plan_text.contains("op://"));
        let refs = fs::read_to_string(files[1].path()).unwrap();
        assert!(refs.contains("op://"));
    }

    #[test]
    fn resolves_files_and_masks_long_values() {
        let dir = std::env::temp_dir().join(format!("rtui-isolated-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("local.env");
        fs::write(&file, "CLIENT_ID=client-123\n").unwrap();
        let vars = vec![
            PlanVar {
                name: "clientId".into(),
                from: From::File {
                    path: file.clone(),
                    key: "CLIENT_ID".into(),
                },
            },
            PlanVar {
                name: "realm".into(),
                from: From::Value("example".into()),
            },
        ];
        let (values, secrets) = resolve(&vars).unwrap();
        assert_eq!(values["clientId"], "client-123");
        assert_eq!(values["realm"], "example");
        assert!(
            !secrets.contains_key("realm"),
            "plain values are not masked"
        );
        let masked = redact_values("id=client-123", &maskable(&secrets));
        assert_eq!(masked, "id=********");

        let missing = vec![PlanVar {
            name: "x".into(),
            from: From::File {
                path: file,
                key: "NOPE".into(),
            },
        }];
        assert!(format!("{:#}", resolve(&missing).unwrap_err()).contains("NOPE is not defined"));
    }

    #[test]
    fn op_errors_lose_the_log_prefix() {
        assert_eq!(
            error_message(b"[ERROR] 2026/11/09 10:00:00 You are not currently signed in.\n"),
            "1Password: You are not currently signed in."
        );
        assert_eq!(error_message(b"plain failure\n"), "plain failure");
        assert_eq!(env_name("process.env.API-KEY"), "RTUI_process_env_API_KEY");
    }
}
