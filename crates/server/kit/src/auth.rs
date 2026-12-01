//! Every request needs this machine's API token: `Authorization: Bearer <token>`,
//! or `?token=<token>` for a browser's WebSocket, which cannot set headers.
//! The local guard keeps other websites out; the token keeps other local users
//! and processes that cannot read the token file out.
use axum::{
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::Response,
};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};

/// Read the token in `directory`, creating a random one (mode 0600) the first time.
pub fn token_in(directory: &Path) -> io::Result<String> {
    let path = directory.join("api-token");
    match fs::read_to_string(&path) {
        Ok(token) if token.trim().len() >= 32 => return Ok(token.trim().to_owned()),
        Ok(_) => return Err(io::Error::other(format!("{} is too short", path.display()))),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Err(_) => {}
    }
    let mut bytes = [0u8; 32];
    io::Read::read_exact(&mut fs::File::open("/dev/urandom")?, &mut bytes)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(token.as_bytes())?;
    Ok(token)
}

pub async fn require(
    State(token): State<Arc<str>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let query = req
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="));
    match bearer.or(query) {
        Some(given) if same(given.as_bytes(), token.as_bytes()) => Ok(next.run(req).await),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

/// Compare without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_token_is_created_once_private_and_long() {
        use std::os::unix::fs::MetadataExt;
        let directory = std::env::temp_dir().join(format!("pde-token-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let first = super::token_in(&directory).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(super::token_in(&directory).unwrap(), first);
        let mode = std::fs::metadata(directory.join("api-token"))
            .unwrap()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(
            super::same(b"abc", b"abc")
                && !super::same(b"abc", b"abd")
                && !super::same(b"ab", b"abc")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
