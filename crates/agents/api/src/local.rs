//! The API has no auth yet, so it must only answer local clients: reject foreign
//! `Host` headers (DNS rebinding) and require JSON on writes, which forces a CORS
//! preflight that this server never approves (cross-site CSRF from a browser).
// shortcut: localhost-only trust, replace with real auth before binding to a non-loopback address.

use axum::extract::Request;
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

pub async fn only(req: Request, next: Next) -> Result<Response, StatusCode> {
    let headers = req.headers();
    // A missing Host can't come from a browser; in-process callers (tests) send none.
    let host = headers.get(header::HOST).map(|h| h.to_str().unwrap_or(""));
    if host.is_some_and(|h| !is_loopback(h)) {
        return Err(StatusCode::FORBIDDEN);
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if !matches!(*req.method(), Method::GET | Method::HEAD) && !json {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    Ok(next.run(req).await)
}

fn is_loopback(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !name.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use axum::routing::post;
    use axum::{Router, middleware};
    use tower::ServiceExt;

    async fn status(host: &str, content_type: Option<&str>) -> StatusCode {
        let app = Router::new()
            .route("/x", post(|| async { "ok" }))
            .layer(middleware::from_fn(super::only));
        let mut req = Request::post("/x").header(header::HOST, host);
        if let Some(ct) = content_type {
            req = req.header(header::CONTENT_TYPE, ct);
        }
        app.oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn blocks_foreign_hosts_and_simple_posts() {
        assert_eq!(
            status("127.0.0.1:7878", Some("application/json")).await,
            StatusCode::OK
        );
        assert_eq!(
            status("localhost", Some("application/json")).await,
            StatusCode::OK
        );
        assert_eq!(
            status("[::1]:80", Some("application/json")).await,
            StatusCode::OK
        );
        assert_eq!(
            status("evil.example:7878", Some("application/json")).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status("127.0.0.1.evil.example", Some("application/json")).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status("127.0.0.1:7878", None).await,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            status("127.0.0.1:7878", Some("text/plain")).await,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }
}
