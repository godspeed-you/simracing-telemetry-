//! HTTP routes, request guard, auth endpoints and embedded assets
//! (`docs/PROTOCOL-002.md` §1, ADR-0004 §4).

use crate::assets;
use crate::auth::{Auth, AuthError, Role, SessionView};
use crate::catalog::{Catalog, CatalogError, CatalogItem};
use crate::config::{HostPolicy, RATES_HZ, SPEEDS};
use crate::hub::{Command, Hub};
use crate::protocol::K_PER_FRAME;
use crate::ws;
use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
use telemetry_core::session::SessionId;

pub const MAX_BODY: usize = 64 * 1024;
/// Deadline for receiving a complete request body.
pub const BODY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const COOKIE: &str = "simtel_session";
const COOKIE_TLS: &str = "__Host-simtel_session";
const CSRF_HEADER: &str = "x-simtel-csrf";
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Peer address inserted by the connection loop.
#[derive(Clone, Copy, Debug)]
pub struct PeerAddr(pub SocketAddr);

/// Shared application state.
#[derive(Debug)]
pub struct App {
    pub hub: Arc<Hub>,
    pub auth: Arc<Auth>,
    pub catalog: Arc<Catalog>,
    pub policy: HostPolicy,
    pub tls: bool,
    pub lan: bool,
    pub max_clients: usize,
    /// Session cookie name, scoped to this server's port (cookies are not
    /// port-specific, so other services on the same host name would
    /// otherwise receive it and two servers would overwrite each other's).
    pub cookie: String,
    /// Global limits of the v2 API.
    pub v2: crate::api2::V2State,
}

type AppState = State<Arc<App>>;

/// JSON error body; never contains paths or secrets.
pub fn api_err(status: StatusCode, code: &'static str, message: &str) -> Response {
    let body = serde_json::json!({"error": {"code": code, "message": message}});
    (status, Json(body)).into_response()
}

pub fn cookie_name_for(tls: bool, port: u16) -> String {
    format!("{}_{port}", if tls { COOKIE_TLS } else { COOKIE })
}

fn cookie_name(app: &App) -> &str {
    &app.cookie
}

/// The first cookie of our name that names a live session. Several values
/// can arrive (e.g. one planted by another service on the same host name);
/// an invalid one must not shadow the real session.
fn session_from_cookies(app: &App, headers: &HeaderMap) -> Option<SessionView> {
    let name = cookie_name(app);
    for v in headers.get_all(header::COOKIE) {
        let Ok(s) = v.to_str() else { continue };
        for part in s.split(';') {
            if let Some((k, val)) = part.trim().split_once('=')
                && k == name
                && let Some(sv) = app.auth.lookup(val)
            {
                return Some(sv);
            }
        }
    }
    None
}

/// Who is calling.
struct Ident {
    role: Option<Role>,
    session: Option<SessionView>,
}

fn ident(app: &App, headers: &HeaderMap) -> Ident {
    let session = session_from_cookies(app, headers);
    let role = match &session {
        Some(s) => Some(s.role),
        None if !app.auth.pairing_required => Some(Role::Viewer),
        None => None,
    };
    Ident { role, session }
}

fn require_viewer(app: &App, headers: &HeaderMap) -> Result<Ident, Response> {
    let id = ident(app, headers);
    if id.role.is_none() {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "pair this browser with the code shown by `simtel serve`",
        ));
    }
    Ok(id)
}

pub(crate) fn require_viewer_pub(app: &App, headers: &HeaderMap) -> Result<(), Response> {
    require_viewer(app, headers).map(|_| ())
}

pub(crate) fn require_session_csrf_pub(
    app: &App,
    headers: &HeaderMap,
) -> Result<SessionView, Response> {
    require_session_csrf(app, headers)
}

/// Cookie session + CSRF header (all cookie-authenticated POSTs).
fn require_session_csrf(app: &App, headers: &HeaderMap) -> Result<SessionView, Response> {
    let Some(s) = ident(app, headers).session else {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "no valid session",
        ));
    };
    let h = headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok());
    if !Auth::csrf_ok(&s, h) {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "csrf",
            "missing or wrong CSRF token",
        ));
    }
    Ok(s)
}

fn is_api(path: &str) -> bool {
    path.starts_with("/api/")
}

fn deny(path: &str, status: StatusCode, code: &'static str, msg: &str) -> Response {
    if is_api(path) {
        api_err(status, code, msg)
    } else {
        (status, msg.to_string()).into_response()
    }
}

/// Host, Origin, method, size and content-type checks before routing;
/// security headers on every response.
async fn guard(State(app): AppState, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let headers = req.headers();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let mut resp = 'check: {
        if !host.is_some_and(|h| app.policy.host_allowed(h)) {
            break 'check deny(
                &path,
                StatusCode::FORBIDDEN,
                "forbidden_host",
                "host not allowed",
            );
        }
        let origin = headers
            .get(header::ORIGIN)
            .map(|v| v.to_str().unwrap_or("\u{0}"));
        let method = req.method().clone();
        let is_ws = path == "/api/v1/stream";
        if method != Method::GET && method != Method::HEAD && method != Method::POST {
            break 'check deny(
                &path,
                StatusCode::METHOD_NOT_ALLOWED,
                "method",
                "method not allowed",
            );
        }
        let needs_origin = method == Method::POST || is_ws;
        match origin {
            Some(o) if !app.policy.origin_allowed(o) => {
                break 'check deny(
                    &path,
                    StatusCode::FORBIDDEN,
                    "forbidden_origin",
                    "origin not allowed",
                );
            }
            None if needs_origin => {
                break 'check deny(
                    &path,
                    StatusCode::FORBIDDEN,
                    "forbidden_origin",
                    "origin required",
                );
            }
            _ => {}
        }
        if method == Method::POST {
            let len = headers
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            if len.is_some_and(|l| l > MAX_BODY as u64) {
                break 'check api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    "body exceeds 64 KiB",
                );
            }
            let ct = headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let base = ct.split(';').next().unwrap_or("").trim();
            if !base.eq_ignore_ascii_case("application/json") {
                break 'check api_err(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "content_type",
                    "Content-Type must be application/json",
                );
            }
        }
        // Buffer request bodies under a whole-body deadline: hyper's
        // header-read timeout does not cover bodies, and a client that
        // announces a body and never sends it must not hold a connection slot.
        let req = if method == Method::POST {
            let (parts, body) = req.into_parts();
            match tokio::time::timeout(BODY_TIMEOUT, axum::body::to_bytes(body, MAX_BODY)).await {
                Ok(Ok(b)) => Request::from_parts(parts, axum::body::Body::from(b)),
                Ok(Err(_)) => {
                    break 'check api_err(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "too_large",
                        "body exceeds 64 KiB or is malformed",
                    );
                }
                Err(_) => {
                    break 'check api_err(
                        StatusCode::REQUEST_TIMEOUT,
                        "timeout",
                        "request body not received in time",
                    );
                }
            }
        } else {
            req
        };
        next.run(req).await
    };
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), usb=(), serial=()"),
    );
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/capabilities", get(capabilities))
        .route("/api/v1/auth/session", get(auth_session))
        .route("/api/v1/auth/pair", post(pair))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/revoke-all", post(revoke_all))
        .route("/api/v1/sessions", get(sessions))
        .route("/api/v1/sessions/{id}", get(session_detail))
        .route("/api/v1/sessions/{id}/channels", get(session_channels))
        .route("/api/v1/sessions/{id}/laps", get(session_laps))
        .route("/api/v1/replay/state", get(replay_state))
        .route("/api/v1/replay/commands", post(command))
        .route("/api/v1/diagnostics", get(diagnostics))
        .route("/api/v1/stream", get(stream))
        .route("/api/v2/capabilities", get(crate::api2::capabilities))
        .route(
            "/api/v2/sessions/{id}/analysis",
            get(crate::api2::session_analysis),
        )
        .route(
            "/api/v2/references",
            get(crate::api2::references).post(crate::api2::create_reference),
        )
        .route(
            "/api/v2/references/{id}/trace",
            get(crate::api2::reference_trace),
        )
        .route(
            "/api/v2/references/{id}/retire",
            post(crate::api2::retire_reference),
        )
        .route(
            "/api/v2/references/{id}/relabel",
            post(crate::api2::relabel_reference),
        )
        .route(
            "/api/v2/comparison",
            get(crate::api2::get_comparison).post(crate::api2::set_comparison),
        )
        .route(
            "/api/v2/track/geometry/{id}",
            get(crate::api2::track_geometry),
        )
        .route("/api/v2/compare", post(crate::api2::offline_compare))
        .route("/api/v2/export", post(crate::api2::export))
        .route("/api/v2/layouts", post(crate::api2::assign_layout))
        .route("/api/v2/layouts/undo", post(crate::api2::undo_layout))
        .route("/api/v2/families", post(crate::api2::family))
        .route("/api/v2/families/undo", post(crate::api2::family_undo))
        .route("/api/v2/overrides", get(crate::api2::overrides))
        .fallback(fallback)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

async fn health() -> Response {
    Json(serde_json::json!({"status": "ok"})).into_response()
}

async fn capabilities(State(app): AppState, headers: HeaderMap) -> Response {
    let id = match require_viewer(&app, &headers) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let live = app.hub.live_kind();
    Json(serde_json::json!({
        "server": "simtel",
        "version": env!("CARGO_PKG_VERSION"),
        "build_id": assets::BUILD_ID,
        "protocols": crate::protocol::SUPPORTED_PROTOCOLS,
        "mode": if app.lan { "lan" } else { "local" },
        "tls": app.tls,
        "pairing_required": app.auth.pairing_required,
        "control_enabled": app.auth.control_enabled,
        "pairing_mode": app.auth.mode,
        "role": id.role,
        "source_modes": [if live.is_some() { "live" } else { "replay" }],
        "native_sources": live.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
        "aliases": crate::roles::ALIASES_VERSION,
        "rates_hz": RATES_HZ,
        "speeds": SPEEDS,
        "limits": {
            "max_clients": app.max_clients,
            "max_channels": app.hub.limits.max_channels,
            "max_points_per_block": K_PER_FRAME,
            "catalog_page_max": 200,
            "body_max": MAX_BODY,
        },
    }))
    .into_response()
}

async fn auth_session(State(app): AppState, headers: HeaderMap) -> Response {
    let id = ident(&app, &headers);
    Json(serde_json::json!({
        "authenticated": id.session.is_some(),
        "role": id.role,
        "csrf": id.session.as_ref().map(|s| s.csrf.clone()),
        "expires_at_unix": id.session.as_ref().map(|s| s.expires_at_unix),
        "mode": if app.lan { "lan" } else { "local" },
        "pairing_required": app.auth.pairing_required,
        "control_enabled": app.auth.control_enabled,
        "pairing": app.auth.pairing_status(),
    }))
    .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairBody {
    code: String,
}

async fn pair(
    State(app): AppState,
    peer: Option<axum::Extension<PeerAddr>>,
    body: Result<Json<PairBody>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return api_err(
            StatusCode::BAD_REQUEST,
            "malformed",
            "expected {\"code\": \"...\"}",
        );
    };
    if body.code.len() > 64 {
        return api_err(StatusCode::BAD_REQUEST, "malformed", "code too long");
    }
    let ip = peer
        .map(|p| p.0.0.ip())
        .unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
    match app.auth.pair(&body.code, ip) {
        Ok((token, view)) => {
            let secure = if app.tls { "; Secure" } else { "" };
            let cookie = format!(
                "{}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{secure}",
                cookie_name(&app),
                crate::auth::ABSOLUTE_TTL.as_secs()
            );
            let mut resp = Json(serde_json::json!({
                "role": view.role,
                "csrf": view.csrf,
                "expires_at_unix": view.expires_at_unix,
            }))
            .into_response();
            if let Ok(v) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, v);
            }
            resp
        }
        Err(AuthError::BadCode) => api_err(
            StatusCode::UNAUTHORIZED,
            "bad_code",
            if app.auth.mode == crate::auth::PairingMode::Pin {
                "PIN not accepted"
            } else {
                "pairing code not accepted"
            },
        ),
        Err(AuthError::PairingExpired) => api_err(
            StatusCode::FORBIDDEN,
            "pairing_expired",
            "pairing time has ended; start pairing again on the server",
        ),
        Err(AuthError::PairingLocked) => api_err(
            StatusCode::FORBIDDEN,
            "pairing_locked",
            "pairing is locked after too many wrong PINs; start pairing again on the server",
        ),
        Err(AuthError::PairingClosed) => api_err(
            StatusCode::FORBIDDEN,
            "pairing_closed",
            "every PIN of this pairing has been used; start pairing again on the server",
        ),
        Err(AuthError::RateLimited) => api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many failed attempts; wait and retry",
        ),
        Err(AuthError::TooManySessions) => api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "too_many_sessions",
            "session limit reached",
        ),
        Err(AuthError::RandomUnavailable) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "random source unavailable",
        ),
    }
}

fn clear_cookie(app: &App, mut resp: Response) -> Response {
    let secure = if app.tls { "; Secure" } else { "" };
    let c = format!(
        "{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0{secure}",
        cookie_name(app)
    );
    if let Ok(v) = HeaderValue::from_str(&c) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

async fn logout(State(app): AppState, headers: HeaderMap) -> Response {
    let s = match require_session_csrf(&app, &headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    app.auth.logout(&s.hash);
    app.hub.revoke_session(Some(&s.hash), None);
    clear_cookie(&app, Json(serde_json::json!({"ok": true})).into_response())
}

async fn revoke_all(State(app): AppState, headers: HeaderMap) -> Response {
    let s = match require_session_csrf(&app, &headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if s.role != Role::Operator {
        return api_err(StatusCode::FORBIDDEN, "role", "operator role required");
    }
    let n = app.auth.revoke_all_except(&s.hash);
    app.hub.revoke_session(None, Some(&s.hash));
    Json(serde_json::json!({"revoked": n})).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    non_empty: Option<bool>,
}

fn catalog_err(e: CatalogError) -> Response {
    match e {
        CatalogError::NotFound => api_err(StatusCode::NOT_FOUND, "not_found", "session not found"),
        CatalogError::Store(e) => {
            eprintln!(
                "simtel serve: catalog error: {}",
                crate::catalog::redact(&e)
            );
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "store",
                "catalog unavailable",
            )
        }
    }
}

fn matches(item: &CatalogItem, q: &str) -> bool {
    let q = q.to_lowercase();
    [
        Some(&item.id),
        item.car.as_ref(),
        item.venue.as_ref(),
        item.layout.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| s.to_lowercase().contains(&q))
}

async fn sessions(
    State(app): AppState,
    headers: HeaderMap,
    q: Result<Query<ListQuery>, QueryRejection>,
) -> Response {
    if let Err(r) = require_viewer(&app, &headers) {
        return r;
    }
    let Ok(Query(q)) = q else {
        return api_err(StatusCode::BAD_REQUEST, "malformed", "invalid query");
    };
    let limit = q.limit.unwrap_or(50);
    let offset = q.offset.unwrap_or(0);
    if !(1..=200).contains(&limit)
        || offset > 1_000_000
        || q.q.as_ref().is_some_and(|s| s.len() > 64)
    {
        return api_err(
            StatusCode::BAD_REQUEST,
            "malformed",
            "limit 1..=200, q <= 64 chars",
        );
    }
    let cat = app.catalog.clone();
    let items = match tokio::task::spawn_blocking(move || cat.list()).await {
        Ok(Ok(i)) => i,
        Ok(Err(e)) => return catalog_err(e),
        Err(_) => {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "worker failed",
            );
        }
    };
    let filtered: Vec<&CatalogItem> = items
        .iter()
        .filter(|i| q.non_empty.is_none_or(|ne| i.non_empty == ne))
        .filter(|i| q.q.as_deref().is_none_or(|s| matches(i, s)))
        .collect();
    let total = filtered.len();
    let page: Vec<&CatalogItem> = filtered.into_iter().skip(offset).take(limit).collect();
    Json(serde_json::json!({
        "total": total,
        "offset": offset,
        "limit": limit,
        "items": page,
    }))
    .into_response()
}

async fn detail_of(app: &Arc<App>, id: &str) -> Result<crate::catalog::SessionDetail, Response> {
    let Some(sid) = SessionId::parse(id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            "not_found",
            "session not found",
        ));
    };
    let cat = app.catalog.clone();
    match tokio::task::spawn_blocking(move || cat.detail(&sid)).await {
        Ok(Ok(d)) => Ok(d),
        Ok(Err(e)) => Err(catalog_err(e)),
        Err(_) => Err(api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "worker failed",
        )),
    }
}

async fn session_detail(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = require_viewer(&app, &headers) {
        return r;
    }
    match detail_of(&app, &id).await {
        Ok(d) => Json(d).into_response(),
        Err(r) => r,
    }
}

async fn session_channels(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = require_viewer(&app, &headers) {
        return r;
    }
    match detail_of(&app, &id).await {
        Ok(d) => Json(serde_json::json!({"session_id": d.item.id, "channels": d.channels}))
            .into_response(),
        Err(r) => r,
    }
}

async fn session_laps(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = require_viewer(&app, &headers) {
        return r;
    }
    match detail_of(&app, &id).await {
        Ok(d) => Json(serde_json::json!({
            "session_id": d.item.id,
            "laps": d.laps_detail,
            "note": "lap boundaries come from source markers and are uncertain unless verified (constraint D6)",
        }))
        .into_response(),
        Err(r) => r,
    }
}

async fn replay_state(State(app): AppState, headers: HeaderMap) -> Response {
    if let Err(r) = require_viewer(&app, &headers) {
        return r;
    }
    Json(app.hub.state_value()).into_response()
}

async fn command(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<Command>, JsonRejection>,
) -> Response {
    if !app.auth.control_enabled {
        return api_err(
            StatusCode::FORBIDDEN,
            "control_disabled",
            "browser control is disabled; start the server with --browser-control",
        );
    }
    let s = match require_session_csrf(&app, &headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if s.role != Role::Operator {
        return api_err(StatusCode::FORBIDDEN, "role", "operator role required");
    }
    if !app.auth.take_command_token(&s.hash) {
        return api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many commands",
        );
    }
    let Ok(Json(cmd)) = body else {
        return api_err(StatusCode::BAD_REQUEST, "malformed", "invalid command");
    };
    // Run the command in its own task: if the client disconnects and this
    // handler future is dropped, a command that already changed hub state
    // (stop, select, play) still runs to completion.
    let hub = app.hub.clone();
    let Ok(r) = tokio::spawn(async move { hub.command(cmd).await }).await else {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "command failed",
        );
    };
    let status = match r.reason {
        None => StatusCode::OK,
        Some("busy") => StatusCode::TOO_MANY_REQUESTS,
        Some("invalid") => StatusCode::BAD_REQUEST,
        Some(_) => StatusCode::CONFLICT,
    };
    (status, Json(r)).into_response()
}

async fn diagnostics(State(app): AppState, headers: HeaderMap) -> Response {
    if let Err(r) = require_viewer(&app, &headers) {
        return r;
    }
    Json(app.hub.diagnostics()).into_response()
}

async fn stream(
    State(app): AppState,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    let id = match require_viewer(&app, &headers) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let Ok(ws) = ws else {
        return api_err(
            StatusCode::BAD_REQUEST,
            "malformed",
            "WebSocket upgrade required",
        );
    };
    let role = id.role.unwrap_or(Role::Viewer);
    let session = id.session.map(|s| s.hash);
    let hub = app.hub.clone();
    ws.max_message_size(ws::MAX_CLIENT_MESSAGE)
        .max_frame_size(ws::MAX_CLIENT_MESSAGE)
        .on_upgrade(move |socket| ws::run(socket, hub, role, session, assets::BUILD_ID))
}

async fn fallback(req: Request) -> Response {
    let path = req.uri().path();
    if is_api(path) {
        return api_err(StatusCode::NOT_FOUND, "not_found", "no such endpoint");
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response();
    }
    let path = if path == "/" { "/index.html" } else { path };
    match assets::find(path) {
        Some((body, mime)) => {
            let cache = if path.starts_with("/assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-store"
            };
            Response::builder()
                .header(header::CONTENT_TYPE, mime)
                .header(header::CACHE_CONTROL, cache)
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}
