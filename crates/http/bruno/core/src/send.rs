//! Sending a request: pick the backend (Bruno CLI, native, isolated helper), run it,
//! and report progress as [`Event`]s. This is the only long-running operation.
use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use serde::Serialize;

use crate::Runner;
use crate::bruno::model::Auth;
use crate::bruno::{self, Collection, Environment, MissingVar, PreparedRequest};
use crate::bruno_cli::{self, Client, RunSpec};
use crate::http::{self, Response, SendResult};
use crate::isolated::{self, Isolation, Plan};
use crate::secret_map::Binding;
use crate::security::{redact_header_value, redact_values};
use crate::variables::collect_placeholders;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendBackend {
    Bruno,
    Native,
    /// Mapped secrets resolved by the isolated helper.
    IsolatedBruno,
    IsolatedNative,
}

impl SendBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bruno => "Bruno CLI",
            Self::Native => "native",
            Self::IsolatedBruno => "Bruno CLI · isolated",
            Self::IsolatedNative => "native · isolated",
        }
    }
}

/// The selected collection and environment plus session state a request is
/// prepared against.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub collection: &'a Collection,
    pub environment: Option<&'a Environment>,
    /// Session values (prompt answers, `--var`, response mappings).
    pub overrides: &'a HashMap<String, String>,
    /// The active environment's mapping with `include` expanded: references only.
    pub bindings: &'a BTreeMap<String, Binding>,
}

/// What a send needs before it can start.
pub enum Outcome {
    /// Variables without a value; ask for them and send again.
    Missing(Vec<MissingVar>),
    /// The request cannot be sent with the chosen runner.
    Rejected(String),
    Ready(Job),
}

/// A send that is ready to run on a worker thread.
pub struct Job {
    pub backend: SendBackend,
    /// Status text while the job runs.
    pub message: String,
    action: Action,
}

enum Action {
    Native(PreparedRequest),
    Bruno(Box<Client>, Box<RunSpec>),
    Isolated(Box<Plan>),
}

/// Progress of a send, streamed to the CLI and over SSE.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Started {
        backend: SendBackend,
        message: String,
    },
    Response(Box<Response>),
    Error {
        message: String,
    },
}

impl Event {
    /// The event as it may leave the process: sensitive headers and known secret
    /// values masked.
    pub fn redacted(self, secrets: &[String]) -> Self {
        match self {
            Self::Response(response) => {
                Self::Response(Box::new(redact_response(&response, secrets)))
            }
            other => other,
        }
    }
}

/// Find the Bruno CLI the runner needs; returns the client and a status line.
pub fn detect_client(
    runner: Runner,
    options: bruno_cli::Options,
) -> Result<(Option<Client>, String)> {
    Ok(match runner {
        Runner::Native => (None, "native runner".to_string()),
        Runner::Auto => match Client::detect(options) {
            Ok(client) => {
                let detail = client
                    .compatibility_warning()
                    .unwrap_or_else(|| format!("Bruno CLI {}", client.version()));
                (Some(client), detail)
            }
            Err(error) => (
                None,
                format!("native fallback · Bruno unavailable: {error:#}"),
            ),
        },
        Runner::Bruno => {
            let client = Client::detect(options)?;
            let detail = client
                .compatibility_warning()
                .unwrap_or_else(|| format!("Bruno CLI {}", client.version()));
            (Some(client), detail)
        }
    })
}

/// Choose the backend and prepare the request. `modified` is true when the request
/// has unsaved in-memory edits (Bruno CLI can only run saved files).
pub fn plan(
    context: &Context,
    request: bruno::Request,
    modified: bool,
    runner: Runner,
    client: Option<&Client>,
) -> Outcome {
    let cli_ineligibility = cli_ineligibility(context.collection, &request, modified);
    let use_bruno = match runner {
        Runner::Native => false,
        Runner::Auto => client.is_some() && cli_ineligibility.is_none(),
        Runner::Bruno => {
            if let Some(reason) = cli_ineligibility {
                return Outcome::Rejected(format!("Cannot use Bruno CLI: {reason}"));
            }
            true
        }
    };

    if use_bruno {
        let Some(client) = client.cloned() else {
            return Outcome::Rejected("Bruno CLI is unavailable".into());
        };
        return Outcome::Ready(bruno_job(context, request, client));
    }

    let prepared = bruno::prepare(
        &request,
        context.collection,
        context.environment,
        context.overrides,
    );
    if !prepared.missing.is_empty() {
        return Outcome::Missing(prepared.missing);
    }
    Outcome::Ready(native_job(context, prepared.request))
}

/// Whether a send to this environment must be confirmed first (`danger`).
pub fn needs_confirmation(collection: &Collection, environment: Option<&Environment>) -> bool {
    environment.is_some_and(|environment| collection.secrets.mapping(&environment.name).danger)
}

pub fn cli_ineligibility(
    collection: &Collection,
    request: &bruno::Request,
    modified: bool,
) -> Option<&'static str> {
    if modified {
        return Some("the request has unsaved in-memory edits");
    }
    if request
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("bru")
        || !request.path.starts_with(&collection.path)
    {
        return Some("the request is not a saved .bru file");
    }
    if request_contains_prompt_variable(request) {
        return Some("prompt variables require rtui's interactive native runner");
    }
    None
}

fn bruno_job(context: &Context, request: bruno::Request, client: Client) -> Job {
    let collection = context.collection;
    let environment = context.environment.cloned();
    let deferred = deferred_bindings(
        context,
        &bruno_template_names(&request, collection, environment.as_ref()),
    );
    let spec = RunSpec {
        collection_root: collection.path.clone(),
        request_path: request.path,
        environment,
        // Plain mapped values travel like session overrides: in a private
        // temporary environment file, never in argv.
        overrides: collection
            .secrets
            .vars
            .iter()
            .chain(context.overrides)
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect(),
        process_env: collection.process_env.clone(),
    };
    if deferred.is_empty() {
        Job {
            backend: SendBackend::Bruno,
            message: "Sending with Bruno CLI…".into(),
            action: Action::Bruno(Box::new(client), Box::new(spec)),
        }
    } else {
        isolated_job(
            SendBackend::IsolatedBruno,
            &deferred,
            isolated::Action::Bruno {
                client: Box::new(client),
                spec: Box::new(spec),
            },
        )
    }
}

fn native_job(context: &Context, request: PreparedRequest) -> Job {
    let mut used = Vec::new();
    collect_placeholders(&request.url, &mut used);
    for (_, value) in request.query.iter().chain(&request.headers) {
        collect_placeholders(value, &mut used);
    }
    if let Some(body) = &request.body {
        collect_placeholders(body, &mut used);
    }
    let deferred = deferred_bindings(context, &used);
    if deferred.is_empty() {
        Job {
            backend: SendBackend::Native,
            message: "Sending…".into(),
            action: Action::Native(request),
        }
    } else {
        isolated_job(
            SendBackend::IsolatedNative,
            &deferred,
            isolated::Action::Native(request),
        )
    }
}

fn isolated_job(
    backend: SendBackend,
    bindings: &BTreeMap<String, Binding>,
    action: isolated::Action,
) -> Job {
    let uses_op = bindings
        .values()
        .any(|binding| matches!(binding, Binding::OnePassword { .. }));
    Job {
        backend,
        message: if uses_op {
            format!("Sending · {} secret(s) via 1Password…", bindings.len())
        } else {
            format!("Sending · {} mapped secret(s)…", bindings.len())
        },
        action: Action::Isolated(Box::new(Plan::new(bindings, action))),
    }
}

/// Mapped references a send needs: deferred names it uses that no session value
/// overrides.
pub fn deferred_bindings(context: &Context, used: &[String]) -> BTreeMap<String, Binding> {
    context
        .bindings
        .iter()
        .filter(|(name, binding)| {
            binding.is_deferred()
                && !context.overrides.contains_key(*name)
                && used.iter().any(|used| used == *name)
        })
        .map(|(name, binding)| (name.clone(), binding.clone()))
        .collect()
}

impl Job {
    /// Run the send; blocks until the response arrives.
    pub fn run(self, isolation: &Isolation) -> SendResult {
        match self.action {
            Action::Native(request) => http::execute(request).map_err(|error| format!("{error:#}")),
            Action::Bruno(client, spec) => client.execute(*spec),
            Action::Isolated(plan) => plan.send(isolation),
        }
    }

    /// Run the send and report it as events: `started`, then `response` or `error`.
    pub fn stream(self, isolation: &Isolation, mut emit: impl FnMut(Event)) -> SendResult {
        emit(Event::Started {
            backend: self.backend,
            message: self.message.clone(),
        });
        let result = self.run(isolation);
        emit(match &result {
            Ok(response) => Event::Response(Box::new(response.clone())),
            Err(message) => Event::Error {
                message: message.clone(),
            },
        });
        result
    }
}

/// A response safe to print or return: sensitive headers and known secret values
/// are masked.
pub fn redact_response(response: &Response, secrets: &[String]) -> Response {
    Response {
        headers: response
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    name.clone(),
                    redact_values(&redact_header_value(name, value), secrets),
                )
            })
            .collect(),
        body: redact_values(&response.body, secrets),
        status_text: response.status_text.clone(),
        content_type: response.content_type.clone(),
        ..*response
    }
}

/// Every `{{name}}` Bruno may expand for this request: the request itself, collection
/// defaults, and variable values that reference other variables.
pub fn bruno_template_names(
    request: &bruno::Request,
    collection: &Collection,
    environment: Option<&Environment>,
) -> Vec<String> {
    let mut names = Vec::new();
    collect_placeholders(&request.url, &mut names);
    collect_placeholders(&request.body, &mut names);
    if let Auth::Bearer(token) = &request.auth {
        collect_placeholders(token, &mut names);
    }
    if let Auth::Bearer(token) = &collection.auth {
        collect_placeholders(token, &mut names);
    }
    let entries = request
        .headers
        .iter()
        .chain(&request.path_params)
        .chain(&request.query_params)
        .chain(&collection.headers)
        .chain(&collection.vars)
        .chain(
            environment
                .into_iter()
                .flat_map(|environment| &environment.vars),
        );
    for entry in entries {
        collect_placeholders(&entry.value, &mut names);
    }
    // A variable mapped by name is used when a request references it directly, but
    // Bruno also needs it when it is only defined in the environment.
    if let Some(environment) = environment {
        names.extend(environment.vars.iter().map(|entry| entry.name.clone()));
    }
    names
}

pub fn request_contains_prompt_variable(request: &bruno::Request) -> bool {
    let contains_prompt = |value: &str| {
        let mut rest = value;
        while let Some(start) = rest.find("{{") {
            let after_start = &rest[start + 2..];
            let Some(end) = after_start.find("}}") else {
                return false;
            };
            if after_start[..end].trim_start().starts_with('?') {
                return true;
            }
            rest = &after_start[end + 2..];
        }
        false
    };

    contains_prompt(&request.url)
        || contains_prompt(&request.body)
        || request
            .headers
            .iter()
            .chain(&request.path_params)
            .chain(&request.query_params)
            .any(|entry| contains_prompt(&entry.value))
        || matches!(&request.auth, Auth::Bearer(token) if contains_prompt(token))
}
