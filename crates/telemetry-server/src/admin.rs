//! Local pairing administration (ADR-0009 §4): a loopback-only listener
//! with a 256-bit admin token, announced in `<store>/serve-admin.json`.
//!
//! * The listener binds `127.0.0.1:0` regardless of the main bind address,
//!   so it is never reachable from the network.
//! * Every request needs `Host` equal to the listener's loopback address,
//!   `X-Simtel-Admin: <token>` (constant-time compare) and no `Origin`
//!   header (no browser can call it); session cookies are not accepted
//!   instead.
//! * The token file is never readable by other unprivileged local users
//!   (CR-019): on Unix it is created with mode 0600 (and the CLI refuses a
//!   group- or world-accessible file); on Windows it is created with an
//!   explicit, protected DACL (owner rights and SYSTEM only, no inherited
//!   entries), so the ACL of the store directory is never relied on. If
//!   the file cannot be created like that, the admin listener is not
//!   started and only the interactive rearm in the server terminal remains.
//! * The file is removed at shutdown if it still holds this server's token.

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
    /// The only accepted `Host` value: the listener's own `127.0.0.1:port`.
    host: String,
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
    /// A new admin token for the listener bound at `addr`. Returns the
    /// state and the token to announce.
    pub fn new(auth: Arc<Auth>, addr: std::net::SocketAddr) -> Option<(Arc<Admin>, String)> {
        let token = hex(&random_bytes::<32>().ok()?);
        let token_hash = sha256(token.as_bytes());
        Some((
            Arc::new(Admin {
                auth,
                token_hash,
                host: addr.to_string(),
            }),
            token,
        ))
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        if headers.contains_key(header::ORIGIN) || headers.contains_key(header::COOKIE) {
            return false;
        }
        // strict Host: the CLI sends the announced address verbatim
        if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(self.host.as_str()) {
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

/// Owner-only security descriptor of the Windows token file: protected
/// DACL (no inherited entries), full access for the owner (OWNER RIGHTS)
/// and SYSTEM only.
pub const WINDOWS_OWNER_ONLY_SDDL: &str = "D:P(A;;FA;;;OW)(A;;FA;;;SY)";

/// Create `path` (must not exist) so that only the owner can read it.
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(windows)]
    {
        windows_private::create(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(std::io::Error::other(
            "no owner-only file creation on this platform",
        ))
    }
}

#[cfg(windows)]
mod windows_private {
    //! CreateFileW with an explicit owner-only security descriptor
    //! (CR-019). The DACL is part of the creation, so the file never exists
    //! with the store directory's inherited ACL.
    #![allow(unsafe_code)]
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL};

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn create(path: &Path) -> std::io::Result<std::fs::File> {
        let sddl = wide(OsStr::new(super::WINDOWS_OWNER_ONLY_SDDL));
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `sddl` is a NUL-terminated UTF-16 string that outlives the
        // call; `sd` receives a descriptor allocated by the system, which is
        // freed with LocalFree below (exactly once).
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let p = wide(path.as_os_str());
        // SAFETY: `p` is a NUL-terminated UTF-16 path; `sa` and the
        // descriptor it points to are valid for the duration of the call;
        // CREATE_NEW fails if the file exists (no reuse of a planted file);
        // share mode 0 keeps other handles out while it is written.
        let h = unsafe {
            CreateFileW(
                p.as_ptr(),
                GENERIC_WRITE,
                0,
                &sa,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        let err = std::io::Error::last_os_error();
        // SAFETY: `sd` was allocated by ConvertString...W above and is not
        // used after this point.
        unsafe { LocalFree(sd as _) };
        if h == INVALID_HANDLE_VALUE {
            return Err(err);
        }
        // SAFETY: `h` is a valid, owned file handle returned by CreateFileW;
        // ownership moves to the File, which closes it.
        Ok(unsafe { std::fs::File::from_raw_handle(h as _) })
    }
}

/// Write the admin file atomically with an owner-only file (CR-019): a
/// temporary file created owner-only, then renamed (the rename keeps the
/// file's own permissions/DACL).
pub fn write_file(store: &Path, f: &AdminFile) -> std::io::Result<PathBuf> {
    let path = store.join(ADMIN_FILE);
    let tmp = store.join(format!(".{ADMIN_FILE}.{}.tmp", std::process::id()));
    let body = serde_json::to_vec_pretty(f).map_err(std::io::Error::other)?;
    {
        use std::io::Write;
        let _ = std::fs::remove_file(&tmp);
        let mut file = create_private(&tmp)?;
        file.write_all(&body)?;
        file.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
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

/// Read the admin file of a running server (local CLI). On Unix a file that
/// other users could read or write is refused.
pub fn read_file(store: &Path) -> std::io::Result<AdminFile> {
    let path = store.join(ADMIN_FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(&path)?;
        if !m.file_type().is_file() || m.mode() & 0o077 != 0 {
            return Err(std::io::Error::other(
                "the admin file is not an owner-only regular file; refusing to use it",
            ));
        }
    }
    let b = std::fs::read(&path)?;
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
