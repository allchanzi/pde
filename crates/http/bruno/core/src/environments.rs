//! Environments of a collection and the secret mapping applied when one is active.
use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::bruno::model::SecretConfig;
use crate::bruno::{self, Collection, Entry};
use crate::isolated::{self, Isolation};
use crate::secret_map::{Binding, EnvMapping};

/// Secret-source facts the environments pane shows.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    /// Source badge per environment, aligned with the collection's environments, and
    /// whether it is marked `danger`.
    pub badges: Vec<(String, bool)>,
    /// The active environment's secret keys with a status word (`ok`, `missing`, …).
    pub secrets: Vec<(String, String)>,
}

/// An environment as listed by the CLI and API: secret values are masked.
#[derive(Debug, Clone, Serialize)]
pub struct EnvironmentInfo {
    pub name: String,
    pub badge: String,
    pub danger: bool,
    pub vars: Vec<Entry>,
}

/// A secret name with its reference (never its value) and status.
#[derive(Debug, Clone, Serialize)]
pub struct SecretInfo {
    pub name: String,
    /// `op://…` or `env://source/key` for mapped names; `None` for `.env` keys.
    pub reference: Option<String>,
    pub status: String,
}

/// Expand an environment's mapping into per-key references: `include` keys are
/// listed by the helper (values never come back). Returns listing errors too.
pub fn resolve_bindings(
    mapping: &EnvMapping,
    isolation: &Isolation,
) -> (BTreeMap<String, Binding>, Vec<String>) {
    let mut bindings = BTreeMap::new();
    let mut errors = Vec::new();
    for (source, path) in &mapping.include {
        match isolated::list_keys(isolation, path) {
            Ok(keys) => bindings.extend(keys.into_iter().map(|key| {
                (
                    key.clone(),
                    Binding::EnvFile {
                        source: source.clone(),
                        path: path.clone(),
                        key,
                    },
                )
            })),
            Err(error) => errors.push(error),
        }
    }
    bindings.extend(mapping.vars.clone());
    (bindings, errors)
}

/// Tell interpolation which names stay placeholders and which plain values apply.
pub fn apply_bindings(secrets: &mut SecretConfig, bindings: &BTreeMap<String, Binding>) {
    secrets.vars.clear();
    secrets.deferred.clear();
    for (name, binding) in bindings {
        match binding {
            Binding::Value(value) => {
                secrets.vars.insert(name.clone(), value.clone());
            }
            Binding::OnePassword { .. } => {
                secrets.deferred.insert(name.clone(), "1password");
            }
            Binding::EnvFile { .. } => {
                secrets.deferred.insert(name.clone(), "env file");
            }
        }
    }
}

pub fn summary(
    collection: &Collection,
    bindings: &BTreeMap<String, Binding>,
    overrides: &HashMap<String, String>,
) -> Summary {
    let badges = collection
        .environments
        .iter()
        .map(|environment| {
            let mapping = collection.secrets.mapping(&environment.name);
            (mapping.badge().to_string(), mapping.danger)
        })
        .collect();
    let secrets = if bindings.is_empty() {
        // No mapping: Bruno's own `.env`, by referenced key.
        let mut keys = bruno::process_env_references(collection);
        keys.extend(collection.process_env.keys().cloned());
        keys.into_iter()
            .map(|key| {
                let present = collection
                    .process_env
                    .get(&key)
                    .is_some_and(|value| !value.is_empty());
                let status = if overrides.contains_key(&format!("process.env.{key}")) {
                    "session"
                } else if present {
                    "ok"
                } else {
                    "missing"
                };
                (key, status.to_string())
            })
            .collect()
    } else {
        bindings
            .iter()
            .map(|(name, binding)| {
                let status = if overrides.contains_key(name) {
                    "session".to_string()
                } else {
                    binding.origin()
                };
                (name.clone(), status)
            })
            .collect()
    };
    Summary { badges, secrets }
}

/// The collection's environments with secret variable values masked.
pub fn list(collection: &Collection) -> Vec<EnvironmentInfo> {
    collection
        .environments
        .iter()
        .map(|environment| {
            let mapping = collection.secrets.mapping(&environment.name);
            EnvironmentInfo {
                name: environment.name.clone(),
                badge: mapping.badge().to_string(),
                danger: mapping.danger,
                vars: environment
                    .vars
                    .iter()
                    .map(|entry| Entry {
                        value: if environment.is_secret(&entry.name) {
                            "********".into()
                        } else {
                            entry.value.clone()
                        },
                        ..entry.clone()
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Secret names for the active environment: mapped references, or `.env` keys.
pub fn secrets(
    collection: &Collection,
    bindings: &BTreeMap<String, Binding>,
    overrides: &HashMap<String, String>,
) -> Vec<SecretInfo> {
    summary(collection, bindings, overrides)
        .secrets
        .into_iter()
        .map(|(name, status)| SecretInfo {
            reference: bindings.get(&name).map(Binding::reference),
            name,
            status,
        })
        .collect()
}
