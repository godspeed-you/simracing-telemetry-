//! Local pairing administration (ADR-0009 §4): a loopback-only listener
//! with a 256-bit admin token, announced in `<store>/serve-admin.json`.
//!
//! * The listener binds `127.0.0.1:0` regardless of the main bind address,
//!   so it is never reachable from the network.
//! * Every request needs `X-Simtel-Admin: <token>` (constant-time compare)
//!   and must not carry an `Origin` header (no browser can call it); session
//!   cookies are not accepted instead.
//! * The file is written with owner-only permissions on Unix (on Windows
//!   it inherits the store directory's ACL) and removed at shutdown if it
//!   still holds this server's token.

use crate::auth::{Auth, PairingCodes, hex, random_bytes, sha256};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const ADMIN_FILE: &str = "serve-admin.json";
pub const ADMIN_FORMAT: &str = "simtel-serve-admin-1";
pub const ADMIN_HEADER: &str = "x-simtel-admin";

pub struct Admin {
    pub auth: Arc<Auth>,
    token_hash: [u8; 32],
}

impl std::fmt::Debug for Admin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admin").finish_non_exhaustive()
    }
}

/// The announced admin endpoint (what the local CLI reads).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AdminFile {
    pub format: String,
    pub addr: String,
    pub token: String,
    pub pid: u32,
}

impl Admin {
    /// A new admin token. Returns the state and the token to announce.
    pub fn new(auth: Arc<Auth>) -> Option<(Arc<Admin>, String)> {
        let token = hex(&random_bytes::<32>().ok()?);
        let token_hash = sha256(token.as_bytes());
        Some((Arc::new(Admin { auth, token_hash }), token))
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        if headers.contains_key(header::ORIGIN) || headers.contains_key(header::COOKIE) {
            return false;
        }
        let Some(t) = headers.get(ADMIN_HEADER).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let h = sha256(t.as_bytes());
        h.iter()
            .zip(&self.token_hash)
            .fold(0u8, |a, (x, y)| a | (x ^ y))
            == 0
    }
}

fn err(status: StatusCode, code: &'static str) -> Response {
    (status, Json(serde_json::json!({"error": {"code": code}}))).into_response()
}

fn codes_json(c: &PairingCodes) -> serde_json::Value {
    serde_json::json!({
        "mode": c.mode,
        "viewer_pin": c.viewer,
        "operator_pin": c.operator,
        "window_s": c.window.map(|w| w.as_secs()),
    })
}

async fn status(State(a): State<Arc<Admin>>, headers: HeaderMap) -> Response {
    if !a.authorized(&headers) {
        return err(StatusCode::FORBIDDEN, "admin_token");
    }
    Json(serde_json::json!({
        "pairing": a.auth.pairing_status(),
        "serial": a.auth.pairing_serial(),
        "sessions": a.auth.session_count(),
    }))
    .into_response()
}

async fn rearm(State(a): State<Arc<Admin>>, headers: HeaderMap) -> Response {
    if !a.authorized(&headers) {
        return err(StatusCode::FORBIDDEN, "admin_token");
    }
    match a.auth.rearm() {
        Ok(c) => Json(codes_json(&c)).into_response(),
        Err(_) => err(StatusCode::CONFLICT, "not_pin_mode"),
    }
}

pub fn router(a: Arc<Admin>) -> Router {
    Router::new()
        .route("/local/pairing", get(status))
        .route("/local/pairing/rearm", post(rearm))
        .with_state(a)
}

/// Write the admin file atomically with owner-only permissions (Unix).
pub fn write_file(store: &Path, f: &AdminFile) -> std::io::Result<PathBuf> {
    let path = store.join(ADMIN_FILE);
    let tmp = store.join(format!(".{ADMIN_FILE}.{}.tmp", std::process::id()));
    let body = serde_json::to_vec_pretty(f).map_err(std::io::Error::other)?;
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let _ = std::fs::remove_file(&tmp);
        let mut file = o.open(&tmp)?;
        file.write_all(&body)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Remove the admin file if it still announces `token`.
pub fn remove_file(path: &Path, token: &str) {
    if let Ok(b) = std::fs::read(path)
        && let Ok(f) = serde_json::from_slice::<AdminFile>(&b)
        && f.token == token
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Read the admin file of a running server (local CLI).
pub fn read_file(store: &Path) -> std::io::Result<AdminFile> {
    let b = std::fs::read(store.join(ADMIN_FILE))?;
    let f: AdminFile = serde_json::from_slice(&b).map_err(std::io::Error::other)?;
    if f.format != ADMIN_FORMAT {
        return Err(std::io::Error::other("unknown admin file format"));
    }
    Ok(f)
}

/// Minimal HTTP/1.1 request to the loopback admin listener (local CLI;
/// plain HTTP on 127.0.0.1 only). Returns `(status, body)`.
pub fn request(f: &AdminFile, method: &str, path: &str) -> std::io::Result<(u16, String)> {
    use std::io::{Read, Write};
    let addr: std::net::SocketAddr = f
        .addr
        .parse()
        .map_err(|_| std::io::Error::other("bad admin address"))?;
    if !addr.ip().is_loopback() {
        return Err(std::io::Error::other("admin address is not loopback"));
    }
    let mut s = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(3))?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{ADMIN_HEADER}: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        f.token
    );
    s.write_all(req.as_bytes())?;
    let mut buf = Vec::new();
    s.take(1 << 20).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|x| x.1.to_string())
        .unwrap_or_default();
    // chunked responses: keep the JSON object only
    let body = match (body.find('{'), body.rfind('}')) {
        (Some(a), Some(b)) if b > a => body[a..=b].to_string(),
        _ => body,
    };
    Ok((status, body))
}
