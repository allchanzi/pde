//! `pde serve`: every installed integration's API on one port, each under its
//! own prefix (`/forge/...`, `/agents/...`), all behind the one PDE API token.
//! `GET /` lists the prefixes that are up; an integration that cannot start
//! (no credentials, not a Pants repo) is left out with a warning.
use axum::{Json, Router, routing::get};
use clap::Parser;
use std::{any::Any, path::Path, path::PathBuf};

#[derive(Parser)]
#[command(name = "pde serve", version, about = "Serve every PDE API on one port")]
struct Args {
    /// Project directory the integrations work in.
    #[arg(default_value = ".")]
    dir: PathBuf,
    #[arg(long, default_value = "127.0.0.1:7870")]
    addr: String,
}

type Mount = (&'static str, anyhow::Result<Router>);

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let dir = args.dir.canonicalize()?;
    // Blocking HTTP clients must not be dropped last inside the async runtime.
    let mut keep: Vec<Box<dyn Any>> = Vec::new();
    let (app, names) = app(mounts(&dir, &mut keep));
    let (token, path) = server_kit::token()?;
    eprintln!(
        "pde serve: http://{} for {} ({}); token in {}",
        args.addr,
        dir.display(),
        names.join(", "),
        path.display()
    );
    let result = server_kit::serve(&args.addr, server_kit::protect(app, &token));
    drop(keep);
    Ok(result?)
}

/// Nest every router that started under `/<name>` and list the names at `/`.
fn app(mounts: Vec<Mount>) -> (Router, Vec<&'static str>) {
    let mut app = Router::new();
    let mut names = Vec::new();
    for (name, router) in mounts {
        match router {
            Ok(router) => {
                app = app.nest(&format!("/{name}"), router);
                names.push(name);
            }
            Err(error) => eprintln!("pde serve: {name} unavailable: {error:#}"),
        }
    }
    let listed = names.clone();
    let app = app.route("/", get(move || std::future::ready(Json(listed.clone()))));
    (app, names)
}

#[allow(unused_variables, unused_mut)]
fn mounts(dir: &Path, keep: &mut Vec<Box<dyn Any>>) -> Vec<Mount> {
    let mut mounts: Vec<Mount> = vec![(
        "workspace",
        workspace_core::root::resolve_root().map(workspace_api::router),
    )];
    #[cfg(feature = "forge")]
    mounts.push((
        "forge",
        Ok(forge_api::router(forge_api::ApiState { dir: dir.into() })),
    ));
    #[cfg(feature = "agents")]
    mounts.push((
        "agents",
        agents_api::for_project(dir).map_err(|e| anyhow::anyhow!("{e}")),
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
    ));
    #[cfg(feature = "sentry")]
    mounts.push(("sentry", {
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
    }));
    #[cfg(feature = "notion")]
    mounts.push(("notion", {
        let mut notion = || -> anyhow::Result<Router> {
            let client =
                notion_core::shared::notion::Client::new(notion_core::shared::config::token()?.0)?;
            keep.push(Box::new(client.clone()));
            Ok(notion_api::router(client))
        };
        notion()
    }));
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

    #[tokio::test]
    async fn mounts_that_started_are_nested_listed_and_need_the_token() {
        let (app, names) = super::app(vec![
            (
                "up",
                Ok(Router::new().route("/ping", get(|| async { "pong" }))),
            ),
            ("down", Err(anyhow::anyhow!("no credentials"))),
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
        let listed = call("/", Some("secret")).await.unwrap().into_body();
        let bytes = axum::body::to_bytes(listed, 1024).await.unwrap();
        assert_eq!(&bytes[..], br#"["up"]"#);
    }
}
