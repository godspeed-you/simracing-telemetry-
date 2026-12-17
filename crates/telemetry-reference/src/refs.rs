//! References: identity, creation, re-validation, cached arrays and
//! compatibility (ADR-0005 §5).

use crate::data::SessionData;
use crate::intervals::{SessionIntervals, TIMING_DOMAIN, classify_sessions};
use crate::{Library, Result, ServiceError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use telemetry_analysis::align::Params;
use telemetry_analysis::intervals::{Boundary, Interval, IntervalClass};
use telemetry_analysis::reference::{BuildError, MAX_REFERENCE_BYTES, ReferenceLap, RunInputs};
use telemetry_analysis::roles::Role;
use telemetry_analysis::series::Series;
use telemetry_analysis::{
    ALIGN_VERSION, ANCHORS_VERSION, CURVATURE_VERSION, LAPS_VERSION, ODOMETER_VERSION,
    ROLES_VERSION,
};
use telemetry_storage::v2::{NewReference, ReferenceRow, cache_key};

/// Roles stored with a reference (comparison channels and traces).
pub const REF_ROLES: [Role; 9] = [
    Role::Speed,
    Role::YawRate,
    Role::Gear,
    Role::Fuel,
    Role::Brake,
    Role::Throttle,
    Role::Steer,
    Role::GLat,
    Role::GLon,
];
/// Roles kept as reference traces.
pub const TRACE_ROLES: [Role; 5] = [
    Role::Brake,
    Role::Throttle,
    Role::Steer,
    Role::GLat,
    Role::GLon,
];

pub const IDENTITY_FORMAT: &str = "ref-identity-1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoundaryId {
    pub t_ns: i64,
    pub source: String,
    pub raw_value: Option<f64>,
    pub resolution_ns: i64,
}

impl BoundaryId {
    fn of(b: &Boundary) -> BoundaryId {
        BoundaryId {
            t_ns: b.t_ns,
            source: serde_json::to_value(b.source)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            raw_value: b.raw_value,
            resolution_ns: b.resolution_ns,
        }
    }
}

/// Every input that changes a reference's arrays or meaning.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub format: String,
    /// `full` or `partial-inspection`.
    pub kind: String,
    pub session: String,
    pub ld_sha256: String,
    pub ldx_sha256: String,
    pub start: BoundaryId,
    pub end: BoundaryId,
    pub end_is_crossing: bool,
    pub rules: Vec<(String, String)>,
    /// `(role, channel id, source unit)` of every mapped comparison role.
    pub mapping: Vec<(String, String, String)>,
    pub layout: String,
    pub car: String,
    pub simulator: Option<String>,
    pub direction: Option<String>,
    pub timing_domain: String,
}

impl Identity {
    pub fn id(&self) -> String {
        let j = serde_json::to_vec(self).expect("identity serializes");
        let h = Sha256::digest(&j);
        format!("r-{}", &telemetry_core::hash::to_hex(&h)[..16])
    }
}

fn rules() -> Vec<(String, String)> {
    [
        ("laps", LAPS_VERSION),
        ("odometer", ODOMETER_VERSION),
        ("curvature", CURVATURE_VERSION),
        ("anchors", ANCHORS_VERSION),
        ("align", ALIGN_VERSION),
        ("roles", ROLES_VERSION),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect()
}

/// Identity inputs from metadata only (no sample data is loaded).
#[derive(Clone, Copy, Debug)]
pub struct IdentityInputs<'a> {
    pub meta: &'a telemetry_core::session::SessionMeta,
    pub roles: &'a telemetry_analysis::roles::RoleMap,
}

impl<'a> From<&'a SessionData> for IdentityInputs<'a> {
    fn from(d: &'a SessionData) -> Self {
        IdentityInputs {
            meta: &d.meta,
            roles: &d.roles,
        }
    }
}

fn mapping(d: &IdentityInputs) -> Vec<(String, String, String)> {
    let mut m: Vec<(String, String, String)> = REF_ROLES
        .iter()
        .filter_map(|r| {
            let i = d.roles.index(*r)?;
            let c = d.meta.channels.get(i)?;
            Some((r.key().to_string(), c.id.clone(), c.source_unit.clone()))
        })
        .collect();
    m.sort();
    m
}

fn file_sha(d: &IdentityInputs, role: &str) -> String {
    d.meta
        .source
        .files
        .iter()
        .find(|f| f.role == role)
        .map_or_else(|| "none".to_string(), |f| f.sha256.clone())
}

/// Identity of a full reference from a classified interval.
pub fn identity_for(si: &SessionIntervals, iv: &Interval, d: &IdentityInputs) -> Result<Identity> {
    let layout = si.layout.resolved().ok_or_else(|| {
        ServiceError::Refused(format!(
            "layout {}: {}",
            si.layout.status,
            si.layout.reason.clone().unwrap_or_default()
        ))
    })?;
    let car = si
        .car
        .clone()
        .ok_or_else(|| ServiceError::Refused("car unknown (LD vehicle field empty)".into()))?;
    Ok(Identity {
        format: IDENTITY_FORMAT.into(),
        kind: "full".into(),
        session: si.session.clone(),
        ld_sha256: file_sha(d, "primary"),
        ldx_sha256: file_sha(d, "ldx"),
        start: BoundaryId::of(&iv.start),
        end: BoundaryId::of(&iv.end),
        end_is_crossing: iv.end.source.is_crossing(),
        rules: rules(),
        mapping: mapping(d),
        layout: layout.into(),
        car,
        simulator: si.simulator.clone(),
        direction: iv.direction.clone(),
        timing_domain: TIMING_DOMAIN.into(),
    })
}

fn build_lap(
    d: &SessionData,
    t0: i64,
    t1: i64,
    end_is_crossing: bool,
) -> std::result::Result<ReferenceLap, BuildError> {
    let traces: Vec<(Role, &Series)> = TRACE_ROLES
        .iter()
        .filter_map(|r| d.get(*r).map(|s| (*r, s)))
        .collect();
    let inp = RunInputs {
        speed: d.get(Role::Speed),
        yaw: d.get(Role::YawRate),
        gear: d.get(Role::Gear),
        fuel: d.get(Role::Fuel),
        traces: &traces,
    };
    ReferenceLap::build(
        &inp,
        t0,
        t1,
        end_is_crossing,
        &Params::default(),
        MAX_REFERENCE_BYTES,
    )
}

fn build_error(e: BuildError) -> ServiceError {
    ServiceError::Refused(format!("reference cannot be built: {e:?}"))
}

fn find_interval<'a>(si: &'a SessionIntervals, key: &str) -> Result<&'a Interval> {
    si.intervals
        .iter()
        .find(|i| i.key == key)
        .ok_or_else(|| ServiceError::NotFound(format!("interval {key} of {}", si.session)))
}

fn arrays_key(id: &str) -> String {
    cache_key(&[
        "reference",
        ALIGN_VERSION,
        ANCHORS_VERSION,
        CURVATURE_VERSION,
        id,
    ])
}

/// Create a full reference from a `consistent` interval (operator).
pub fn create_full(
    lib: &mut Library,
    session: &str,
    interval_key: &str,
    label: &str,
    actor: &str,
) -> Result<ReferenceRow> {
    let si = classify_sessions(lib, &[session.to_string()])?.remove(0);
    let iv = find_interval(&si, interval_key)?.clone();
    if iv.class != IntervalClass::Consistent {
        return Err(ServiceError::Refused(format!(
            "interval {interval_key} is {} ({}); only consistent intervals can be full references",
            iv.class.label(),
            iv.reasons.join("; ")
        )));
    }
    let d = SessionData::load(&lib.store, session, &REF_ROLES, false)?;
    let ident = identity_for(&si, &iv, &IdentityInputs::from(&d))?;
    let lap =
        build_lap(&d, iv.start.t_ns, iv.end.t_ns, ident.end_is_crossing).map_err(build_error)?;
    insert(lib, &ident, &lap, interval_key, label, actor)
}

/// Create a partial-inspection reference over user-selected endpoints
/// inside one interval (separate comparison type: never a lap, no
/// whole-run delta, no extrapolation).
pub fn create_partial(
    lib: &mut Library,
    session: &str,
    interval_key: &str,
    t0_ns: i64,
    t1_ns: i64,
    label: &str,
    actor: &str,
) -> Result<ReferenceRow> {
    let si = classify_sessions(lib, &[session.to_string()])?.remove(0);
    let iv = find_interval(&si, interval_key)?.clone();
    if !(iv.start.t_ns <= t0_ns && t0_ns < t1_ns && t1_ns <= iv.end.t_ns) {
        return Err(ServiceError::Refused(
            "partial endpoints must lie inside the interval".into(),
        ));
    }
    let d = SessionData::load(&lib.store, session, &REF_ROLES, false)?;
    let mut ident = identity_for(&si, &iv, &IdentityInputs::from(&d))?;
    ident.kind = "partial-inspection".into();
    let user = |t: i64| BoundaryId {
        t_ns: t,
        source: "user".into(),
        raw_value: None,
        resolution_ns: 1,
    };
    ident.start = user(t0_ns);
    ident.end = user(t1_ns);
    ident.end_is_crossing = false;
    let lap = build_lap(&d, t0_ns, t1_ns, false).map_err(build_error)?;
    insert(lib, &ident, &lap, interval_key, label, actor)
}

fn insert(
    lib: &mut Library,
    ident: &Identity,
    lap: &ReferenceLap,
    interval_key: &str,
    label: &str,
    actor: &str,
) -> Result<ReferenceRow> {
    if lap.bytes() > MAX_REFERENCE_BYTES {
        return Err(ServiceError::Refused(format!(
            "reference arrays {} B exceed {} B",
            lap.bytes(),
            MAX_REFERENCE_BYTES
        )));
    }
    let id = ident.id();
    let row = lib.store.insert_reference(&NewReference {
        id: id.clone(),
        kind: ident.kind.clone(),
        car: ident.car.clone(),
        layout: ident.layout.clone(),
        label: label.chars().take(80).collect(),
        session_id: ident.session.clone(),
        interval_key: interval_key.into(),
        t0_ns: ident.start.t_ns,
        t1_ns: ident.end.t_ns,
        identity_json: serde_json::to_string(ident)?,
        created_by: actor.into(),
    })?;
    let bytes = lap.encode();
    let _ = lib.store.cache_put(
        &arrays_key(&id),
        "reference",
        ALIGN_VERSION,
        &bytes,
        lib.cache_limit,
    );
    Ok(row)
}

/// Why a stored reference cannot be used now (`None` = usable).
pub fn validate(lib: &mut Library, row: &ReferenceRow) -> Result<Option<String>> {
    Ok(validate_all(lib, std::slice::from_ref(row))?.remove(0))
}

/// [`validate`] for several references, classifying their sessions once.
/// Uses metadata only (no sample data is loaded).
pub fn validate_all(lib: &mut Library, rows: &[ReferenceRow]) -> Result<Vec<Option<String>>> {
    let mut sessions: Vec<String> = rows
        .iter()
        .filter(|r| r.status == "active")
        .map(|r| r.session_id.clone())
        .collect();
    sessions.sort();
    sessions.dedup();
    let known: std::collections::BTreeSet<String> =
        lib.store.list()?.into_iter().map(|s| s.id).collect();
    sessions.retain(|s| known.contains(s));
    let classified: std::collections::BTreeMap<String, SessionIntervals> = if sessions.is_empty() {
        Default::default()
    } else {
        classify_sessions(lib, &sessions)?
            .into_iter()
            .map(|s| (s.session.clone(), s))
            .collect()
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(validate_one(lib, row, &classified)?);
    }
    Ok(out)
}

fn validate_one(
    lib: &mut Library,
    row: &ReferenceRow,
    classified: &std::collections::BTreeMap<String, SessionIntervals>,
) -> Result<Option<String>> {
    if row.status != "active" {
        return Ok(Some(format!("reference is {}", row.status)));
    }
    let stored: Identity = match serde_json::from_str(&row.identity_json) {
        Ok(i) => i,
        Err(e) => return Ok(Some(format!("identity unreadable: {e}"))),
    };
    if stored.format != IDENTITY_FORMAT || stored.rules != rules() {
        return Ok(Some("rule versions changed since creation".into()));
    }
    let Some(si) = classified.get(&row.session_id) else {
        return Ok(Some("source session missing".into()));
    };
    let Ok(iv) = find_interval(si, &row.interval_key) else {
        return Ok(Some("interval no longer exists".into()));
    };
    if stored.kind == "full" && iv.class != IntervalClass::Consistent {
        return Ok(Some(format!("interval is now {}", iv.class.label())));
    }
    let meta = lib
        .store
        .meta(&telemetry_core::session::SessionId(row.session_id.clone()))?;
    let roles = telemetry_analysis::roles::resolve(&meta);
    let mut now = match identity_for(
        si,
        iv,
        &IdentityInputs {
            meta: &meta,
            roles: &roles,
        },
    ) {
        Ok(i) => i,
        Err(ServiceError::Refused(why)) => return Ok(Some(why)),
        Err(e) => return Err(e),
    };
    if stored.kind != "full" {
        now.kind = stored.kind.clone();
        now.start = stored.start.clone();
        now.end = stored.end.clone();
        now.end_is_crossing = false;
    }
    if now.id() != row.id {
        let mut diff = Vec::new();
        if now.layout != stored.layout {
            diff.push("layout");
        }
        if now.car != stored.car {
            diff.push("car");
        }
        if now.mapping != stored.mapping {
            diff.push("channel mapping");
        }
        if now.ldx_sha256 != stored.ldx_sha256 {
            diff.push("LDX sidecar");
        }
        if now.start != stored.start || now.end != stored.end {
            diff.push("boundaries");
        }
        if now.direction != stored.direction {
            diff.push("direction");
        }
        return Ok(Some(format!(
            "identity inputs changed: {}",
            if diff.is_empty() {
                "other".into()
            } else {
                diff.join(", ")
            }
        )));
    }
    Ok(None)
}

/// Re-validate and mark references whose identity inputs changed as
/// `orphaned` (writable handle). Returns `(id, reason)` of changes.
pub fn revalidate_all(lib: &mut Library, actor: &str) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let rows: Vec<ReferenceRow> = lib
        .store
        .references()?
        .into_iter()
        .filter(|r| r.status == "active")
        .collect();
    let checks = validate_all(lib, &rows)?;
    for (row, why) in rows.into_iter().zip(checks) {
        if let Some(why) = why {
            if lib.writable() {
                lib.store
                    .set_reference_status(&row.id, "orphaned", Some(&why), actor)?;
            }
            out.push((row.id, why));
        }
    }
    Ok(out)
}

/// Reference arrays (cache or rebuilt from raw samples). Callers validate
/// first; this only rebuilds what the identity describes.
pub fn load(lib: &mut Library, row: &ReferenceRow) -> Result<Arc<ReferenceLap>> {
    let ident: Identity = serde_json::from_str(&row.identity_json)?;
    let key = arrays_key(&row.id);
    let session = row.session_id.clone();
    let bytes = lib.cached_bytes(&key, "reference", ALIGN_VERSION, |st| {
        let d = SessionData::load(st, &session, &REF_ROLES, false)?;
        let lap = build_lap(&d, ident.start.t_ns, ident.end.t_ns, ident.end_is_crossing)
            .map_err(build_error)?;
        Ok(lap.encode())
    })?;
    ReferenceLap::decode(&bytes)
        .map(Arc::new)
        .ok_or_else(|| ServiceError::Refused("cached reference arrays failed to decode".into()))
}

/// Comparison compatibility of a reference with a current interval.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compatibility {
    pub compatible: bool,
    pub refusals: Vec<String>,
    pub notes: Vec<String>,
}

pub fn compatibility(reference: &Identity, cur: &SessionIntervals, iv: &Interval) -> Compatibility {
    let mut c = Compatibility::default();
    match cur.layout.resolved() {
        Some(l) if l == reference.layout => {}
        Some(l) => c.refusals.push(format!(
            "layout {l} differs from the reference layout {}",
            reference.layout
        )),
        None => c
            .refusals
            .push(format!("current layout {}", cur.layout.status)),
    }
    match &cur.car {
        Some(car) if *car == reference.car => {}
        Some(car) => c.refusals.push(format!(
            "car {car} differs from the reference car {}",
            reference.car
        )),
        None => c.refusals.push("current car unknown".into()),
    }
    if cur.timing_domain != reference.timing_domain {
        c.refusals.push("timing domain differs".into());
    }
    match (&iv.direction, &reference.direction) {
        (Some(a), Some(b)) if a != b => c.refusals.push(format!("direction {a} differs from {b}")),
        (None, _) | (_, None) => c.notes.push("direction not evaluable on one side".into()),
        _ => {}
    }
    match (&cur.simulator, &reference.simulator) {
        (Some(a), Some(b)) if a != b => c.refusals.push(format!("simulator {a} differs from {b}")),
        (None, None) => c.notes.push("simulator unknown on both sides".into()),
        (None, _) | (_, None) => c.notes.push("simulator known on one side only".into()),
        _ => {}
    }
    if !iv.start.source.is_crossing() {
        c.refusals
            .push("current interval has no comparable start boundary".into());
    }
    c.compatible = c.refusals.is_empty();
    c
}
