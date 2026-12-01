//! MCP over the same routes: every operation of the OpenAPI description is a
//! tool, and a call is an in-process request to the router, so tools and API
//! cannot disagree. Reads are marked read-only, writes destructive. Endless
//! streams (the WebSocket attach, `GET` event subscriptions) are left out; an
//! action's event stream is returned whole once it ends.
//!
//! Transports: newline-delimited JSON-RPC on stdin/stdout (`pde mcp`), and
//! `POST /mcp` with a JSON reply (the Streamable HTTP transport without
//! server-initiated messages).
use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tower::ServiceExt;

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

struct Tool {
    method: String,
    path: String,
    /// Names of the path and query parameters; everything else is `body`.
    path_params: Vec<String>,
    query_params: Vec<String>,
    listed: Value,
}

pub struct Mcp {
    router: Router,
    tools: Vec<Tool>,
}

impl Mcp {
    /// Tools for every finite operation in `spec`, answered by `router`.
    pub fn new(router: Router, spec: &Value) -> Self {
        let mut tools = Vec::new();
        for (path, item) in spec["paths"].as_object().into_iter().flatten() {
            for (method, operation) in item.as_object().into_iter().flatten() {
                let responses = &operation["responses"];
                let stream = responses["200"]["content"]["text/event-stream"].is_object();
                if responses["101"].is_object() || (method == "get" && stream) {
                    continue;
                }
                tools.push(tool(spec, method, path, operation));
            }
        }
        Self { router, tools }
    }

    /// Answer one JSON-RPC message; notifications get no answer.
    pub async fn handle(&self, message: Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                let version = VERSIONS
                    .into_iter()
                    .find(|v| *v == asked)
                    .unwrap_or(VERSIONS[1]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "pde", "version": env!("CARGO_PKG_VERSION") },
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => {
                Ok(json!({ "tools": self.tools.iter().map(|t| &t.listed).collect::<Vec<_>>() }))
            }
            "tools/call" => self.call(params).await,
            other => Err((-32601, format!("unknown method {other}"))),
        };
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        })
    }

    async fn call(&self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params["name"].as_str().unwrap_or_default();
        let tool = self
            .tools
            .iter()
            .find(|t| t.listed["name"] == name)
            .ok_or((-32602, format!("unknown tool {name}")))?;
        let empty = Map::new();
        let arguments = params["arguments"].as_object().unwrap_or(&empty);
        let mut uri = tool.path.clone();
        for name in &tool.path_params {
            let value = arguments
                .get(name)
                .map(text)
                .ok_or((-32602, format!("missing argument {name}")))?;
            uri = uri.replace(&format!("{{{name}}}"), &encode(&value));
        }
        let query: Vec<String> = tool
            .query_params
            .iter()
            .filter_map(|name| Some(format!("{name}={}", encode(&text(arguments.get(name)?)))))
            .collect();
        if !query.is_empty() {
            uri = format!("{uri}?{}", query.join("&"));
        }
        let body = arguments.get("body").cloned().unwrap_or(json!({}));
        let request = Request::builder()
            .method(tool.method.to_uppercase().as_str())
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(if tool.method == "get" {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .map_err(|e| (-32603, e.to_string()))?;
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .map_err(|e| (-32603, e.to_string()))?;
        let failed = !response.status().is_success();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .map_err(|e| (-32603, e.to_string()))?;
        let mut output = String::from_utf8_lossy(&bytes).into_owned();
        if failed {
            output = format!("HTTP {status}: {output}");
        }
        Ok(json!({ "content": [{ "type": "text", "text": output }], "isError": failed }))
    }
}

fn tool(spec: &Value, method: &str, path: &str, operation: &Value) -> Tool {
    let mut properties = Map::new();
    let mut required = Vec::new();
    let (mut path_params, mut query_params) = (Vec::new(), Vec::new());
    for parameter in operation["parameters"].as_array().into_iter().flatten() {
        let name = parameter["name"].as_str().unwrap_or_default().to_owned();
        let mut schema = inline(spec, &parameter["schema"], 0);
        if let Some(description) = parameter["description"].as_str() {
            schema["description"] = json!(description);
        }
        if parameter["required"] == true {
            required.push(json!(name));
        }
        properties.insert(name.clone(), schema);
        match parameter["in"].as_str() {
            Some("path") => path_params.push(name),
            _ => query_params.push(name),
        }
    }
    let body = &operation["requestBody"];
    if body.is_object() {
        let mut schema = inline(spec, &body["content"]["application/json"]["schema"], 0);
        if let Some(description) = body["description"].as_str() {
            schema["description"] = json!(description);
        }
        properties.insert("body".into(), schema);
        if body["required"] == true {
            required.push(json!("body"));
        }
    }
    let summary = operation["summary"].as_str().unwrap_or_default();
    let detail = operation["description"].as_str().unwrap_or_default();
    let read = method == "get";
    Tool {
        method: method.to_owned(),
        path: path.to_owned(),
        path_params,
        query_params,
        listed: json!({
            "name": operation["operationId"],
            "description": format!("{} {path}\n{summary}\n{detail}", method.to_uppercase()).trim_end().to_owned(),
            "inputSchema": { "type": "object", "properties": properties, "required": required },
            "annotations": { "readOnlyHint": read, "destructiveHint": !read },
        }),
    }
}

/// `schema` with every `$ref` to `#/components/schemas/…` replaced by its target.
fn inline(spec: &Value, schema: &Value, depth: usize) -> Value {
    match schema {
        Value::Object(map) => {
            if let (Some(reference), true) = (map.get("$ref").and_then(Value::as_str), depth < 8) {
                let name = reference.trim_start_matches("#/components/schemas/");
                return inline(spec, &spec["components"]["schemas"][name], depth + 1);
            }
            map.iter()
                .map(|(k, v)| (k.clone(), inline(spec, v, depth)))
                .collect()
        }
        Value::Array(items) => items.iter().map(|v| inline(spec, v, depth)).collect(),
        Value::Null => json!({}),
        other => other.clone(),
    }
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// Percent-encode everything but RFC 3986 unreserved characters.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `pde mcp`: one JSON-RPC message per line on stdin, answers on stdout.
pub async fn stdio(mcp: Mcp) -> std::io::Result<()> {
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => mcp.handle(message).await,
            Err(error) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": error.to_string() },
            })),
        };
        if let Some(answer) = answer {
            stdout.write_all(format!("{answer}\n").as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

/// `POST /mcp`: a request gets its answer as JSON, a notification `202`.
pub async fn http(State(mcp): State<Arc<Mcp>>, Json(message): Json<Value>) -> Response {
    match mcp.handle(message).await {
        Some(answer) => Json(answer).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::Mcp;
    use axum::{Router, body::Bytes, http::Uri, routing::post};
    use serde_json::{Value, json};

    fn spec() -> Value {
        let mut api = utoipa::openapi::OpenApi::default();
        for (name, openapi) in [
            (
                "workspace",
                workspace_api::openapi as fn() -> utoipa::openapi::OpenApi,
            ),
            ("forge", forge_api::openapi),
            ("agents", agents_api::openapi),
            ("pants", pants_api::openapi),
            ("bruno", bruno_api::openapi),
            ("sentry", sentry_api::openapi),
            ("notion", notion_api::openapi),
        ] {
            api = api.nest(format!("/{name}"), crate::tagged(openapi(), name));
        }
        serde_json::to_value(api).unwrap()
    }

    async fn call(mcp: &Mcp, method: &str, params: Value) -> Value {
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        mcp.handle(message).await.unwrap()
    }

    #[tokio::test]
    async fn operations_become_tools_and_calls_reach_the_router() {
        let router = Router::new().route(
            "/workspace/projects/{slug}/worktrees",
            post(|uri: Uri, body: Bytes| async move {
                format!("{uri} {}", String::from_utf8_lossy(&body))
            }),
        );
        let mcp = Mcp::new(router, &spec());
        let init = call(&mcp, "initialize", json!({"protocolVersion": "2025-06-18"})).await;
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(
            mcp.handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
                .await
                .is_none()
        );

        let tools = call(&mcp, "tools/list", json!({})).await["result"]["tools"].clone();
        let tools = tools.as_array().unwrap();
        // 79 operations less the WebSocket attach and the two `GET` event streams
        // (agents' endless workflow events; notion's items, also paged by `notion_list`).
        assert_eq!(tools.len(), 76);
        let find = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(find("forge_list")["annotations"]["readOnlyHint"], true);
        let open = find("workspace_open_worktree");
        assert_eq!(open["annotations"]["destructiveHint"], true);
        // The request body's $ref is inlined, so clients see its fields.
        assert!(open["inputSchema"]["properties"]["body"]["properties"]["branch"].is_object());
        assert!(tools.iter().all(|t| t["name"] != "agents_attach"));

        let result = call(
            &mcp,
            "tools/call",
            json!({"name": "workspace_open_worktree", "arguments": {"slug": "a b", "body": {"branch": "x"}}}),
        )
        .await;
        assert_eq!(result["result"]["isError"], false);
        assert_eq!(
            result["result"]["content"][0]["text"],
            r#"/workspace/projects/a%20b/worktrees {"branch":"x"}"#
        );
        let missing = call(
            &mcp,
            "tools/call",
            json!({"name": "workspace_open_worktree", "arguments": {}}),
        )
        .await;
        assert_eq!(missing["error"]["code"], -32602);
        let failed = call(
            &mcp,
            "tools/call",
            json!({"name": "forge_hosts", "arguments": {}}),
        )
        .await;
        assert_eq!(failed["result"]["isError"], true, "{failed}");
    }
}
