use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;
use walkdir::{DirEntry, WalkDir};

use crate::bruno::model::{Auth, RequestType};
use crate::bruno::{BodyMode, Collection, Entry, Method, Node, Request, RequestExample};

#[derive(Debug, Default, Deserialize)]
struct OpenApiSpec {
    #[serde(default)]
    info: OpenApiInfo,
    #[serde(default)]
    servers: Vec<OpenApiServer>,
    #[serde(default)]
    paths: std::collections::BTreeMap<String, OpenApiPathItem>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiInfo {
    #[serde(default)]
    title: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiServer {
    #[serde(default)]
    url: String,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiPathItem {
    #[serde(rename = "get")]
    get: Option<OpenApiOperation>,
    #[serde(rename = "post")]
    post: Option<OpenApiOperation>,
    #[serde(rename = "put")]
    put: Option<OpenApiOperation>,
    #[serde(rename = "patch")]
    patch: Option<OpenApiOperation>,
    #[serde(rename = "delete")]
    delete: Option<OpenApiOperation>,
    #[serde(rename = "head")]
    head: Option<OpenApiOperation>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiOperation {
    #[serde(default)]
    #[serde(rename = "operationId")]
    operation_id: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    parameters: Vec<OpenApiParameter>,
    #[serde(default)]
    #[serde(rename = "requestBody")]
    request_body: Option<OpenApiRequestBody>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiParameter {
    #[serde(default)]
    name: String,
    #[serde(default)]
    #[serde(rename = "in")]
    location: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    example: Option<serde_yaml::Value>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiRequestBody {
    #[serde(default)]
    content: std::collections::BTreeMap<String, OpenApiMediaType>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiMediaType {
    #[serde(default)]
    example: Option<serde_yaml::Value>,
    #[serde(default)]
    examples: std::collections::BTreeMap<String, OpenApiExample>,
    #[serde(default)]
    schema: Option<OpenApiSchema>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiExample {
    #[serde(default)]
    value: Option<serde_yaml::Value>,
}

#[derive(Debug, Default, Deserialize)]
struct OpenApiSchema {
    #[serde(default)]
    example: Option<serde_yaml::Value>,
}

pub fn discover(root: &Path) -> Result<Vec<Collection>> {
    let mut collections = Vec::new();

    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            !matches!(
                entry.file_name().to_str(),
                Some("node_modules") | Some(".git")
            ) && !is_linked_worktree(entry)
        })
        .filter_map(Result::ok)
    {
        if is_openapi_manifest(&entry) {
            match load_collection(entry.path()) {
                Ok(collection) => collections.push(collection),
                Err(error) => eprintln!("skipping {}: {error:#}", entry.path().display()),
            }
        }
    }

    collections.sort_by_key(|a| a.name.to_lowercase());
    Ok(collections)
}

fn is_linked_worktree(entry: &DirEntry) -> bool {
    entry.file_type().is_dir() && entry.depth() > 0 && entry.path().join(".git").is_file()
}

fn is_openapi_manifest(entry: &DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy().to_lowercase();
    matches!(
        name.as_str(),
        "openapi.yaml" | "openapi.yml" | "openapi.json"
    )
}

pub fn load_collection(path: &Path) -> Result<Collection> {
    let manifest_raw =
        fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let spec: OpenApiSpec = serde_yaml::from_str(&manifest_raw)
        .with_context(|| format!("parsing {}", path.display()))?;
    let root = path.parent().unwrap_or(path);
    let base_url = spec
        .servers
        .first()
        .map(|server| server.url.clone())
        .unwrap_or_default();
    let name = spec
        .info
        .title
        .as_ref()
        .filter(|title| !title.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            root.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "openapi".to_string())
        });

    let nodes = load_nodes(&spec, &base_url);

    Ok(Collection {
        name,
        path: root.to_path_buf(),
        auth: Auth::None,
        headers: vec![],
        vars: vec![],
        nodes,
        environments: vec![],
        post_response_mappings: vec![],
        process_env: std::collections::HashMap::new(),
        secrets: Default::default(),
    })
}

fn load_nodes(spec: &OpenApiSpec, base_url: &str) -> Vec<Node> {
    let mut folders: std::collections::BTreeMap<String, Vec<Node>> =
        std::collections::BTreeMap::new();

    for (path, item) in &spec.paths {
        for (method, operation) in operations(item) {
            let request = build_request(path, method, operation, base_url);
            let folder = operation
                .tags
                .first()
                .cloned()
                .unwrap_or_else(|| "Operations".to_string());
            folders
                .entry(folder)
                .or_default()
                .push(Node::Request(request));
        }
    }

    folders
        .into_iter()
        .map(|(name, children)| Node::Folder { name, children })
        .collect()
}

fn operations(item: &OpenApiPathItem) -> Vec<(Method, &OpenApiOperation)> {
    let mut ops = Vec::new();
    if let Some(operation) = item.get.as_ref() {
        ops.push((Method::Get, operation));
    }
    if let Some(operation) = item.post.as_ref() {
        ops.push((Method::Post, operation));
    }
    if let Some(operation) = item.put.as_ref() {
        ops.push((Method::Put, operation));
    }
    if let Some(operation) = item.patch.as_ref() {
        ops.push((Method::Patch, operation));
    }
    if let Some(operation) = item.delete.as_ref() {
        ops.push((Method::Delete, operation));
    }
    if let Some(operation) = item.head.as_ref() {
        ops.push((Method::Head, operation));
    }
    ops
}

fn build_request(
    path: &str,
    method: Method,
    operation: &OpenApiOperation,
    base_url: &str,
) -> Request {
    let body = operation
        .request_body
        .as_ref()
        .and_then(|request_body| request_body.content.values().next())
        .and_then(media_example)
        .unwrap_or_default();
    let name = operation
        .operation_id
        .clone()
        .or_else(|| operation.summary.clone())
        .or_else(|| operation.description.clone())
        .unwrap_or_else(|| format!("{} {}", method.as_str(), path));

    Request {
        name,
        seq: i64::MAX,
        req_type: RequestType::Http,
        method,
        url: format!("{base_url}{path}"),
        body_mode: if body.trim().is_empty() {
            BodyMode::None
        } else {
            BodyMode::Json
        },
        auth: Auth::None,
        headers: request_headers(operation),
        path_params: path_params(operation),
        query_params: query_params(operation),
        body,
        examples: request_examples(path, base_url, operation),
        post_response_mappings: vec![],
        path: PathBuf::from("openapi"),
    }
}

fn request_examples(
    path: &str,
    base_url: &str,
    operation: &OpenApiOperation,
) -> Vec<RequestExample> {
    let body_example = operation
        .request_body
        .as_ref()
        .and_then(|request_body| request_body.content.values().next())
        .and_then(media_example)
        .unwrap_or_default();
    let mut headers = Vec::new();
    let mut query_params = Vec::new();
    let mut url = format!("{base_url}{path}");

    for parameter in &operation.parameters {
        let value = parameter
            .example
            .as_ref()
            .map(scalar_to_string)
            .unwrap_or_default();
        match parameter.location.as_str() {
            "path" => {
                url = url.replace(&format!("{{{}}}", parameter.name), &value);
            }
            "query" => {
                query_params.push(Entry::new(&parameter.name, value, parameter.required));
            }
            "header" => {
                headers.push(Entry::new(&parameter.name, value, parameter.required));
            }
            _ => {}
        }
    }

    if headers.is_empty() && query_params.is_empty() && body_example.is_empty() {
        return vec![];
    }

    vec![RequestExample {
        name: "Example".to_string(),
        url,
        headers,
        query_params,
        body: body_example,
    }]
}

fn request_headers(operation: &OpenApiOperation) -> Vec<Entry> {
    let mut headers = vec![];
    for parameter in operation
        .parameters
        .iter()
        .filter(|parameter| parameter.location == "header")
    {
        if let Some(example) = parameter.example.as_ref() {
            headers.push(Entry::new(
                &parameter.name,
                scalar_to_string(example),
                parameter.required,
            ));
        }
    }
    headers
}

fn path_params(operation: &OpenApiOperation) -> Vec<Entry> {
    operation
        .parameters
        .iter()
        .filter(|parameter| parameter.location == "path")
        .map(|parameter| {
            Entry::new(
                &parameter.name,
                parameter
                    .example
                    .as_ref()
                    .map(scalar_to_string)
                    .unwrap_or_default(),
                parameter.required,
            )
        })
        .collect()
}

fn query_params(operation: &OpenApiOperation) -> Vec<Entry> {
    operation
        .parameters
        .iter()
        .filter(|parameter| parameter.location == "query")
        .map(|parameter| {
            Entry::new(
                &parameter.name,
                parameter
                    .example
                    .as_ref()
                    .map(scalar_to_string)
                    .unwrap_or_default(),
                parameter.required,
            )
        })
        .collect()
}

fn media_example(media: &OpenApiMediaType) -> Option<String> {
    media
        .example
        .as_ref()
        .or_else(|| {
            media
                .examples
                .values()
                .find_map(|example| example.value.as_ref())
        })
        .or_else(|| {
            media
                .schema
                .as_ref()
                .and_then(|schema| schema.example.as_ref())
        })
        .map(scalar_to_string)
}

fn scalar_to_string(value: &serde_yaml::Value) -> String {
    match value {
        serde_yaml::Value::Null => String::new(),
        serde_yaml::Value::Bool(value) => value.to_string(),
        serde_yaml::Value::Number(value) => value.to_string(),
        serde_yaml::Value::String(value) => value.clone(),
        other => serde_yaml::to_string(other)
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openapi_into_requests() {
        let yaml = r#"
info:
  title: Sample API
servers:
  - url: https://api.example.com
paths:
  /users/{userId}:
    get:
      operationId: getUser
      tags: [Users]
      parameters:
        - name: userId
          in: path
          required: true
          example: 42
        - name: page
          in: query
          example: 1
      requestBody:
        content:
          application/json:
            example:
              hello: world
"#;

        let spec: OpenApiSpec = serde_yaml::from_str(yaml).unwrap();
        let collection = load_nodes(&spec, "https://api.example.com");
        assert_eq!(collection.len(), 1);
        match &collection[0] {
            Node::Folder { name, children } => {
                assert_eq!(name, "Users");
                assert_eq!(children.len(), 1);
                match &children[0] {
                    Node::Request(request) => {
                        assert_eq!(request.name, "getUser");
                        assert_eq!(request.method, Method::Get);
                        assert_eq!(request.url, "https://api.example.com/users/{userId}");
                        assert_eq!(request.path_params[0].name, "userId");
                        assert_eq!(request.query_params[0].name, "page");
                        assert_eq!(request.body_mode, BodyMode::Json);
                        assert!(request.body.contains("hello"));
                    }
                    _ => panic!("expected request"),
                }
            }
            _ => panic!("expected folder"),
        }
    }
}
