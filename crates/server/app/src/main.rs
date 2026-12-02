//! `pde serve`: every installed integration's API on one port, each under its
//! own prefix (`/forge/...`, `/agents/...`), all behind the one PDE API token.
//! `GET /` is the web UI (`web/`), `GET /integrations` lists the prefixes that are up; an integration that cannot start
//! (no credentials, not a Pants repo) is left out with a warning.
//! `GET /openapi.json` describes them all and `GET /docs?token=…` shows it in Swagger UI.
//! The same operations are MCP tools: `POST /mcp`, or `--mcp` on stdin/stdout.
mod mcp;

use axum::{Json, Router, response::Html, routing::get};
use clap::Parser;
use std::{any::Any, path::Path, path::PathBuf};
use utoipa::openapi::{
    InfoBuilder, OpenApi, OpenApiBuilder,
    security::{HttpAuthScheme, HttpBuilder, SecurityRequirement, SecurityScheme},
};

#[derive(Parser)]
#[command(name = "pde serve", version, about = "Serve every PDE API on one port")]
struct Args {
    /// Project directory the integrations work in.
    #[arg(default_value = ".")]
    dir: PathBuf,
    #[arg(long, default_value = "127.0.0.1:7870")]
    addr: String,
    /// Speak MCP on stdin/stdout instead of serving HTTP (`pde mcp`).
    #[arg(long)]
    mcp: bool,
}

/// A name, its router (or why it could not start) and its OpenAPI description.
type Mount = (&'static str, anyhow::Result<Router>, fn() -> OpenApi);

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let dir = args.dir.canonicalize()?;
    // Blocking HTTP clients must not be dropped last inside the async runtime.
    let mut keep: Vec<Box<dyn Any>> = Vec::new();
    let (app, names, spec) = app(mounts(&dir, &mut keep));
    let spec = serde_json::to_value(&spec)?;
    if args.mcp {
        eprintln!("pde mcp: {} ({})", dir.display(), names.join(", "));
        let result =
            tokio::runtime::Runtime::new()?.block_on(mcp::stdio(mcp::Mcp::new(app, &spec)));
        drop(keep);
        return Ok(result?);
    }
    let tools = std::sync::Arc::new(mcp::Mcp::new(app.clone(), &spec));
    let app = app.route("/mcp", axum::routing::post(mcp::http).with_state(tools));
    let (token, path) = server_kit::token()?;
    eprintln!(
        "pde serve: http://{} for {} ({}); token in {}",
        args.addr,
        dir.display(),
        names.join(", "),
        path.display()
    );
    let app = app.route("/projects/{slug}/{*rest}", axum::routing::any(project));
    let app = server_kit::protect(app, &token).merge(web());
    let result = server_kit::serve(&args.addr, app);
    drop(keep);
    Ok(result?)
}

/// The same integrations started in a registered project's directory, under
/// `/projects/{slug}/...`: built on first use and kept while the server runs.
async fn project(
    axum::extract::Path((slug, _)): axum::extract::Path<(String, String)>,
    mut req: axum::extract::Request,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use std::{collections::HashMap, sync::Mutex, sync::OnceLock};
    use tower::ServiceExt;
    static BUILT: OnceLock<Mutex<HashMap<String, Router>>> = OnceLock::new();
    let built = BUILT.get_or_init(Default::default);
    let cached = built.lock().unwrap().get(&slug).cloned();
    let router = match cached {
        Some(router) => router,
        None => {
            let name = slug.clone();
            let started = tokio::task::spawn_blocking(move || -> anyhow::Result<Router> {
                let project = workspace_core::workspace::find_project(&name)?;
                let dir = PathBuf::from(&project.path).canonicalize()?;
                let mut keep = Vec::new();
                let (app, names, _) = app(mounts(&dir, &mut keep));
                eprintln!("pde serve: {name} ({})", names.join(", "));
                // The blocking clients live as long as the cached router: never dropped.
                std::mem::forget(keep);
                Ok(app)
            })
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
            match started {
                Ok(router) => built.lock().unwrap().entry(slug).or_insert(router).clone(),
                Err(error) => {
                    let body = Json(serde_json::json!({ "error": format!("{error:#}") }));
                    return (axum::http::StatusCode::NOT_FOUND, body).into_response();
                }
            }
        }
    };
    // The raw rest of the path, so percent-encoded segments reach the integration unchanged.
    let rest = req
        .uri()
        .path()
        .splitn(4, '/')
        .nth(3)
        .unwrap_or("")
        .to_owned();
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    *req.uri_mut() = format!("/{rest}{query}")
        .parse()
        .expect("a path from a valid URI");
    // Our own route's path parameters must not reach the integration's extractors; a WebSocket upgrade must.
    let upgrade = req.extensions_mut().remove::<hyper::upgrade::OnUpgrade>();
    *req.extensions_mut() = Default::default();
    if let Some(upgrade) = upgrade {
        req.extensions_mut().insert(upgrade);
    }
    router
        .oneshot(req)
        .await
        .unwrap_or_else(|never| match never {})
}

// shortcut: response bodies are described as plain JSON objects; derive ToSchema on the core types when a typed client needs them.
/// Nest every router that started under `/<name>`, list the names at `/` and
/// describe them at `/openapi.json` and `/docs`.
fn app(mounts: Vec<Mount>) -> (Router, Vec<&'static str>, OpenApi) {
    let mut app = Router::new();
    let mut names = Vec::new();
    let mut spec = OpenApiBuilder::new()
        .info(
            InfoBuilder::new()
                .title("PDE API")
                .version(env!("CARGO_PKG_VERSION"))
                .build(),
        )
        .security(Some([SecurityRequirement::new(
            "token",
            Vec::<String>::new(),
        )]))
        .build();
    spec.components
        .get_or_insert_with(Default::default)
        .add_security_scheme(
            "token",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
        );
    for (name, router, openapi) in mounts {
        match router {
            Ok(router) => {
                app = app.nest(&format!("/{name}"), router);
                spec = spec.nest(format!("/{name}"), tagged(openapi(), name));
                names.push(name);
            }
            Err(error) => eprintln!("pde serve: {name} unavailable: {error:#}"),
        }
    }
    let listed = names.clone();
    let app = app
        .route(
            "/integrations",
            get(move || std::future::ready(Json(listed.clone()))),
        )
        .route("/openapi.json", {
            let spec = spec.clone();
            get(move || std::future::ready(Json(spec.clone())))
        })
        .route(
            "/docs",
            get(|| std::future::ready(Html(include_str!("docs.html")))),
        );
    (app, names, spec)
}

/// The web UI: static files without the token (the page asks for it and sends
/// it on every API call). The policy keeps scripts to this server and the pinned CDN files.
fn web() -> Router {
    fn file(body: &'static str, kind: &'static str) -> axum::routing::MethodRouter {
        const POLICY: &str = "default-src 'self'; script-src 'self' https://cdn.jsdelivr.net; \
            style-src 'self' 'unsafe-inline' https://cdn.jsdelivr.net; connect-src 'self'; \
            img-src 'self' data:; frame-ancestors 'none'";
        get(move || {
            std::future::ready((
                [
                    (axum::http::header::CONTENT_TYPE, kind),
                    (axum::http::header::CONTENT_SECURITY_POLICY, POLICY),
                ],
                body,
            ))
        })
    }
    const JS: &str = "text/javascript; charset=utf-8";
    Router::new()
        .route(
            "/",
            file(
                include_str!("../web/index.html"),
                "text/html; charset=utf-8",
            ),
        )
        .route(
            "/ui/style.css",
            file(include_str!("../web/style.css"), "text/css; charset=utf-8"),
        )
        .route("/ui/app.js", file(include_str!("../web/app.js"), JS))
        .route("/ui/forge.js", file(include_str!("../web/forge.js"), JS))
        .route("/ui/agents.js", file(include_str!("../web/agents.js"), JS))
        .route(
            "/ui/workflow.js",
            file(include_str!("../web/workflow.js"), JS),
        )
        .route(
            "/ui/workspace.js",
            file(include_str!("../web/workspace.js"), JS),
        )
        .route("/ui/pants.js", file(include_str!("../web/pants.js"), JS))
        .route("/ui/bruno.js", file(include_str!("../web/bruno.js"), JS))
        .route("/ui/sentry.js", file(include_str!("../web/sentry.js"), JS))
        .route("/ui/notion.js", file(include_str!("../web/notion.js"), JS))
        // Read on every request so the web terminals follow `theme` switches.
        .route("/ui/terminal-theme", get(|| async { terminal_theme() }))
}

/// The ghostty colors `theme` writes (`key = value` lines); empty when there are none.
fn terminal_theme() -> String {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".config"))
        });
    config
        .and_then(|dir| std::fs::read_to_string(dir.join("ghostty/theme")).ok())
        .unwrap_or_default()
}

/// Group every operation of `api` under `name` in Swagger UI and make its
/// operation id unique across integrations (`forge_list`), as client generators need.
fn tagged(mut api: OpenApi, name: &str) -> OpenApi {
    for item in api.paths.paths.values_mut() {
        for operation in [
            &mut item.get,
            &mut item.post,
            &mut item.put,
            &mut item.delete,
            &mut item.patch,
        ]
        .into_iter()
        .flatten()
        {
            operation.tags = Some(vec![name.to_owned()]);
            if let Some(id) = &mut operation.operation_id {
                *id = format!("{name}_{id}");
            }
        }
    }
    api
}

#[allow(unused_variables, unused_mut)]
fn mounts(dir: &Path, keep: &mut Vec<Box<dyn Any>>) -> Vec<Mount> {
    let mut mounts: Vec<Mount> = vec![(
        "workspace",
        workspace_core::root::resolve_root().map(workspace_api::router),
        workspace_api::openapi,
    )];
    #[cfg(feature = "forge")]
    mounts.push((
        "forge",
        Ok(forge_api::router(forge_api::ApiState { dir: dir.into() })),
        forge_api::openapi,
    ));
    #[cfg(feature = "agents")]
    mounts.push((
        "agents",
        agents_api::for_project(dir).map_err(|e| anyhow::anyhow!("{e}")),
        agents_api::openapi,
    ));
    #[cfg(feature = "pants")]
    mounts.push((
        "pants",
        if dir.join("pants.toml").exists() {
            let client = pants_core::shared::pants::client::PantsClient::new(dir.into());
            Ok(pants_api::router(client))
        } else {
            Err(anyhow::anyhow!("no pants.toml in {}", dir.display()))
        },
        pants_api::openapi,
    ));
    #[cfg(feature = "bruno")]
    mounts.push((
        "bruno",
        bruno_core::workspace::Workspace::open(
            dir.into(),
            bruno_core::Runner::default(),
            bruno_core::bruno_cli::Options {
                executable: "bru".into(),
                sandbox: bruno_core::BrunoSandbox::default(),
                global_env: None,
                workspace_path: None,
                secrets_env_file: None,
            },
        )
        .map(bruno_api::router),
        bruno_api::openapi,
    ));
    #[cfg(feature = "sentry")]
    mounts.push((
        "sentry",
        {
            let mut sentry = || -> anyhow::Result<Router> {
                let auth = sentry_core::config::auth()?;
                let client = sentry_core::sentry::Client::new(auth.token)?;
                keep.push(Box::new(client.clone()));
                Ok(sentry_api::router(sentry_api::AppState {
                    client,
                    host: auth.url,
                    config: sentry_core::config::load()?,
                    root: sentry_core::config::git_root(dir),
                }))
            };
            sentry()
        },
        sentry_api::openapi,
    ));
    #[cfg(feature = "notion")]
    mounts.push((
        "notion",
        {
            let mut notion = || -> anyhow::Result<Router> {
                let client = notion_core::shared::notion::Client::new(
                    notion_core::shared::config::token()?.0,
                )?;
                keep.push(Box::new(client.clone()));
                Ok(notion_api::router(client))
            };
            notion()
        },
        notion_api::openapi,
    ));
    mounts
}

#[cfg(test)]
mod tests {
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode, header},
        routing::get,
    };
    use tower::ServiceExt;
    use utoipa::openapi::OpenApi;

    #[test]
    fn every_integration_is_described_with_unique_operation_ids() {
        let mut ids = std::collections::BTreeSet::new();
        let mut operations = 0;
        for (name, openapi) in [
            ("workspace", workspace_api::openapi as fn() -> OpenApi),
            ("forge", forge_api::openapi),
            ("agents", agents_api::openapi),
            ("pants", pants_api::openapi),
            ("bruno", bruno_api::openapi),
            ("sentry", sentry_api::openapi),
            ("notion", notion_api::openapi),
        ] {
            let api = super::tagged(openapi(), name);
            assert!(!api.paths.paths.is_empty(), "{name} describes nothing");
            for item in api.paths.paths.values() {
                for operation in [&item.get, &item.post].into_iter().flatten() {
                    operations += 1;
                    assert!(ids.insert(operation.operation_id.clone().unwrap()));
                }
            }
        }
        assert_eq!(operations, 81);
        let attach = &agents_api::openapi().paths.paths["/sessions/{id}/attach"];
        assert!(
            attach
                .get
                .as_ref()
                .unwrap()
                .responses
                .responses
                .contains_key("101")
        );
    }

    #[tokio::test]
    async fn the_web_ui_loads_without_the_token_but_the_api_needs_it() {
        let (app, _, _) = super::app(Vec::new());
        let app = server_kit::protect(app, "secret").merge(super::web());
        let get = |uri: &str| {
            let req = Request::get(uri).header(header::HOST, "127.0.0.1:7870");
            app.clone().oneshot(req.body(Body::empty()).unwrap())
        };
        for (uri, kind) in [
            ("/", "text/html"),
            ("/ui/app.js", "text/javascript"),
            ("/ui/agents.js", "text/javascript"),
        ] {
            let response = get(uri).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            assert!(
                response.headers()[header::CONTENT_TYPE]
                    .to_str()
                    .unwrap()
                    .starts_with(kind)
            );
            assert!(
                response
                    .headers()
                    .contains_key(header::CONTENT_SECURITY_POLICY)
            );
        }
        assert_eq!(
            get("/integrations").await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn an_unknown_project_is_not_found() {
        // SAFETY: no other test reads the projects file.
        unsafe { std::env::set_var("PDE_PROJECTS_FILE", "/nonexistent/projects.json") };
        let app = Router::new().route(
            "/projects/{slug}/{*rest}",
            axum::routing::any(super::project),
        );
        let req = Request::get("/projects/nope/integrations")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains("unknown project nope"));
    }

    #[tokio::test]
    async fn mounts_that_started_are_nested_listed_and_need_the_token() {
        let (app, names, _) = super::app(vec![
            (
                "up",
                Ok(Router::new().route("/ping", get(|| async { "pong" }))),
                OpenApi::default,
            ),
            (
                "down",
                Err(anyhow::anyhow!("no credentials")),
                OpenApi::default,
            ),
        ]);
        assert_eq!(names, ["up"]);
        let app = server_kit::protect(app, "secret");
        let call = |uri: &str, token: Option<&str>| {
            let mut req = Request::get(uri).header(header::HOST, "127.0.0.1:7870");
            if let Some(token) = token {
                req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
            }
            app.clone().oneshot(req.body(Body::empty()).unwrap())
        };
        assert_eq!(
            call("/up/ping", None).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call("/up/ping", Some("secret")).await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            call("/down/ping", Some("secret")).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let listed = call("/integrations", Some("secret"))
            .await
            .unwrap()
            .into_body();
        let bytes = axum::body::to_bytes(listed, 1024).await.unwrap();
        assert_eq!(&bytes[..], br#"["up"]"#);
    }
}
