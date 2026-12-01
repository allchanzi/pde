//! What every PDE HTTP API shares: one token for this user, the local guard,
//! and serving a router. Integration routers stay unguarded; whoever serves
//! them wraps them once with [`protect`].
mod auth;
mod local;

use axum::{Router, middleware};
use std::{io, path::PathBuf, sync::Arc};

pub use auth::token_in;

/// The token for every PDE API, in `$XDG_STATE_HOME/pde/api-token`
/// (`~/.local/state/pde` by default), created on first use.
pub fn token() -> io::Result<(String, PathBuf)> {
    let directory = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?
        .join("pde");
    std::fs::create_dir_all(&directory)?;
    Ok((auth::token_in(&directory)?, directory.join("api-token")))
}

/// Require `token` on every request and refuse foreign hosts and non-JSON writes.
pub fn protect(app: Router, token: &str) -> Router {
    app.layer(middleware::from_fn_with_state(
        Arc::<str>::from(token),
        auth::require,
    ))
    .layer(middleware::from_fn(local::only))
}

/// Serve `app` on `addr` until the process ends.
pub fn serve(addr: &str, app: Router) -> io::Result<()> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, app).await
    })
}
