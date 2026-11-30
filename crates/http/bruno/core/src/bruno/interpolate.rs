use std::collections::{BTreeSet, HashMap, HashSet};

use super::model::{Auth, Collection, Entry, Environment, Node, Request};

/// A reference to a `{{var}}` that could not be resolved (absent or empty value).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MissingVar {
    pub name: String,
    pub secret: bool,
}

/// Resolved variable values plus the set of names marked secret, used to expand
/// `{{var}}` placeholders and report which ones are still missing.
#[derive(Debug, Clone, Default)]
pub struct VarContext {
    values: HashMap<String, String>,
    secrets: HashSet<String>,
    sources: HashMap<String, &'static str>,
    /// Resolved by the isolated helper; their placeholders are kept as-is.
    deferred: HashSet<String>,
}

impl VarContext {
    /// Build the context: collection vars are the base, the selected environment
    /// overrides them, and session-entered overrides win over everything.
    pub fn build(
        collection: &Collection,
        environment: Option<&Environment>,
        overrides: &HashMap<String, String>,
    ) -> Self {
        let mut values = HashMap::new();
        let mut secrets = HashSet::new();
        let mut sources = HashMap::new();

        // `.env` values live in their own `process.env.*` namespace (Bruno-compatible)
        // and are always treated as secret so they stay masked in the missing-var prompt.
        for (name, value) in &collection.process_env {
            let key = format!("process.env.{name}");
            secrets.insert(key.clone());
            sources.insert(key.clone(), ".env");
            values.insert(key, value.clone());
        }

        for entry in &collection.vars {
            if entry.enabled {
                sources.insert(entry.name.clone(), "collection");
                values.insert(entry.name.clone(), entry.value.clone());
            }
        }
        if let Some(environment) = environment {
            for entry in &environment.vars {
                if entry.enabled {
                    sources.insert(entry.name.clone(), "environment");
                    values.insert(entry.name.clone(), entry.value.clone());
                }
            }
            for secret in &environment.secret_vars {
                secrets.insert(secret.clone());
            }
        }
        // Mapped values beat the environment file; session overrides beat both.
        for (name, value) in &collection.secrets.vars {
            sources.insert(name.clone(), "mapping");
            values.insert(name.clone(), value.clone());
        }
        let mut deferred = HashSet::new();
        for (name, label) in &collection.secrets.deferred {
            if !overrides.contains_key(name) {
                values.remove(name);
                secrets.insert(name.clone());
                sources.insert(name.clone(), label);
                deferred.insert(name.clone());
            }
        }
        for (name, value) in overrides {
            sources.insert(name.clone(), "session");
            values.insert(name.clone(), value.clone());
        }

        Self {
            values,
            secrets,
            sources,
            deferred,
        }
    }

    pub fn resolve(&self, name: &str) -> Option<&str> {
        self.values
            .get(name)
            .or_else(|| {
                process_env_name(name)
                    .and_then(|name| self.values.get(&format!("process.env.{name}")))
            })
            .map(String::as_str)
    }

    pub fn is_secret(&self, name: &str) -> bool {
        self.secrets.contains(name) || process_env_name(name).is_some()
    }

    pub fn source(&self, name: &str) -> &'static str {
        if name.trim_start().starts_with('?') {
            "prompt"
        } else if process_env_name(name).is_some() && self.resolve(name).is_some() {
            ".env"
        } else {
            self.sources.get(name).copied().unwrap_or("unresolved")
        }
    }

    /// Expand `{{var}}` placeholders in `input`, appending any unresolved references to
    /// `missing` (deduplicated by the caller).
    pub fn expand(&self, input: &str, missing: &mut Vec<MissingVar>) -> String {
        let mut output = String::with_capacity(input.len());
        let bytes = input.as_bytes();
        let mut index = 0;

        while index < bytes.len() {
            if input[index..].starts_with("{{")
                && let Some(end) = input[index + 2..].find("}}")
            {
                let name = input[index + 2..index + 2 + end].trim();
                if self.deferred.contains(name) {
                    output.push_str(&input[index..index + 2 + end + 2]);
                    index += 2 + end + 2;
                    continue;
                }
                match self.resolve(name) {
                    Some(value) if !value.is_empty() => output.push_str(value),
                    _ => {
                        push_missing(
                            missing,
                            MissingVar {
                                name: name.to_string(),
                                secret: self.secrets.contains(name)
                                    || process_env_name(name).is_some()
                                    || name.trim_start().starts_with('?'),
                            },
                        );
                        // Leave the placeholder in place so the user can see it.
                        output.push_str(&input[index..index + 2 + end + 2]);
                    }
                }
                index += 2 + end + 2;
                continue;
            }
            let ch = input[index..].chars().next().unwrap();
            output.push(ch);
            index += ch.len_utf8();
        }

        output
    }
}

/// Return the dotenv key from either Bruno's dot or bracket process-env notation.
pub fn process_env_name(reference: &str) -> Option<&str> {
    if let Some(name) = reference.strip_prefix("process.env.") {
        return (!name.is_empty()).then_some(name);
    }

    let inner = reference.strip_prefix("process.env[")?.strip_suffix(']')?;
    let name = inner
        .strip_prefix('\'')
        .and_then(|inner| inner.strip_suffix('\''))
        .or_else(|| {
            inner
                .strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
        })?;
    (!name.is_empty()).then_some(name)
}

/// Every `process.env` name the collection's templates reference: requests, examples,
/// collection defaults, and environment values.
pub fn process_env_references(collection: &Collection) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let scan_entries = |entries: &[Entry], names: &mut BTreeSet<String>| {
        for entry in entries {
            scan_process_env(&entry.value, names);
        }
    };
    scan_entries(&collection.headers, &mut names);
    scan_entries(&collection.vars, &mut names);
    if let Auth::Bearer(token) = &collection.auth {
        scan_process_env(token, &mut names);
    }
    for environment in &collection.environments {
        scan_entries(&environment.vars, &mut names);
    }

    fn scan_nodes(nodes: &[Node], names: &mut BTreeSet<String>) {
        for node in nodes {
            match node {
                Node::Folder { children, .. } => scan_nodes(children, names),
                Node::Request(request) => scan_request(request, names),
            }
        }
    }
    fn scan_request(request: &Request, names: &mut BTreeSet<String>) {
        scan_process_env(&request.url, names);
        scan_process_env(&request.body, names);
        if let Auth::Bearer(token) = &request.auth {
            scan_process_env(token, names);
        }
        for entry in request
            .headers
            .iter()
            .chain(&request.path_params)
            .chain(&request.query_params)
        {
            scan_process_env(&entry.value, names);
        }
        for example in &request.examples {
            scan_process_env(&example.url, names);
            scan_process_env(&example.body, names);
            for entry in example.headers.iter().chain(&example.query_params) {
                scan_process_env(&entry.value, names);
            }
        }
    }
    scan_nodes(&collection.nodes, &mut names);
    names
}

fn scan_process_env(input: &str, names: &mut BTreeSet<String>) {
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        if let Some(name) = process_env_name(after[..end].trim()) {
            names.insert(name.to_string());
        }
        rest = &after[end + 2..];
    }
}

fn push_missing(missing: &mut Vec<MissingVar>, var: MissingVar) {
    if !missing.iter().any(|existing| existing.name == var.name) {
        missing.push(var);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_process_env_references() {
        let mut names = BTreeSet::new();
        scan_process_env(
            "Bearer {{process.env.API_KEY}} {{ process.env['DB'] }} {{url}} {{process.env.API_KEY}}",
            &mut names,
        );
        assert_eq!(
            names,
            BTreeSet::from(["API_KEY".to_string(), "DB".to_string()])
        );
    }

    #[test]
    fn parses_process_environment_reference_styles() {
        assert_eq!(process_env_name("process.env.TOKEN"), Some("TOKEN"));
        assert_eq!(
            process_env_name("process.env['example.test']"),
            Some("example.test")
        );
        assert_eq!(
            process_env_name("process.env[\"example.test\"]"),
            Some("example.test")
        );
        assert_eq!(process_env_name("process.env[]"), None);
    }
}
