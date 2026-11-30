//! Discovered collections, their request trees and the user's secret config.
use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use crate::bruno::model::Auth;
use crate::bruno::{Collection, Method, Node, Request};
use crate::secret_map::{self, SourceInfo};
use crate::security::redact_header_value;

#[derive(Debug, Clone, Serialize)]
pub struct CollectionInfo {
    pub name: String,
    pub path: String,
    pub environments: Vec<String>,
    pub requests: usize,
}

/// One request of a collection tree; `id` is how the CLI and API address it.
#[derive(Debug, Clone, Serialize)]
pub struct RequestInfo {
    /// Path relative to the collection for `.bru` files, else the request name.
    pub id: String,
    pub name: String,
    pub method: Method,
    pub folder: Vec<String>,
}

pub fn info(collection: &Collection) -> CollectionInfo {
    CollectionInfo {
        name: collection.name.clone(),
        path: collection.path.display().to_string(),
        environments: collection
            .environments
            .iter()
            .map(|environment| environment.name.clone())
            .collect(),
        requests: requests(collection).len(),
    }
}

pub fn request_id(collection: &Collection, request: &Request) -> String {
    match request.path.strip_prefix(&collection.path) {
        Ok(relative) if request.path.extension().is_some_and(|ext| ext == "bru") => {
            relative.display().to_string()
        }
        _ => request.name.clone(),
    }
}

/// Every request of the tree, depth first, in display order.
pub fn requests(collection: &Collection) -> Vec<RequestInfo> {
    fn walk(
        collection: &Collection,
        nodes: &[Node],
        folder: &mut Vec<String>,
        out: &mut Vec<RequestInfo>,
    ) {
        for node in nodes {
            match node {
                Node::Folder { name, children } => {
                    folder.push(name.clone());
                    walk(collection, children, folder, out);
                    folder.pop();
                }
                Node::Request(request) => out.push(RequestInfo {
                    id: request_id(collection, request),
                    name: request.name.clone(),
                    method: request.method,
                    folder: folder.clone(),
                }),
            }
        }
    }
    let mut out = Vec::new();
    walk(collection, &collection.nodes, &mut Vec::new(), &mut out);
    out
}

/// The request addressed by `id` (see [`RequestInfo::id`]).
pub fn find_request<'a>(collection: &'a Collection, id: &str) -> Option<&'a Request> {
    fn walk<'a>(collection: &Collection, nodes: &'a [Node], id: &str) -> Option<&'a Request> {
        nodes.iter().find_map(|node| match node {
            Node::Folder { children, .. } => walk(collection, children, id),
            Node::Request(request) => (request_id(collection, request) == id).then_some(request),
        })
    }
    walk(collection, &collection.nodes, id)
}

/// A request safe to print: sensitive header values and literal bearer tokens are
/// masked; `{{placeholders}}` stay as they are.
pub fn redact_request(request: &Request) -> Request {
    let mut request = request.clone();
    for entry in &mut request.headers {
        entry.value = redact_header_value(&entry.name, &entry.value);
    }
    if let Auth::Bearer(token) = &mut request.auth
        && !(token.trim().starts_with("{{") && token.trim().ends_with("}}"))
    {
        *token = "********".into();
    }
    for example in &mut request.examples {
        for entry in &mut example.headers {
            entry.value = redact_header_value(&entry.name, &entry.value);
        }
    }
    request
}

/// Attach the user's secret mapping (`~/.config/rtui/config.yaml`) to collections and
/// return the declared sources.
pub fn apply_user_config(
    collections: &mut [Collection],
    path: Option<&Path>,
) -> Result<Vec<SourceInfo>, String> {
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    apply_user_config_from(collections, path)
}

pub fn apply_user_config_from(
    collections: &mut [Collection],
    path: &Path,
) -> Result<Vec<SourceInfo>, String> {
    let config = secret_map::load_user_config(path);
    for collection in collections {
        collection.secrets.environments = match &config {
            Ok(config) => config
                .for_collection(&collection.path)
                .cloned()
                .unwrap_or_default(),
            Err(_) => HashMap::new(),
        };
    }
    config.map(|config| config.sources)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::bruno::parser::parse_request;

    #[test]
    fn requests_are_found_by_relative_path_and_shown_masked() {
        let path = PathBuf::from("/c/users/get.bru");
        let request = parse_request(
            "meta {\n  name: Get\n}\n\nget {\n  url: https://api.example.com\n  auth: bearer\n}\n\nauth:bearer {\n  token: literal-token\n}\n\nheaders {\n  X-Api-Key: k3y\n  Accept: json\n}\n",
            &path,
        )
        .unwrap();
        let collection = Collection {
            name: "c".into(),
            path: PathBuf::from("/c"),
            auth: Auth::None,
            headers: vec![],
            vars: vec![],
            nodes: vec![Node::Folder {
                name: "users".into(),
                children: vec![Node::Request(request)],
            }],
            environments: vec![],
            post_response_mappings: vec![],
            process_env: HashMap::new(),
            secrets: Default::default(),
        };
        let listed = requests(&collection);
        assert_eq!(listed[0].id, "users/get.bru");
        assert_eq!(listed[0].folder, vec!["users".to_string()]);

        let shown = redact_request(find_request(&collection, "users/get.bru").unwrap());
        let text = format!("{shown:?}");
        assert!(
            !text.contains("k3y") && !text.contains("literal-token"),
            "{text}"
        );
        assert!(text.contains("json"));
        assert_eq!(shown.auth, Auth::Bearer("********".into()));
    }
}
