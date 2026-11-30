//! Per-environment secret mapping, configured outside the collection in
//! `~/.config/rtui/config.yaml` (or `$XDG_CONFIG_HOME/rtui/config.yaml`).
//!
//! Named `sources` (1Password vaults, dotenv files) are mapped variable by variable
//! onto a collection's environments. The TUI keeps only these references; values are
//! resolved by an isolated helper process at send time (see `shared::isolated`).
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Where one variable's value comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    /// A 1Password secret reference (`op://vault/item/field`).
    OnePassword {
        reference: String,
        account: Option<String>,
    },
    /// A key in a named dotenv source.
    EnvFile {
        source: String,
        path: PathBuf,
        key: String,
    },
    /// A plain, non-secret value written in the config.
    Value(String),
}

impl Binding {
    /// Short origin for lists: `1p · Prod`, `env · local`, `value`.
    pub fn origin(&self) -> String {
        match self {
            Self::OnePassword { reference, .. } => {
                let vault = reference
                    .strip_prefix("op://")
                    .and_then(|rest| rest.split('/').next())
                    .unwrap_or("?");
                format!("1p · {vault}")
            }
            Self::EnvFile { source, .. } => format!("env · {source}"),
            Self::Value(_) => "value".into(),
        }
    }

    /// What may be shown for it: a reference or key, never a secret value.
    pub fn reference(&self) -> String {
        match self {
            Self::OnePassword { reference, .. } => reference.clone(),
            Self::EnvFile { source, key, .. } => format!("env://{source}/{key}"),
            Self::Value(value) => value.clone(),
        }
    }

    /// Resolved by the isolated helper rather than inside the TUI.
    pub fn is_deferred(&self) -> bool {
        !matches!(self, Self::Value(_))
    }
}

/// The mapping of one environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvMapping {
    /// Red status line and a confirmation before every send.
    pub danger: bool,
    /// Dotenv sources whose every key maps to the variable of the same name.
    pub include: Vec<(String, PathBuf)>,
    /// Explicit per-variable bindings; they win over `include`.
    pub vars: BTreeMap<String, Binding>,
}

impl EnvMapping {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.vars.is_empty()
    }

    /// Badge for the environments pane and status line.
    pub fn badge(&self) -> &'static str {
        let op = self
            .vars
            .values()
            .any(|binding| matches!(binding, Binding::OnePassword { .. }));
        let env = !self.include.is_empty()
            || self
                .vars
                .values()
                .any(|binding| matches!(binding, Binding::EnvFile { .. }));
        match (op, env) {
            (true, true) => "1p+env",
            (true, false) => "1p",
            (false, true) => "env",
            (false, false) if self.vars.is_empty() => "stored",
            (false, false) => "values",
        }
    }
}

/// A named source, as offered by the mapping editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    pub name: String,
    pub kind: SourceKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    OnePassword { vault: String },
    EnvFile(PathBuf),
}

/// Mappings from the user's config, keyed by canonical collection directory.
#[derive(Debug, Clone, Default)]
pub struct UserConfig {
    collections: Vec<(PathBuf, HashMap<String, EnvMapping>)>,
    pub sources: Vec<SourceInfo>,
}

impl UserConfig {
    pub fn for_collection(&self, collection: &Path) -> Option<&HashMap<String, EnvMapping>> {
        let collection = canonical(collection);
        self.collections
            .iter()
            .find(|(dir, _)| *dir == collection)
            .map(|(_, environments)| environments)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    sources: BTreeMap<String, RawSource>,
    #[serde(default)]
    collections: BTreeMap<String, RawCollection>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawSource {
    OnePassword(RawOnePasswordSource),
    EnvFile(RawEnvFileSource),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOnePasswordSource {
    onepassword: RawVault,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVault {
    vault: String,
    #[serde(default)]
    account: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnvFileSource {
    env_file: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCollection {
    #[serde(default)]
    environments: BTreeMap<String, RawEnvironment>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnvironment {
    #[serde(default)]
    danger: bool,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    vars: BTreeMap<String, RawBinding>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawBinding {
    Reference(String),
    Value(RawValue),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawValue {
    value: String,
}

/// `$XDG_CONFIG_HOME/rtui/config.yaml`, else `~/.config/rtui/config.yaml`.
pub fn user_config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".config")))?;
    Some(base.join("rtui").join("config.yaml"))
}

/// Load the user's config; a missing file is an empty config.
pub fn load_user_config(path: &Path) -> Result<UserConfig, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(UserConfig::default()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    parse(&raw, path.parent().unwrap_or(Path::new(".")))
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[derive(Debug, Clone)]
enum Source {
    OnePassword {
        vault: String,
        account: Option<String>,
    },
    EnvFile(PathBuf),
}

fn parse(raw: &str, config_dir: &Path) -> Result<UserConfig, String> {
    if raw.trim().is_empty() {
        return Ok(UserConfig::default());
    }
    let config: RawConfig = serde_yaml::from_str(raw).map_err(|error| error.to_string())?;
    let sources = config
        .sources
        .into_iter()
        .map(|(name, source)| {
            let source = match source {
                RawSource::OnePassword(op) => Source::OnePassword {
                    vault: op.onepassword.vault,
                    account: op
                        .onepassword
                        .account
                        .filter(|account| !account.trim().is_empty()),
                },
                RawSource::EnvFile(file) => Source::EnvFile(expand(&file.env_file, config_dir)),
            };
            (name, source)
        })
        .collect::<BTreeMap<_, _>>();

    let mut collections = Vec::new();
    for (collection, raw) in config.collections {
        let dir = canonical(&expand(Path::new(&collection), config_dir));
        let mut environments = HashMap::new();
        for (name, raw) in raw.environments {
            let mapping = environment(&sources, raw)
                .map_err(|error| format!("{collection} › {name}: {error}"))?;
            environments.insert(name, mapping);
        }
        collections.push((dir, environments));
    }
    let sources = sources
        .into_iter()
        .map(|(name, source)| SourceInfo {
            name,
            kind: match source {
                Source::OnePassword { vault, .. } => SourceKind::OnePassword { vault },
                Source::EnvFile(path) => SourceKind::EnvFile(path),
            },
        })
        .collect();
    Ok(UserConfig {
        collections,
        sources,
    })
}

/// A mapping entry as written in the config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValue {
    /// `op://…` or `env://source/KEY`.
    Reference(String),
    /// `{value: …}`.
    Value(String),
}

impl ConfigValue {
    fn to_yaml(&self) -> serde_yaml::Value {
        match self {
            Self::Reference(reference) => serde_yaml::Value::String(reference.clone()),
            Self::Value(value) => {
                let mut map = serde_yaml::Mapping::new();
                map.insert("value".into(), value.clone().into());
                serde_yaml::Value::Mapping(map)
            }
        }
    }

    fn from_yaml(value: &serde_yaml::Value) -> Option<Self> {
        match value {
            serde_yaml::Value::String(reference) => Some(Self::Reference(reference.clone())),
            serde_yaml::Value::Mapping(map) => map
                .get("value")
                .and_then(serde_yaml::Value::as_str)
                .map(|value| Self::Value(value.to_string())),
            _ => None,
        }
    }
}

/// A new source for [`add_source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewSource {
    EnvFile(PathBuf),
    OnePassword { vault: String },
}

/// Set (or with `None` remove) one variable's mapping and return the previous entry.
/// The file is re-validated after the edit and restored if it no longer loads.
pub fn set_var(
    path: &Path,
    collection: &Path,
    environment: &str,
    var: &str,
    value: Option<&ConfigValue>,
) -> Result<Option<ConfigValue>, String> {
    edit_config(path, |root, config_dir| {
        let collections = child_map(root, "collections");
        let key = collection_key(collections, collection, config_dir);
        let environments = child_map(child_map(collections, &key), "environments");
        let vars = child_map(child_map(environments, environment), "vars");
        let previous = vars.get(var).and_then(ConfigValue::from_yaml);
        match value {
            Some(value) => {
                vars.insert(var.into(), value.to_yaml());
            }
            None => {
                vars.remove(var);
            }
        }
        Ok(previous)
    })
}

/// Add a named source; fails if the name is taken.
pub fn add_source(path: &Path, name: &str, source: &NewSource) -> Result<(), String> {
    edit_config(path, |root, _| {
        let sources = child_map(root, "sources");
        if sources.contains_key(name) {
            return Err(format!("a source named '{name}' already exists"));
        }
        let mut entry = serde_yaml::Mapping::new();
        match source {
            NewSource::EnvFile(file) => {
                entry.insert("env_file".into(), abbreviate_home(file).into());
            }
            NewSource::OnePassword { vault } => {
                let mut op = serde_yaml::Mapping::new();
                op.insert("vault".into(), vault.clone().into());
                entry.insert("onepassword".into(), op.into());
            }
        }
        sources.insert(name.into(), entry.into());
        Ok(())
    })
}

fn edit_config<T>(
    path: &Path,
    edit: impl FnOnce(&mut serde_yaml::Mapping, &Path) -> Result<T, String>,
) -> Result<T, String> {
    let config_dir = path.parent().unwrap_or(Path::new("."));
    let original = match fs::read_to_string(path) {
        Ok(raw) => Some(raw),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let mut root = match original.as_deref().map(str::trim) {
        None | Some("") => serde_yaml::Mapping::new(),
        Some(raw) => match serde_yaml::from_str::<serde_yaml::Value>(raw) {
            Ok(serde_yaml::Value::Mapping(map)) => map,
            Ok(_) => return Err(format!("{}: expected a mapping at the top", path.display())),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        },
    };
    let result = edit(&mut root, config_dir)?;
    let text = serde_yaml::to_string(&serde_yaml::Value::Mapping(root))
        .map_err(|error| error.to_string())?;
    // Reject an edit that would leave the config unreadable.
    parse(&text, config_dir)?;
    fs::create_dir_all(config_dir).map_err(|error| format!("{}: {error}", config_dir.display()))?;
    if let Some(original) = &original {
        let backup = path.with_extension("yaml.bak");
        fs::write(&backup, original).map_err(|error| format!("{}: {error}", backup.display()))?;
    }
    fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(result)
}

/// The child mapping under `key`, created (or replaced if not a mapping) when needed.
fn child_map<'a>(map: &'a mut serde_yaml::Mapping, key: &str) -> &'a mut serde_yaml::Mapping {
    let entry = map
        .entry(key.into())
        .or_insert_with(|| serde_yaml::Mapping::new().into());
    if !entry.is_mapping() {
        *entry = serde_yaml::Mapping::new().into();
    }
    entry.as_mapping_mut().expect("just ensured a mapping")
}

/// The existing key naming this collection, else its path with `~` for the home dir.
fn collection_key(
    collections: &serde_yaml::Mapping,
    collection: &Path,
    config_dir: &Path,
) -> String {
    let target = canonical(collection);
    collections
        .keys()
        .filter_map(serde_yaml::Value::as_str)
        .find(|key| canonical(&expand(Path::new(key), config_dir)) == target)
        .map(str::to_string)
        .unwrap_or_else(|| abbreviate_home(&target))
}

fn abbreviate_home(path: &Path) -> String {
    match home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn environment(
    sources: &BTreeMap<String, Source>,
    raw: RawEnvironment,
) -> Result<EnvMapping, String> {
    let include = raw
        .include
        .into_iter()
        .map(|name| match sources.get(&name) {
            Some(Source::EnvFile(path)) => Ok((name, path.clone())),
            Some(Source::OnePassword { .. }) => Err(format!(
                "include '{name}': only env_file sources can be included; map 1Password fields in vars"
            )),
            None => Err(format!("include '{name}': no such source")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let vars = raw
        .vars
        .into_iter()
        .map(|(name, raw)| {
            let binding = match raw {
                RawBinding::Value(value) => Binding::Value(value.value),
                RawBinding::Reference(reference) => {
                    binding(sources, &reference).map_err(|error| format!("{name}: {error}"))?
                }
            };
            Ok((name, binding))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    Ok(EnvMapping {
        danger: raw.danger,
        include,
        vars,
    })
}

fn binding(sources: &BTreeMap<String, Source>, reference: &str) -> Result<Binding, String> {
    if let Some(rest) = reference.strip_prefix("op://") {
        let vault = rest.split('/').next().unwrap_or_default();
        if rest.split('/').filter(|part| !part.is_empty()).count() < 3 {
            return Err(format!("'{reference}' must be op://vault/item/field"));
        }
        // The account comes from the source declaring this vault, if any.
        let account = sources.values().find_map(|source| match source {
            Source::OnePassword {
                vault: declared,
                account,
            } if declared == vault => Some(account.clone()),
            _ => None,
        });
        return Ok(Binding::OnePassword {
            reference: reference.to_string(),
            account: account.flatten(),
        });
    }
    if let Some(rest) = reference.strip_prefix("env://") {
        let (source, key) = rest
            .split_once('/')
            .filter(|(source, key)| !source.is_empty() && !key.is_empty())
            .ok_or_else(|| format!("'{reference}' must be env://source/KEY"))?;
        return match sources.get(source) {
            Some(Source::EnvFile(path)) => Ok(Binding::EnvFile {
                source: source.to_string(),
                path: path.clone(),
                key: key.to_string(),
            }),
            Some(Source::OnePassword { .. }) => {
                Err(format!("'{source}' is a 1Password source; use op://…"))
            }
            None => Err(format!("no source named '{source}'")),
        };
    }
    Err(format!(
        "'{reference}': use op://vault/item/field, env://source/KEY or {{value: …}}"
    ))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Expand `~/` and resolve a relative path against `base`.
fn expand(path: &Path, base: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"
sources:
  op-prod: {onepassword: {vault: Prod, account: team.1password.com}}
  op-shared: {onepassword: {vault: Shared}}
  local: {env_file: my-api/local.env}
  common: {env_file: /secure/common.env}
collections:
  /work/MyApi:
    environments:
      Production:
        danger: true
        include: [common]
        vars:
          apiSecret: op://Prod/My API/secret
          shared: op://Shared/item/field
          clientId: env://local/CLIENT_ID
          tenant: {value: example}
      Local: {}
"#;

    #[test]
    fn parses_sources_includes_and_bindings() {
        let config = parse(CONFIG, Path::new("/home/me/.config/rtui")).unwrap();
        let environments = config.for_collection(Path::new("/work/MyApi")).unwrap();
        let prod = &environments["Production"];
        assert!(prod.danger);
        assert_eq!(
            prod.include,
            [("common".to_string(), PathBuf::from("/secure/common.env"))]
        );
        assert_eq!(
            prod.vars["apiSecret"],
            Binding::OnePassword {
                reference: "op://Prod/My API/secret".into(),
                account: Some("team.1password.com".into()),
            }
        );
        assert_eq!(
            prod.vars["shared"],
            Binding::OnePassword {
                reference: "op://Shared/item/field".into(),
                account: None,
            }
        );
        assert_eq!(
            prod.vars["clientId"],
            Binding::EnvFile {
                source: "local".into(),
                path: "/home/me/.config/rtui/my-api/local.env".into(),
                key: "CLIENT_ID".into(),
            }
        );
        assert_eq!(prod.vars["tenant"], Binding::Value("example".into()));
        assert_eq!(prod.badge(), "1p+env");
        assert_eq!(prod.vars["apiSecret"].origin(), "1p · Prod");
        assert!(environments["Local"].is_empty());
        assert!(config.for_collection(Path::new("/work/Other")).is_none());
    }

    #[test]
    fn edits_round_trip_and_invalid_edits_leave_the_file_alone() {
        let dir = std::env::temp_dir().join(format!("rtui-map-edit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("MyApi")).unwrap();
        let path = dir.join("config.yaml");
        let collection = dir.join("MyApi");

        add_source(&path, "local", &NewSource::EnvFile(dir.join("local.env"))).unwrap();
        add_source(
            &path,
            "op-prod",
            &NewSource::OnePassword {
                vault: "Prod".into(),
            },
        )
        .unwrap();
        assert!(add_source(&path, "local", &NewSource::EnvFile("x".into())).is_err());

        let reference = ConfigValue::Reference("env://local/CLIENT_ID".into());
        assert_eq!(
            set_var(
                &path,
                &collection,
                "Production",
                "clientId",
                Some(&reference)
            ),
            Ok(None)
        );
        let value = ConfigValue::Value("example".into());
        set_var(&path, &collection, "Production", "realm", Some(&value)).unwrap();
        let op = ConfigValue::Reference("op://Prod/item/field".into());
        assert_eq!(
            set_var(&path, &collection, "Production", "clientId", Some(&op)),
            Ok(Some(reference.clone()))
        );

        let config = load_user_config(&path).unwrap();
        let prod = &config.for_collection(&collection).unwrap()["Production"];
        assert_eq!(prod.vars["realm"], Binding::Value("example".into()));
        assert!(matches!(prod.vars["clientId"], Binding::OnePassword { .. }));
        assert_eq!(config.sources.len(), 2);

        let before = fs::read_to_string(&path).unwrap();
        let broken = ConfigValue::Reference("env://nope/KEY".into());
        assert!(set_var(&path, &collection, "Production", "x", Some(&broken)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), before);

        assert_eq!(
            set_var(&path, &collection, "Production", "realm", None),
            Ok(Some(value))
        );
        let config = load_user_config(&path).unwrap();
        assert!(
            !config.for_collection(&collection).unwrap()["Production"]
                .vars
                .contains_key("realm")
        );
        assert!(path.with_extension("yaml.bak").exists());
    }

    #[test]
    fn rejects_unknown_sources_and_malformed_references() {
        for (vars, expected) in [
            ("{a: env://missing/KEY}", "no source named"),
            ("{a: env://op-prod/KEY}", "1Password source"),
            ("{a: op://Prod/item}", "op://vault/item/field"),
            ("{a: plain}", "use op://"),
        ] {
            let raw = format!(
                "sources: {{op-prod: {{onepassword: {{vault: Prod}}}}}}\ncollections: {{/c: {{environments: {{E: {{vars: {vars}}}}}}}}}"
            );
            let error = parse(&raw, Path::new("/")).unwrap_err();
            assert!(error.contains(expected), "{vars}: {error}");
        }
        let include_op = "sources: {p: {onepassword: {vault: P}}}\ncollections: {/c: {environments: {E: {include: [p]}}}}";
        assert!(
            parse(include_op, Path::new("/"))
                .unwrap_err()
                .contains("only env_file")
        );
    }
}
