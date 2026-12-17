//! HTTP API v2 (ADR-0007 §5): analysis, references, shared comparison,
//! offline comparison and export, owner overrides.
//!
//! Same guard chain as v1 (connection cap, Host, Origin, 64 KiB body, JSON
//! content type). Mutations need the operator role (browser control);
//! viewers may read and run read-only offline comparisons. Every store
//! access runs on a blocking worker; heavy work is bounded globally.
//! Responses never contain file system paths, source file names, header
//! dates or personal fields.

use crate::auth::Role;
use crate::catalog::redact_text;
use crate::http::{App, api_err};
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use telemetry_analysis::align::CmpPoint;
use telemetry_analysis::roles::Role as ChRole;
use telemetry_reference::compare::{Request as CmpRequest, compare, events_csv, traces_csv};
use telemetry_reference::index::{families_of, pair};
use telemetry_reference::intervals::classify_sessions;
use telemetry_reference::refs::{create_full, create_partial, load, revalidate_all, validate_all};
use telemetry_reference::{Library, ServiceError};
use telemetry_storage::{Store, StoreError, StoreOptions};

/// Points per slot in an offline comparison response.
pub const MAX_TRACE_POINTS: usize = 8_000;
/// Offline comparison response bound.
pub const MAX_COMPARE_BYTES: usize = 4 << 20;
/// Export response bound (full CSV traces).
pub const MAX_EXPORT_BYTES: usize = 16 << 20;
/// Offline comparisons/exports per second (global token bucket).
pub const OFFLINE_PER_SEC: f64 = 2.0;
const ACTOR_OPERATOR: &str = "operator";

/// Global limits of the v2 API (not per client).
#[derive(Debug)]
pub struct V2State {
    pub offline_busy: AtomicBool,
    pub build_busy: AtomicBool,
    pub write_busy: AtomicBool,
    bucket: Mutex<(Instant, f64)>,
}

impl Default for V2State {
    fn default() -> Self {
        V2State {
            offline_busy: AtomicBool::new(false),
            build_busy: AtomicBool::new(false),
            write_busy: AtomicBool::new(false),
            bucket: Mutex::new((Instant::now(), OFFLINE_PER_SEC)),
        }
    }
}

impl V2State {
    fn take(&self) -> bool {
        let mut b = self.bucket.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        b.1 = (b.1 + now.duration_since(b.0).as_secs_f64() * OFFLINE_PER_SEC).min(OFFLINE_PER_SEC);
        b.0 = now;
        if b.1 >= 1.0 {
            b.1 -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Clears a busy flag when dropped (also on panic or cancellation).
struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn acquire(flag: &AtomicBool) -> Option<BusyGuard<'_>> {
    flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| BusyGuard(flag))
}

type AppState = State<Arc<App>>;

fn busy() -> Response {
    api_err(
        StatusCode::TOO_MANY_REQUESTS,
        "busy",
        "another analysis is running; try again shortly",
    )
}

fn service_err(e: ServiceError) -> Response {
    match e {
        ServiceError::NotFound(m) => api_err(StatusCode::NOT_FOUND, "not_found", &redact_text(&m)),
        ServiceError::Refused(m) => api_err(StatusCode::CONFLICT, "refused", &redact_text(&m)),
        ServiceError::Store(StoreError::Locked { .. }) => busy(),
        ServiceError::Store(StoreError::NotMigrated) => api_err(
            StatusCode::CONFLICT,
            "store_not_migrated",
            "store catalog version 1: run `simtel migrate`",
        ),
        ServiceError::Store(StoreError::ReadOnly) => {
            api_err(StatusCode::FORBIDDEN, "read_only", "store is read-only")
        }
        ServiceError::Store(e) => {
            eprintln!(
                "simtel serve: v2 store error: {}",
                crate::catalog::redact(&e)
            );
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "store",
                "store error (see server log)",
            )
        }
        ServiceError::Json(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "encoding error",
        ),
    }
}

fn store_err(e: StoreError) -> Response {
    service_err(ServiceError::from(e))
}

fn ro(app: &App) -> Result<Library, ServiceError> {
    Ok(Library::new(Store::open_read_only(
        app.catalog.root(),
        StoreOptions::default(),
    )?))
}

/// Read-write handle for one operation (ADR-0005 §7); a busy writer lock
/// is reported, never waited for long.
fn rw(app: &App) -> Result<Library, ServiceError> {
    let opts = StoreOptions {
        lock_timeout: std::time::Duration::from_secs(2),
        min_free_bytes: 0,
        ..StoreOptions::default()
    };
    Ok(Library::new(Store::open(app.catalog.root(), opts)?.0))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Response> + Send + 'static,
) -> Result<T, Response> {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r,
        Err(_) => Err(api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "worker failed",
        )),
    }
}

fn viewer(app: &App, headers: &HeaderMap) -> Result<(), Response> {
    crate::http::require_viewer_pub(app, headers).map(|_| ())
}

/// POSTs that only read (offline comparison, export): a paired session
/// with CSRF when pairing is required; in local mode the Origin check of
/// the guard suffices (no cookie authority to abuse).
fn viewer_post(app: &App, headers: &HeaderMap) -> Result<(), Response> {
    if app.auth.pairing_required {
        crate::http::require_session_csrf_pub(app, headers).map(|_| ())
    } else {
        viewer(app, headers)
    }
}

/// Proof that the operator check passed. Mutating handlers obtain it before
/// any request validation or state-dependent check (CR-012, ADR-0007
/// amendment 1), and `mutate` requires it.
pub struct Authorized(());

fn operator(app: &App, headers: &HeaderMap) -> Result<Authorized, Response> {
    if !app.auth.control_enabled {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "control_disabled",
            "owner operations need --browser-control and the operator role (or use the CLI)",
        ));
    }
    let s = crate::http::require_session_csrf_pub(app, headers)?;
    if s.role != Role::Operator {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "role",
            "operator role required",
        ));
    }
    if !app.auth.take_command_token(&s.hash) {
        return Err(api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many requests",
        ));
    }
    Ok(Authorized(()))
}

fn valid_session(s: &str) -> bool {
    telemetry_core::session::SessionId::parse(s).is_some()
}

fn valid_ref(s: &str) -> bool {
    s.len() == 18
        && s.starts_with("r-")
        && s[2..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid_key(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || b == b':')
}

fn bad(msg: &str) -> Response {
    api_err(StatusCode::BAD_REQUEST, "malformed", msg)
}

// ------------------------------------------------------------ read side

pub async fn capabilities(State(app): AppState, headers: HeaderMap) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    let a = app.clone();
    let store = blocking(move || {
        let st = Store::open_read_only(a.catalog.root(), StoreOptions::default()).map_err(store_err)?;
        let v = st.layout_version();
        let indexed = if v >= 2 { st.fingerprints().map(|f| f.iter().filter(|x| x.status == "indexed").count()).unwrap_or(0) } else { 0 };
        let sessions = st.list().map(|l| l.len()).unwrap_or(0);
        Ok(json!({"catalog_version": v, "migrated": v >= 2, "indexed": indexed, "sessions": sessions}))
    })
    .await;
    let store = match store {
        Ok(v) => v,
        Err(r) => return r,
    };
    Json(json!({
        "protocols": crate::protocol::SUPPORTED_PROTOCOLS,
        "features": ["comparison", "offline_compare", "export", "references", "intervals", "relations", "layout_identity"],
        "store": store,
        "rules": telemetry_analysis::rule_versions(),
        "limits": {
            "references_per_comparison": crate::comparison::MAX_SLOTS,
            "max_trace_points": MAX_TRACE_POINTS,
            "compare_bytes": MAX_COMPARE_BYTES,
            "export_bytes": MAX_EXPORT_BYTES,
            "offline_concurrency": 1,
            "build_concurrency": 1,
            "offline_per_sec": OFFLINE_PER_SEC,
            "snapshot_points": crate::comparison::MAX_SNAPSHOT_POINTS,
            "correction_points": crate::comparison::MAX_CORRECTION_POINTS,
        },
        "control_enabled": app.auth.control_enabled,
        "caveats": [
            "estimated comparison: anchored = matched curvature features, not a verified position",
            "timing unverified: no independent timing source",
        ],
    }))
    .into_response()
}

pub async fn session_analysis(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    if !valid_session(&id) {
        return bad("invalid session id");
    }
    let a = app.clone();
    let r = blocking(move || {
        let mut lib = ro(&a).map_err(service_err)?;
        let si = classify_sessions(&mut lib, std::slice::from_ref(&id)).map_err(service_err)?.remove(0);
        let fam = families_of(&lib.store).map_err(service_err)?;
        let family = fam.family_of(&id).cloned();
        let relations: Vec<Value> = family
            .as_ref()
            .map(|f| {
                f.members
                    .iter()
                    .filter(|m| **m != id)
                    .filter_map(|m| pair(&lib.store, &id, m).ok())
                    .map(|p| json!({"a": p.a, "b": p.b, "kind": p.kind, "run_samples": p.run_samples, "evidence": p.evidence}))
                    .collect()
            })
            .unwrap_or_default();
        Ok(json!({
            "session_id": id,
            "analysis": si,
            "family": family,
            "relations": relations,
            "relations_evaluated": !fam.not_evaluated.contains(&id),
        }))
    })
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

pub async fn references(State(app): AppState, headers: HeaderMap) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    let a = app.clone();
    let r = blocking(move || {
        let mut lib = ro(&a).map_err(service_err)?;
        let rows = lib.store.references().map_err(store_err)?;
        let sel = lib.store.selection().map_err(store_err)?;
        let mut out = Vec::new();
        let checks = validate_all(&mut lib, &rows).map_err(service_err)?;
        for (row, why) in rows.into_iter().zip(checks) {
            let slot = sel.iter().find(|s| s.reference_id == row.id).map(|s| s.slot);
            out.push(json!({
                "id": row.id, "version": row.version, "kind": row.kind, "label": row.label,
                "car": row.car, "layout": row.layout, "status": row.status, "status_reason": row.status_reason,
                "session_id": row.session_id, "interval_key": row.interval_key,
                "t0_ns": row.t0_ns, "t1_ns": row.t1_ns, "created_at_unix": row.created_at_unix,
                "eligible": why.is_none(), "unavailable_reason": why, "selection_slot": slot,
            }));
        }
        Ok(json!({"references": out}))
    })
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

#[derive(Debug, Deserialize)]
pub struct TraceQuery {
    #[serde(default)]
    channels: Option<String>,
}

fn thin_xy(x: &[f64], y: &[f64], max: usize) -> (Vec<f64>, Vec<f64>) {
    if x.len() <= max {
        return (x.to_vec(), y.to_vec());
    }
    let step = x.len().div_ceil(max);
    let mut xi: Vec<usize> = (0..x.len()).step_by(step).collect();
    if xi.last() != Some(&(x.len() - 1)) {
        xi.push(x.len() - 1);
    }
    (
        xi.iter().map(|&i| x[i]).collect(),
        xi.iter().map(|&i| y[i]).collect(),
    )
}

pub async fn reference_trace(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
    q: Result<Query<TraceQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    let Ok(Query(q)) = q else {
        return bad("invalid query");
    };
    if !valid_ref(&id) {
        return bad("invalid reference id");
    }
    let mut roles = Vec::new();
    for k in q
        .channels
        .as_deref()
        .unwrap_or("speed")
        .split(',')
        .filter(|s| !s.is_empty())
        .take(8)
    {
        match ChRole::from_key(k) {
            Some(r) => roles.push(r),
            None => return bad("unknown channel role"),
        }
    }
    let a = app.clone();
    let r = blocking(move || {
        let mut lib = ro(&a).map_err(service_err)?;
        let row = lib.store.reference(&id).map_err(store_err)?.ok_or_else(|| api_err(StatusCode::NOT_FOUND, "not_found", "no such reference"))?;
        let lap = load(&mut lib, &row).map_err(service_err)?;
        let mut chans = Vec::new();
        for r in roles {
            let (x, y): (Vec<f64>, Vec<f64>) = if r == ChRole::Speed {
                (lap.d_m.clone(), lap.v.iter().map(|&v| f64::from(v)).collect())
            } else if let Some(t) = lap.trace(r) {
                t.t_rel_us
                    .iter()
                    .zip(&t.v)
                    .filter_map(|(&us, &v)| lap.d_at_time(i64::from(us) * 1000).map(|d| (d, f64::from(v))))
                    .unzip()
            } else {
                chans.push(json!({"role": r.key(), "available": false}));
                continue;
            };
            let n = x.len();
            let (x, y) = thin_xy(&x, &y, MAX_TRACE_POINTS);
            chans.push(json!({"role": r.key(), "unit": r.unit(), "available": true, "decimated": x.len() < n, "d_m": x, "v": y}));
        }
        Ok(json!({"reference_id": row.id, "version": row.version, "length_m": lap.length_m, "duration_s": lap.duration_ns as f64 * 1e-9, "anchors_m": lap.anchors.iter().map(|a| a.pos_m).collect::<Vec<_>>(), "channels": chans}))
    })
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

/// `GET /api/v2/track/geometry/{id}`: the canonical geometry (points
/// included) of the loaded session's map, or any stored geometry by content
/// id. Immutable by id (ADR-0010).
pub async fn track_geometry(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    if id.len() != 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return bad("invalid geometry id");
    }
    let json = match app.hub.track_geometry(&id) {
        Some(g) => g.json.clone(),
        None => {
            let root = app.catalog.root().to_path_buf();
            let r = blocking(move || {
                crate::track::read_geometry(&root, &id)
                    .map(|g| g.json.clone())
                    .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "not_found", "no such geometry"))
            })
            .await;
            match r {
                Ok(j) => j,
                Err(r) => return r,
            }
        }
    };
    let mut resp = (StatusCode::OK, json.to_vec()).into_response();
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    resp
}

pub async fn get_comparison(State(app): AppState, headers: HeaderMap) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    Json(json!({"state": app.hub.comparison_state(), "epoch": app.hub.epoch()})).into_response()
}

pub async fn overrides(State(app): AppState, headers: HeaderMap) -> Response {
    if let Err(r) = viewer(&app, &headers) {
        return r;
    }
    let a = app.clone();
    let r = blocking(move || {
        let st = Store::open_read_only(a.catalog.root(), StoreOptions::default()).map_err(store_err)?;
        Ok(json!({"overrides": st.overrides().map_err(store_err)?, "log": st.override_log(200).map_err(store_err)?}))
    })
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

// ------------------------------------------------------- offline compare

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareBody {
    session_id: String,
    interval_key: String,
    references: Vec<String>,
    #[serde(default)]
    partial_start_ns: Option<i64>,
}

fn check_compare(b: &CompareBody) -> Result<CmpRequest, Response> {
    if !valid_session(&b.session_id) || !valid_key(&b.interval_key) {
        return Err(bad("invalid session or interval"));
    }
    if b.references.is_empty()
        || b.references.len() > crate::comparison::MAX_SLOTS
        || !b.references.iter().all(|r| valid_ref(r))
    {
        return Err(bad("1 to 4 valid reference ids"));
    }
    Ok(CmpRequest {
        session: b.session_id.clone(),
        interval_key: b.interval_key.clone(),
        references: b.references.clone(),
        partial_start_ns: b.partial_start_ns,
    })
}

fn points_json(p: &[CmpPoint]) -> Vec<Value> {
    let o = |x: Option<f64>| {
        x.filter(|v| v.is_finite())
            .map_or(Value::Null, |v| json!((v * 1e4).round() / 1e4))
    };
    p.iter()
        .map(|q| {
            json!([
                q.t_ns,
                o(Some(q.d_m)),
                o(q.u_m),
                o(q.delta_s),
                o(q.dv_mps),
                o(q.h_m),
                q.quality.code(),
                q.reason.code(),
                o(q.sigma_t_s),
                o(q.sigma_v_mps)
            ])
        })
        .collect()
}

async fn offline<F>(
    app: Arc<App>,
    headers: HeaderMap,
    body: Result<Json<CompareBody>, JsonRejection>,
    f: F,
) -> Response
where
    F: FnOnce(telemetry_reference::compare::Report, &CmpRequest) -> Result<Value, Response>
        + Send
        + 'static,
{
    if let Err(r) = viewer_post(&app, &headers) {
        return r;
    }
    let Ok(Json(b)) = body else {
        return bad("invalid request");
    };
    let req = match check_compare(&b) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !app.v2.take() {
        return api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many offline comparisons",
        );
    }
    let a = app.clone();
    let r = blocking(move || {
        let Some(_g) = acquire(&a.v2.offline_busy) else {
            return Err(busy());
        };
        let mut lib = ro(&a).map_err(service_err)?;
        let rep = compare(&mut lib, &req).map_err(service_err)?;
        f(rep, &req)
    })
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

pub async fn offline_compare(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<CompareBody>, JsonRejection>,
) -> Response {
    offline(app, headers, body, |rep, _| {
        let mut v = serde_json::to_value(&rep).map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "encoding"))?;
        let traces: Vec<Value> = rep
            .payload
            .slots
            .iter()
            .map(|s| {
                let (pts, thinned) = crate::comparison::thin(&s.points, MAX_TRACE_POINTS);
                json!({"slot": s.slot, "reference_id": s.reference.id, "decimated": thinned, "points": points_json(&pts)})
            })
            .collect();
        v["traces"] = json!(traces);
        v["point_fields"] = json!(["t_ns", "d_m", "u_m", "delta_s", "dv_mps", "h_m", "quality", "reason", "sigma_t_s", "sigma_v_mps"]);
        if v.to_string().len() > MAX_COMPARE_BYTES {
            return Err(api_err(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "comparison response exceeds 4 MiB"));
        }
        Ok(v)
    })
    .await
}

pub async fn export(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<CompareBody>, JsonRejection>,
) -> Response {
    offline(app, headers, body, |rep, req| {
        let t0 = req
            .partial_start_ns
            .or_else(|| {
                req.interval_key
                    .split(':')
                    .nth(1)
                    .and_then(|x| x.parse().ok())
            })
            .unwrap_or(0);
        let v = json!({
            "format": telemetry_reference::compare::REPORT_FORMAT,
            "report": rep,
            "traces_csv": traces_csv(&rep, t0),
            "events_csv": events_csv(&rep),
        });
        if v.to_string().len() > MAX_EXPORT_BYTES {
            return Err(api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "export exceeds 16 MiB; use `simtel compare --out`",
            ));
        }
        Ok(v)
    })
    .await
}

// ------------------------------------------------------------ mutations

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBody {
    session_id: String,
    interval_key: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    partial: Option<(i64, i64)>,
}

async fn mutate<F>(app: Arc<App>, _auth: Authorized, reload: bool, f: F) -> Response
where
    F: FnOnce(&mut Library) -> Result<Value, Response> + Send + 'static,
{
    let a = app.clone();
    let r = blocking(move || {
        let Some(_g) = acquire(&a.v2.write_busy) else {
            return Err(busy());
        };
        let mut lib = rw(&a).map_err(service_err)?;
        let v = f(&mut lib)?;
        // identity inputs may have changed: re-validate references
        let orphaned = revalidate_all(&mut lib, ACTOR_OPERATOR).map_err(service_err)?;
        Ok(json!({"result": v, "orphaned": orphaned}))
    })
    .await;
    match r {
        Ok(v) => {
            if reload {
                app.hub.reload_comparison().await;
            }
            Json(v).into_response()
        }
        Err(r) => r,
    }
}

pub async fn create_reference(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<CreateBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(b)) = body else {
        return bad("invalid request");
    };
    if !valid_session(&b.session_id) || !valid_key(&b.interval_key) {
        return bad("invalid session or interval");
    }
    let a2 = app.clone();
    mutate(app, auth, false, move |lib| {
        let Some(_g) = acquire(&a2.v2.build_busy) else {
            return Err(busy());
        };
        let row = match b.partial {
            None => create_full(
                lib,
                &b.session_id,
                &b.interval_key,
                &b.label,
                ACTOR_OPERATOR,
            ),
            Some((t0, t1)) => create_partial(
                lib,
                &b.session_id,
                &b.interval_key,
                t0,
                t1,
                &b.label,
                ACTOR_OPERATOR,
            ),
        }
        .map_err(service_err)?;
        Ok(json!({"id": row.id, "version": row.version, "kind": row.kind}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelBody {
    label: String,
}

pub async fn retire_reference(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if !valid_ref(&id) {
        return bad("invalid reference id");
    }
    mutate(app, auth, true, move |lib| {
        lib.store
            .set_reference_status(&id, "retired", Some("retired by operator"), ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"id": id, "status": "retired"}))
    })
    .await
}

pub async fn relabel_reference(
    State(app): AppState,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<LabelBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(b)) = body else {
        return bad("invalid request");
    };
    if !valid_ref(&id) {
        return bad("invalid reference id");
    }
    mutate(app, auth, true, move |lib| {
        lib.store
            .set_reference_label(&id, &b.label, ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"id": id}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionBody {
    references: Vec<String>,
    epoch: Option<u32>,
}

pub async fn set_comparison(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<SelectionBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(b)) = body else {
        return bad("invalid request");
    };
    if b.references.len() > crate::comparison::MAX_SLOTS
        || !b.references.iter().all(|r| valid_ref(r))
    {
        return bad("at most 4 valid reference ids");
    }
    if let Some(e) = b.epoch
        && e != app.hub.epoch()
    {
        return api_err(
            StatusCode::CONFLICT,
            "stale_epoch",
            "the replay moved on; reload the state",
        );
    }
    mutate(app, auth, true, move |lib| {
        lib.store
            .set_selection(&b.references, ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"selection": b.references}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutBody {
    session_id: String,
    layout: Option<String>,
    #[serde(default)]
    confirm: bool,
}

pub async fn assign_layout(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<LayoutBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(b)) = body else {
        return bad("invalid request");
    };
    if !valid_session(&b.session_id)
        || b.layout
            .as_ref()
            .is_some_and(|l| !telemetry_storage::v2::is_slug(l))
    {
        return bad("invalid session or layout slug");
    }
    if !b.confirm {
        return api_err(
            StatusCode::BAD_REQUEST,
            "confirm_required",
            "layout assignment needs confirm: true",
        );
    }
    mutate(app, auth, true, move |lib| {
        lib.store
            .assign_layout(&b.session_id, b.layout.as_deref(), ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"session_id": b.session_id, "layout": b.layout}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoLayoutBody {
    session_id: String,
}

pub async fn undo_layout(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<UndoLayoutBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(b)) = body else {
        return bad("invalid request");
    };
    if !valid_session(&b.session_id) {
        return bad("invalid session");
    }
    mutate(app, auth, true, move |lib| {
        lib.store
            .assign_layout(&b.session_id, None, ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"session_id": b.session_id, "layout": null}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamilyBody {
    op: String,
    a: String,
    #[serde(default)]
    b: Option<String>,
}

pub async fn family(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<FamilyBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(f)) = body else {
        return bad("invalid request");
    };
    if !matches!(f.op.as_str(), "split" | "merge" | "representative")
        || !valid_session(&f.a)
        || f.b.as_deref().is_some_and(|b| !valid_session(b))
    {
        return bad("invalid family override");
    }
    mutate(app, auth, true, move |lib| {
        let id = lib
            .store
            .add_override(&f.op, &f.a, f.b.as_deref(), ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"override": id}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoBody {
    id: i64,
}

pub async fn family_undo(
    State(app): AppState,
    headers: HeaderMap,
    body: Result<Json<UndoBody>, JsonRejection>,
) -> Response {
    let auth = match operator(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(u)) = body else {
        return bad("invalid request");
    };
    mutate(app, auth, true, move |lib| {
        let ok = lib
            .store
            .undo_override(u.id, ACTOR_OPERATOR)
            .map_err(store_err)?;
        Ok(json!({"override": u.id, "undone": ok}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_validation() {
        assert!(valid_ref("r-0123456789abcdef"));
        assert!(!valid_ref("r-0123456789ABCDEF"));
        assert!(!valid_ref("r-../../etc/passwd"));
        assert!(valid_key("1:2000000000:102205505000"));
        assert!(!valid_key("1;drop"));
    }

    #[test]
    fn bucket_limits_rate() {
        let s = V2State::default();
        assert!(s.take() && s.take());
        assert!(!s.take());
    }
}
