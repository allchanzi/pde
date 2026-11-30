use crate::bruno::{self, Method, PreparedRequest};
use crate::isolated;
use crate::security::{redact_header_value, redact_values};
use crate::send::Context;
use crate::variables::secret_values;

/// Render a prepared request as a copy-pasteable `curl` command (one option per line,
/// continued with `\`).
#[cfg(test)]
fn to_curl(request: &PreparedRequest) -> String {
    to_curl_with(request, &[])
}

/// Render a curl command suitable for display and clipboard use. Known secret values
/// and sensitive header values are replaced before any shell text is produced.
/// `{{name}}` placeholders of `env_names` become `"$RTUI_name"` shell references, so
/// the command runs inside `rtui env` without the values ever being written into it.
pub fn to_curl_with_env(
    request: &PreparedRequest,
    secrets: &[String],
    env_names: &[(String, String)],
) -> String {
    if env_names.is_empty() {
        return to_curl_with(request, secrets);
    }
    // Tokens made of characters that survive query encoding and shell quoting.
    let token = |index: usize| format!("__rtui_env_{index}__");
    let replace = |text: &str| {
        let mut text = text.to_string();
        for (index, (name, _)) in env_names.iter().enumerate() {
            text = text.replace(&format!("{{{{{name}}}}}"), &token(index));
        }
        text
    };
    let mut request = request.clone();
    request.url = replace(&request.url);
    for (_, value) in request.query.iter_mut().chain(request.headers.iter_mut()) {
        *value = replace(value);
    }
    request.body = request.body.as_deref().map(replace);
    // A sensitive header that only carries a reference shows the reference.
    let mut text = to_curl_inner(&request, secrets, |value| value.contains("__rtui_env_"));
    for (index, (_, variable)) in env_names.iter().enumerate() {
        text = text.replace(&token(index), &format!("'\"${{{variable}}}\"'"));
    }
    text
}

fn to_curl_with(request: &PreparedRequest, secrets: &[String]) -> String {
    to_curl_inner(request, secrets, |_| false)
}

fn to_curl_inner(
    request: &PreparedRequest,
    secrets: &[String],
    keep_header: impl Fn(&str) -> bool,
) -> String {
    let url = with_query(&request.url, &request.query);
    let url = redact_values(&url, secrets);

    let mut parts = vec![format!(
        "curl --request {} {}",
        method(request.method),
        shell_quote(&url)
    )];

    if request.method == Method::Head {
        parts[0] = format!("curl --head {}", shell_quote(&url));
    }

    for (name, value) in &request.headers {
        let value = redact_values(value, secrets);
        let value = if keep_header(&value) {
            value
        } else {
            redact_header_value(name, &value)
        };
        parts.push(format!(
            "--header {}",
            shell_quote(&format!("{name}: {value}"))
        ));
    }

    if let Some(body) = &request.body {
        parts.push(format!(
            "--data {}",
            shell_quote(&redact_values(body, secrets))
        ));
    }

    parts.join(" \\\n  ")
}

/// A generated curl command for display: secrets masked, mapped secrets as
/// `$RTUI_*` shell variables.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Curl {
    pub command: String,
    /// The command refers to `$RTUI_*` and must run inside `rtui env`.
    pub uses_env: bool,
    /// Variables left as `{{placeholders}}`.
    pub missing: usize,
}

/// Render `request` as curl against the selected collection and environment.
pub fn for_request(context: &Context, request: &bruno::Request) -> Curl {
    let prepared = bruno::prepare(
        request,
        context.collection,
        context.environment,
        context.overrides,
    );
    let secret_values = secret_values(context.collection, context.environment, context.overrides);
    let env_names = context
        .bindings
        .iter()
        .filter(|(name, binding)| binding.is_deferred() && !context.overrides.contains_key(*name))
        .map(|(name, _)| (name.clone(), isolated::env_name(name)))
        .collect::<Vec<_>>();
    let mut command = to_curl_with_env(&prepared.request, &secret_values, &env_names);
    let uses_env = env_names
        .iter()
        .any(|(_, variable)| command.contains(&format!("${{{variable}}}")));
    if uses_env {
        let environment = context
            .environment
            .map_or("", |environment| &environment.name);
        command = format!(
            "# mapped secrets are $RTUI_* variables; run inside:\n# rtui env '{}' '{}'\n{command}",
            context.collection.path.display(),
            environment
        );
    }
    Curl {
        command,
        uses_env,
        missing: prepared.missing.len(),
    }
}

fn method(method: Method) -> &'static str {
    method.as_str()
}

fn with_query(url: &str, query: &[(String, String)]) -> String {
    if query.is_empty() {
        return url.to_string();
    }
    let encoded = query
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let separator = if url.contains('?') { "&" } else { "?" };
    format!("{url}{separator}{encoded}")
}

/// Wrap a string in single quotes for POSIX shells, escaping embedded single quotes.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Minimal percent-encoding for query components (unreserved chars pass through).
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_placeholders_become_shell_variables() {
        let request = PreparedRequest {
            method: Method::Post,
            url: "https://api.example.com/x".into(),
            query: vec![("client".into(), "{{clientId}}".into())],
            headers: vec![("Authorization".into(), "Bearer {{token}}".into())],
            body: Some("{\"secret\": \"{{token}}\"}".into()),
        };
        let names = vec![
            ("token".to_string(), "RTUI_token".to_string()),
            ("clientId".to_string(), "RTUI_clientId".to_string()),
        ];
        let curl = to_curl_with_env(&request, &[], &names);
        assert!(curl.contains("client='\"${RTUI_clientId}\"'"), "{curl}");
        assert!(
            curl.contains("'Authorization: Bearer '\"${RTUI_token}\"''"),
            "{curl}"
        );
        assert!(
            curl.contains("'{\"secret\": \"'\"${RTUI_token}\"'\"}'"),
            "{curl}"
        );
    }

    #[test]
    fn builds_curl_with_query_headers_and_body() {
        let request = PreparedRequest {
            method: Method::Post,
            url: "https://example.com/api".to_string(),
            query: vec![("q".to_string(), "a b".to_string())],
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: Some("{\"x\":1}".to_string()),
        };
        let curl = to_curl(&request);
        assert!(curl.contains("curl --request POST 'https://example.com/api?q=a%20b'"));
        assert!(curl.contains("--header 'Content-Type: application/json'"));
        assert!(curl.contains("--data '{\"x\":1}'"));
    }

    #[test]
    fn escapes_single_quotes_in_body() {
        let request = PreparedRequest {
            method: Method::Post,
            url: "https://example.com".to_string(),
            query: vec![],
            headers: vec![],
            body: Some("it's".to_string()),
        };
        let curl = to_curl(&request);
        assert!(curl.contains("--data 'it'\\''s'"));
    }

    #[test]
    fn redacts_sensitive_headers_and_secret_values() {
        let request = PreparedRequest {
            method: Method::Post,
            url: "https://example.com/secret-token".to_string(),
            query: vec![],
            headers: vec![(
                "Authorization".to_string(),
                "Bearer secret-token".to_string(),
            )],
            body: Some("secret-token".to_string()),
        };
        let curl = to_curl_with_env(&request, &["secret-token".to_string()], &[]);
        assert!(!curl.contains("secret-token"));
        assert!(curl.contains("Bearer ********"));
    }
}
