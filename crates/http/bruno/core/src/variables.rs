//! Which `{{variables}}` a request uses and where their values come from.
use std::collections::HashMap;

use crate::bruno::model::Auth;
use crate::bruno::{self, Collection, Environment, VarContext};

/// One variable a request references, with its resolved value and origin.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub value: String,
    pub secret: bool,
    pub source: &'static str,
}

pub fn request_variables(request: &bruno::Request, context: &VarContext) -> Vec<Entry> {
    let mut names = Vec::new();
    collect_placeholders(&request.url, &mut names);
    collect_placeholders(&request.body, &mut names);
    for entry in &request.headers {
        collect_placeholders(&entry.value, &mut names);
    }
    for entry in &request.path_params {
        collect_placeholders(&entry.value, &mut names);
    }
    for entry in &request.query_params {
        collect_placeholders(&entry.value, &mut names);
    }
    if let Auth::Bearer(token) = &request.auth {
        collect_placeholders(token, &mut names);
    }

    names
        .into_iter()
        .map(|name| Entry {
            value: context.resolve(&name).unwrap_or_default().to_string(),
            secret: context.is_secret(&name),
            source: context.source(&name),
            name,
        })
        .collect()
}

pub fn secret_values(
    collection: &Collection,
    environment: Option<&Environment>,
    overrides: &HashMap<String, String>,
) -> Vec<String> {
    let mut values = collection.process_env.values().cloned().collect::<Vec<_>>();
    values.extend(collection.secrets.vars.values().cloned());
    values.extend(
        overrides
            .iter()
            .filter(|(name, _)| {
                collection.secrets.vars.contains_key(*name)
                    || bruno::process_env_name(name).is_some()
            })
            .map(|(_, value)| value.clone()),
    );
    if let Some(environment) = environment {
        values.extend(
            environment
                .vars
                .iter()
                .filter(|entry| environment.is_secret(&entry.name))
                .map(|entry| entry.value.clone()),
        );
        values.extend(
            overrides
                .iter()
                .filter(|(name, _)| environment.is_secret(name))
                .map(|(_, value)| value.clone()),
        );
    }
    values.sort();
    values.dedup();
    values
}

pub fn collect_placeholders(input: &str, out: &mut Vec<String>) {
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        let after_start = &rest[start + 2..];
        let Some(end) = after_start.find("}}") else {
            break;
        };
        let name = after_start[..end].trim();
        if !name.is_empty() && !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
        rest = &after_start[end + 2..];
    }
}

/// Placeholders used anywhere in the collection's requests and defaults.
pub fn collect_collection_placeholders(collection: &Collection, out: &mut Vec<String>) {
    fn walk(nodes: &[bruno::Node], out: &mut Vec<String>) {
        for node in nodes {
            match node {
                bruno::Node::Folder { children, .. } => walk(children, out),
                bruno::Node::Request(request) => {
                    collect_placeholders(&request.url, out);
                    collect_placeholders(&request.body, out);
                    if let Auth::Bearer(token) = &request.auth {
                        collect_placeholders(token, out);
                    }
                    for entry in request
                        .headers
                        .iter()
                        .chain(&request.path_params)
                        .chain(&request.query_params)
                    {
                        collect_placeholders(&entry.value, out);
                    }
                }
            }
        }
    }
    walk(&collection.nodes, out);
    for entry in collection.headers.iter().chain(&collection.vars) {
        collect_placeholders(&entry.value, out);
    }
    if let Auth::Bearer(token) = &collection.auth {
        collect_placeholders(token, out);
    }
}

/// Variables set by response mappings (rtui's or simple `bru.setVar` ones).
pub fn runtime_variable_names(collection: &Collection) -> std::collections::HashSet<String> {
    fn walk(nodes: &[bruno::Node], out: &mut std::collections::HashSet<String>) {
        for node in nodes {
            match node {
                bruno::Node::Folder { children, .. } => walk(children, out),
                bruno::Node::Request(request) => {
                    out.extend(
                        request
                            .post_response_mappings
                            .iter()
                            .map(|mapping| mapping.name.clone()),
                    );
                }
            }
        }
    }
    let mut names = collection
        .post_response_mappings
        .iter()
        .map(|mapping| mapping.name.clone())
        .collect();
    walk(&collection.nodes, &mut names);
    names
}
