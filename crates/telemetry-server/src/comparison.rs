//! Shared live comparison (ADR-0007): one primary reference and up to three
//! overlays bound to the hub's replay context.
//!
//! The replay's sample timestamps act as the clock: when the replay has
//! delivered samples up to `T`, the comparator consumes the stored session
//! samples with `t <= T` through the same time-ordered merge as the offline
//! comparison (`telemetry_analysis::align::drive`), so the finalized replay
//! result equals the offline result. A seek or epoch change rebuilds the
//! engine by bounded prefix reconstruction from the last comparable start
//! boundary at or before the new position (ADR-0006 §3).
//!
//! Lock order: `Hub::cmp` before `Hub::inner`.

use crate::protocol::Text;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use telemetry_analysis::align::{CmpPoint, Comparator, Emit, Params, Streams, drive};
use telemetry_analysis::reference::ReferenceLap;
use telemetry_analysis::roles::{Role, resolve};
use telemetry_analysis::series::Series;
use telemetry_analysis::{Quality, rule_versions};
use telemetry_core::session::Session;
use telemetry_reference::Library;
use telemetry_reference::intervals::classify_sessions;
use telemetry_reference::refs::{Identity, load, validate_all};
use telemetry_storage::{Store, StoreOptions};

/// References per shared comparison.
pub const MAX_SLOTS: usize = 4;
/// Points per slot and display frame.
pub const K_CMP: usize = 16;
/// Points in a snapshot / correction message.
pub const MAX_SNAPSHOT_POINTS: usize = 2048;
pub const MAX_CORRECTION_POINTS: usize = 1024;
/// Run history kept per slot for snapshots (oldest dropped beyond).
pub const MAX_HISTORY: usize = 40_000;
/// Longest prefix replayed to rebuild after a seek (ns).
pub const MAX_PREFIX_NS: i64 = 1_200_000_000_000;
/// Source time per chunk of the prefix replay (bounds transient memory).
pub const PREFIX_CHUNK_NS: i64 = 2_000_000_000;

#[derive(Clone, Debug)]
pub struct RefSlot {
    pub id: String,
    pub version: i64,
    pub label: String,
    pub car: String,
    pub layout: String,
    pub kind: String,
    pub reason: Option<String>,
    pub lap: Option<Arc<ReferenceLap>>,
    /// First 32 bits of the reference ID (binary frames).
    pub tag: u32,
}

impl RefSlot {
    fn state(&self, k: usize) -> Value {
        json!({
            "slot": k,
            "role": if k == 0 { "primary" } else { "overlay" },
            "reference_id": self.id,
            "version": self.version,
            "label": self.label,
            "car": self.car,
            "layout": self.layout,
            "kind": self.kind,
            "status": if self.lap.is_some() { "active" } else { "unavailable" },
            "reason": self.reason,
            "length_m": self.lap.as_ref().map(|l| l.length_m),
            "duration_s": self.lap.as_ref().map(|l| l.duration_ns as f64 * 1e-9),
            "tag": self.tag,
        })
    }
}

/// Inputs of a comparison, prepared on a blocking worker.
#[derive(Debug, Default)]
pub struct Prepared {
    pub session_id: Option<String>,
    /// `inactive`, `active`, `unavailable` or `store_not_migrated`.
    pub status: String,
    pub reasons: Vec<String>,
    pub slots: Vec<RefSlot>,
    pub boundaries: Vec<i64>,
    pub speed: Option<Series>,
    pub yaw: Option<Series>,
    pub gear: Option<Series>,
    pub fuel: Option<Series>,
}

fn tag_of(id: &str) -> u32 {
    u32::from_str_radix(id.trim_start_matches("r-").get(..8).unwrap_or("0"), 16).unwrap_or(0)
}

/// Build the comparison inputs for the loaded session (blocking).
pub fn prepare(root: &Path, session: Option<&Session>) -> Prepared {
    let mut p = Prepared {
        status: "inactive".into(),
        ..Prepared::default()
    };
    // A short per-operation write handle lets derived results (interval
    // facts, reference arrays) be cached (ADR-0005 §7); a busy writer or a
    // v1 store falls back to read-only (nothing is cached then).
    let writable = Store::open(
        root,
        StoreOptions {
            lock_timeout: std::time::Duration::from_millis(200),
            min_free_bytes: 0,
            ..StoreOptions::default()
        },
    )
    .map(|(s, _)| s);
    let store = match writable.or_else(|_| Store::open_read_only(root, StoreOptions::default())) {
        Ok(s) => s,
        Err(_) => {
            p.status = "unavailable".into();
            p.reasons.push("store could not be opened".into());
            return p;
        }
    };
    if store.layout_version() < 2 {
        p.status = "store_not_migrated".into();
        p.reasons
            .push("store catalog version 1: run `simtel migrate`".into());
        return p;
    }
    let mut lib = Library::new(store);
    let sel = lib.store.selection().unwrap_or_default();
    if sel.is_empty() {
        p.reasons.push("no reference selected".into());
        return p;
    }
    let Some(session) = session else {
        // show the selection without inputs
        for s in sel.iter().take(MAX_SLOTS) {
            let row = lib.store.reference(&s.reference_id).ok().flatten();
            p.slots.push(RefSlot {
                id: s.reference_id.clone(),
                version: row.as_ref().map_or(0, |r| r.version),
                label: row.as_ref().map(|r| r.label.clone()).unwrap_or_default(),
                car: row.as_ref().map(|r| r.car.clone()).unwrap_or_default(),
                layout: row.as_ref().map(|r| r.layout.clone()).unwrap_or_default(),
                kind: row.as_ref().map(|r| r.kind.clone()).unwrap_or_default(),
                reason: Some(
                    if row.is_some() {
                        "no session loaded"
                    } else {
                        "reference not found"
                    }
                    .into(),
                ),
                lap: None,
                tag: tag_of(&s.reference_id),
            });
        }
        p.reasons.push("no session loaded".into());
        return p;
    };
    let sid = session.meta.id.as_str().to_string();
    p.session_id = Some(sid.clone());
    let si = match classify_sessions(&mut lib, std::slice::from_ref(&sid)) {
        Ok(mut v) => Some(v.remove(0)),
        Err(e) => {
            p.reasons.push(format!(
                "session analysis unavailable: {}",
                crate::catalog::redact_text(&e.to_string())
            ));
            None
        }
    };
    if let Some(si) = &si {
        let mut b: Vec<i64> = si
            .intervals
            .iter()
            .flat_map(|iv| {
                [
                    iv.start.source.is_crossing().then_some(iv.start.t_ns),
                    iv.end.source.is_crossing().then_some(iv.end.t_ns),
                ]
            })
            .flatten()
            .collect();
        b.sort_unstable();
        b.dedup();
        p.boundaries = b;
        if p.boundaries.is_empty() {
            p.reasons
                .push("no comparable start boundary in this session".into());
        }
    }
    // validate the selected references in one pass (metadata only)
    let rows: Vec<_> = sel
        .iter()
        .take(MAX_SLOTS)
        .filter_map(|s| lib.store.reference(&s.reference_id).ok().flatten())
        .collect();
    let checks = validate_all(&mut lib, &rows);
    let check_of = |id: &str| -> Option<String> {
        match &checks {
            Ok(v) => rows
                .iter()
                .position(|r| r.id == id)
                .and_then(|k| v[k].clone()),
            Err(e) => Some(crate::catalog::redact_text(&e.to_string())),
        }
    };
    for s in sel.iter().take(MAX_SLOTS) {
        let row = match rows.iter().find(|r| r.id == s.reference_id).cloned() {
            Some(r) => r,
            None => {
                p.slots.push(RefSlot {
                    id: s.reference_id.clone(),
                    version: 0,
                    label: String::new(),
                    car: String::new(),
                    layout: String::new(),
                    kind: String::new(),
                    reason: Some("reference not found".into()),
                    lap: None,
                    tag: tag_of(&s.reference_id),
                });
                continue;
            }
        };
        let mut slot = RefSlot {
            id: row.id.clone(),
            version: row.version,
            label: row.label.clone(),
            car: row.car.clone(),
            layout: row.layout.clone(),
            kind: row.kind.clone(),
            reason: None,
            lap: None,
            tag: tag_of(&row.id),
        };
        let ident: Option<Identity> = serde_json::from_str(&row.identity_json).ok();
        slot.reason = check_of(&row.id);
        if slot.reason.is_none() && row.kind != "full" {
            slot.reason = Some("partial-inspection references are offline only".into());
        }
        if slot.reason.is_none()
            && let (Some(si), Some(id)) = (&si, &ident)
        {
            let mut refusals = Vec::new();
            match si.layout.resolved() {
                Some(l) if l == id.layout => {}
                Some(l) => refusals.push(format!(
                    "layout {l} differs from the reference layout {}",
                    id.layout
                )),
                None => refusals.push(format!("current layout {}", si.layout.status)),
            }
            match &si.car {
                Some(c) if *c == id.car => {}
                Some(c) => {
                    refusals.push(format!("car {c} differs from the reference car {}", id.car))
                }
                None => refusals.push("current car unknown".into()),
            }
            if let (Some(a), Some(b)) = (&si.simulator, &id.simulator)
                && a != b
            {
                refusals.push(format!("simulator {a} differs from {b}"));
            }
            if !refusals.is_empty() {
                slot.reason = Some(refusals.join("; "));
            }
        }
        if slot.reason.is_none() {
            match load(&mut lib, &row) {
                Ok(l) => slot.lap = Some(l),
                Err(e) => slot.reason = Some(crate::catalog::redact_text(&e.to_string())),
            }
        }
        p.slots.push(slot);
    }
    let roles = resolve(&session.meta);
    let series = |r: Role| {
        roles
            .index(r)
            .and_then(|i| session.channels.get(i))
            .and_then(|c| Series::from_channel(c, false))
    };
    p.speed = series(Role::Speed);
    p.yaw = series(Role::YawRate);
    p.gear = series(Role::Gear);
    p.fuel = series(Role::Fuel);
    if p.speed.is_none() {
        p.reasons
            .push("SPEED channel missing or unit not accepted".into());
    }
    let active = p.slots.iter().any(|s| s.lap.is_some());
    p.status = if active && p.speed.is_some() && !p.boundaries.is_empty() {
        "active".into()
    } else {
        "unavailable".into()
    };
    p
}

/// Compact history point (48 bytes instead of ~120 for `CmpPoint`):
/// progress and delta stay f64 (exact for the equivalence tests), the
/// display-only scales are f32 (NaN = none).
#[derive(Clone, Copy, Debug, PartialEq)]
struct HPoint {
    t_ns: i64,
    u: f64,
    delta: f64,
    dv: f32,
    h: f32,
    st: f32,
    sv: f32,
    q: Quality,
    r: telemetry_analysis::Reason,
}

impl HPoint {
    fn of(p: &CmpPoint) -> HPoint {
        let f = |x: Option<f64>| x.map_or(f32::NAN, |v| v as f32);
        HPoint {
            t_ns: p.t_ns,
            u: p.u_m.unwrap_or(f64::NAN),
            delta: p.delta_s.unwrap_or(f64::NAN),
            dv: f(p.dv_mps),
            h: f(p.h_m),
            st: f(p.sigma_t_s),
            sv: f(p.sigma_v_mps),
            q: p.quality,
            r: p.reason,
        }
    }

    fn to_cmp(self) -> CmpPoint {
        let o = |x: f64| x.is_finite().then_some(x);
        let o32 = |x: f32| x.is_finite().then_some(f64::from(x));
        CmpPoint {
            t_ns: self.t_ns,
            d_m: 0.0,
            u_m: o(self.u),
            quality: self.q,
            reason: self.r,
            h_m: o32(self.h),
            delta_s: o(self.delta),
            sigma_t_s: o32(self.st),
            dv_mps: o32(self.dv),
            sigma_v_mps: o32(self.sv),
        }
    }
}

/// Indices kept when thinning `n` points to at most `max` (first, last,
/// every quality change, evenly spaced); never interpolates.
fn thin_idx(n: usize, q: impl Fn(usize) -> Quality, max: usize) -> Vec<usize> {
    if n <= max {
        return (0..n).collect();
    }
    let mut keep = vec![0, n - 1];
    for i in 1..n {
        if q(i) != q(i - 1) {
            keep.push(i - 1);
            keep.push(i);
        }
    }
    let budget = max.saturating_sub(keep.len()).max(2);
    let step = n.div_ceil(budget);
    keep.extend((0..n).step_by(step.max(1)));
    keep.sort_unstable();
    keep.dedup();
    keep.truncate(max);
    if let Some(l) = keep.last_mut() {
        *l = n - 1;
    }
    keep
}

/// One comparison frame (binary message type 2), shared per rate.
#[derive(Clone, Debug, PartialEq)]
pub struct CmpFrame {
    pub epoch: u32,
    pub generation: u32,
    pub seq: u64,
    pub position_ns: i64,
    pub blocks: Vec<CmpBlock>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CmpBlock {
    pub slot: u8,
    pub decimated: bool,
    pub revision: u32,
    pub tag: u32,
    pub points: Vec<CmpPoint>,
}

/// Engine state (behind `Hub::cmp`).
#[derive(Debug, Default)]
pub struct CmpState {
    pub generation: u32,
    pub epoch: u32,
    pub prepared: Option<Arc<Prepared>>,
    engine: Option<Comparator>,
    /// engine slot -> selection slot
    map: Vec<usize>,
    processed_to: i64,
    run: Option<u32>,
    hist: Vec<VecDeque<HPoint>>,
    revision: Vec<u32>,
    corr_seq: Vec<u64>,
    acc: [Vec<Vec<CmpPoint>>; 2],
    seq: [u64; 2],
    /// A rebuild for (generation, epoch) is running on the comparison
    /// worker; nothing of this epoch is sent until it is published.
    pending: Option<Pending>,
    pub stats: CmpStats,
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    /// Newest replay time reached while the rebuild ran (catch-up target).
    want_to: i64,
    /// The source ended while the rebuild ran.
    finished: bool,
}

/// `(generation, epoch)` as one number: what a rebuild is valid for.
pub fn ticket(generation: u32, epoch: u32) -> u64 {
    (u64::from(generation) << 32) | u64::from(epoch)
}

/// A prefix rebuild to run off the hub lock (ADR-0007 amendment 1).
#[derive(Debug)]
pub struct RebuildJob {
    pub prepared: Arc<Prepared>,
    pub generation: u32,
    pub epoch: u32,
    pub position_ns: i64,
    /// History buffers recycled from the previous state (capacity reuse).
    hist: Vec<VecDeque<HPoint>>,
}

impl RebuildJob {
    pub fn ticket(&self) -> u64 {
        ticket(self.generation, self.epoch)
    }

    /// Run the bounded prefix replay. `cancelled` is polled between the
    /// 2 s chunks; `None` when cancelled.
    pub fn run(self, cancelled: &dyn Fn() -> bool) -> Option<CmpState> {
        let mut st = CmpState {
            generation: self.generation,
            prepared: Some(self.prepared),
            hist: self.hist,
            ..CmpState::default()
        };
        st.rebuild_with(self.epoch, self.position_ns, cancelled)
            .then_some(st)
    }
}

#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct CmpStats {
    pub rebuilds: u64,
    /// Longest catch-up after publishing a rebuild (under the hub lock).
    pub catchup_us_max: u64,
    pub rebuild_us_max: u64,
    pub rebuild_us_last: u64,
    pub advance_us_total: u64,
    pub advances: u64,
    pub corrections: u64,
    pub correction_points_max: u64,
    pub frames: u64,
    pub runs: u64,
}

fn opt(x: Option<f64>) -> Value {
    x.filter(|v| v.is_finite())
        .map_or(Value::Null, |v| json!((v * 1e4).round() / 1e4))
}

fn point_json(p: &CmpPoint) -> Value {
    json!([
        p.t_ns,
        opt(p.u_m),
        opt(p.delta_s),
        opt(p.dv_mps),
        opt(p.h_m),
        p.quality.code(),
        p.reason.code(),
        opt(p.sigma_t_s),
        opt(p.sigma_v_mps)
    ])
}

/// Thin to at most `max` points: keeps first/last, every quality change
/// and evenly spaced points; never interpolates. Returns (points, thinned).
pub fn thin(p: &[CmpPoint], max: usize) -> (Vec<CmpPoint>, bool) {
    if p.len() <= max {
        return (p.to_vec(), false);
    }
    (
        thin_idx(p.len(), |i| p[i].quality, max)
            .into_iter()
            .map(|i| p[i])
            .collect(),
        true,
    )
}

/// Display decimation for one frame block: first, last and the extremes of
/// the delta; never interpolated.
pub fn decimate_block(p: &[CmpPoint], k: usize) -> (Vec<CmpPoint>, bool) {
    if p.len() <= k {
        return (p.to_vec(), false);
    }
    let mut keep = vec![0, p.len() - 1];
    let inner = &p[1..p.len() - 1];
    let buckets = (k - 2) / 2;
    for b in 0..buckets {
        let lo = b * inner.len() / buckets;
        let hi = (b + 1) * inner.len() / buckets;
        if lo >= hi {
            continue;
        }
        let key = |q: &CmpPoint| q.delta_s.unwrap_or(f64::NAN);
        let (mut mn, mut mx) = (lo, lo);
        for i in lo..hi {
            if key(&inner[i]) < key(&inner[mn]) || key(&inner[mn]).is_nan() {
                mn = i;
            }
            if key(&inner[i]) > key(&inner[mx]) || key(&inner[mx]).is_nan() {
                mx = i;
            }
        }
        keep.push(mn + 1);
        keep.push(mx + 1);
    }
    keep.sort_unstable();
    keep.dedup();
    (keep.into_iter().map(|i| p[i]).collect(), true)
}

impl CmpState {
    pub fn status(&self) -> &str {
        if self.pending.is_some() {
            return "preparing";
        }
        self.prepared
            .as_ref()
            .map_or("inactive", |p| p.status.as_str())
    }

    /// Whether a rebuild is outstanding.
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn active(&self) -> bool {
        self.engine.is_some()
    }

    /// Current-run history of a selection slot (tests, diagnostics).
    pub fn history(&self, slot: usize) -> Vec<CmpPoint> {
        self.hist
            .get(slot)
            .map(|h| h.iter().map(|x| x.to_cmp()).collect())
            .unwrap_or_default()
    }

    /// `comparison_state` message.
    pub fn state_text(&self, session_id: Option<&str>) -> Text {
        let p = self.prepared.as_deref();
        let v = json!({
            "type": "comparison_state",
            "epoch": self.epoch,
            "generation": self.generation,
            "status": self.status(),
            "session_id": session_id,
            "reasons": p.map(|p| p.reasons.clone()).unwrap_or_default(),
            "slots": p.map(|p| p.slots.iter().enumerate().map(|(k, s)| s.state(k)).collect::<Vec<_>>()).unwrap_or_default(),
            "run": self.run,
            "method": "anchored curvature (estimated; not a verified position)",
            "horizon_m": Params::default().horizon_m,
            "rules": rule_versions(),
            "point_fields": ["t_ns", "u_m", "delta_s", "dv_mps", "h_m", "quality", "reason", "sigma_t_s", "sigma_v_mps"],
        });
        Arc::from(v.to_string().as_str())
    }

    /// One `comparison_snapshot` per active slot (current run history).
    pub fn snapshot_texts(&self) -> Vec<Text> {
        let Some(p) = &self.prepared else {
            return Vec::new();
        };
        if self.pending.is_some() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (k, s) in p.slots.iter().enumerate() {
            if s.lap.is_none() {
                continue;
            }
            let empty = VecDeque::new();
            let h = self.hist.get(k).unwrap_or(&empty);
            let idx = thin_idx(h.len(), |i| h[i].q, MAX_SNAPSHOT_POINTS);
            let thinned = idx.len() < h.len();
            let pts: Vec<CmpPoint> = idx.into_iter().map(|i| h[i].to_cmp()).collect();
            let v = json!({
                "type": "comparison_snapshot",
                "epoch": self.epoch,
                "generation": self.generation,
                "slot": k,
                "reference_id": s.id,
                "version": s.version,
                "run": self.run,
                "revision": self.revision.get(k).copied().unwrap_or(0),
                "decimated": thinned,
                "points": pts.iter().map(point_json).collect::<Vec<_>>(),
            });
            out.push(Arc::from(v.to_string().as_str()));
        }
        out
    }

    /// Install new inputs (selection or session change): next generation.
    /// Returns the rebuild to run off the lock (`None`: nothing to build).
    pub fn install(
        &mut self,
        p: Arc<Prepared>,
        epoch: u32,
        position_ns: i64,
    ) -> Option<RebuildJob> {
        self.generation = self.generation.wrapping_add(1);
        self.prepared = Some(p);
        self.begin(epoch, position_ns)
    }

    /// Start a rebuild for `epoch` at `position_ns`: the state is cleared
    /// and marked pending; the returned job runs on the comparison worker.
    pub fn begin(&mut self, epoch: u32, position_ns: i64) -> Option<RebuildJob> {
        self.epoch = epoch;
        self.engine = None;
        self.map.clear();
        self.run = None;
        for h in &mut self.hist {
            h.clear();
        }
        let n = self.prepared.as_ref().map_or(0, |p| p.slots.len());
        self.revision = vec![0; n];
        self.corr_seq = vec![0; n];
        self.acc = [vec![Vec::new(); n], vec![Vec::new(); n]];
        self.processed_to = position_ns;
        self.pending = None;
        let p = self.prepared.clone()?;
        if p.status != "active" || p.speed.is_none() {
            return None;
        }
        self.pending = Some(Pending {
            want_to: position_ns,
            finished: false,
        });
        Some(RebuildJob {
            prepared: p,
            generation: self.generation,
            epoch,
            position_ns,
            hist: std::mem::take(&mut self.hist),
        })
    }

    /// Publish a finished rebuild if it is still for the current
    /// generation and epoch, then absorb what the replay delivered while it
    /// ran. Returns `false` (and drops it) when it is obsolete.
    pub fn complete(&mut self, mut b: CmpState) -> bool {
        let Some(pend) = self.pending else {
            return false;
        };
        if b.generation != self.generation || b.epoch != self.epoch {
            return false;
        }
        self.engine = b.engine.take();
        self.map = std::mem::take(&mut b.map);
        self.hist = std::mem::take(&mut b.hist);
        self.revision = std::mem::take(&mut b.revision);
        self.corr_seq = std::mem::take(&mut b.corr_seq);
        self.acc = std::mem::take(&mut b.acc);
        self.run = b.run;
        self.processed_to = b.processed_to;
        self.pending = None;
        self.stats.rebuilds += 1;
        self.stats.rebuild_us_last = b.stats.rebuild_us_last;
        self.stats.rebuild_us_max = self.stats.rebuild_us_max.max(b.stats.rebuild_us_last);
        // catch-up: samples that arrived during the rebuild go into the
        // history only (state and snapshots follow, then live frames)
        let t = std::time::Instant::now();
        if pend.want_to > self.processed_to
            && let (Some(p), true) = (self.prepared.clone(), self.engine.is_some())
            && let Some(speed) = p.speed.as_ref()
        {
            let st = Streams {
                speed,
                yaw: p.yaw.as_ref(),
                gear: p.gear.as_ref(),
                fuel: p.fuel.as_ref(),
            };
            let mut ev = Vec::new();
            if let Some(c) = self.engine.as_mut() {
                drive(c, st, self.processed_to + 1, pend.want_to, &mut ev);
            }
            for e in ev {
                self.absorb(e);
            }
            self.processed_to = pend.want_to;
        }
        if pend.finished
            && let Some(c) = self.engine.as_mut()
        {
            let mut ev = Vec::new();
            c.finish(false, &mut ev);
            for e in ev {
                self.absorb(e);
            }
        }
        let us = t.elapsed().as_micros() as u64;
        self.stats.catchup_us_max = self.stats.catchup_us_max.max(us);
        true
    }

    /// Rebuild at `position_ns` synchronously (tests and offline tools).
    pub fn rebuild(&mut self, epoch: u32, position_ns: i64) {
        let _ = self.rebuild_with(epoch, position_ns, &|| false);
    }

    /// Bounded prefix replay at `position_ns`; `false` when cancelled.
    fn rebuild_with(&mut self, epoch: u32, position_ns: i64, cancelled: &dyn Fn() -> bool) -> bool {
        let t = std::time::Instant::now();
        self.pending = None;
        self.epoch = epoch;
        self.engine = None;
        self.map.clear();
        self.run = None;
        let n = self.prepared.as_ref().map_or(0, |p| p.slots.len());
        // reuse the history buffers (keeps their capacity: no repeated
        // large reallocations on every seek)
        if self.hist.len() == n {
            for h in &mut self.hist {
                h.clear();
            }
        } else {
            self.hist = vec![VecDeque::new(); n];
        }
        self.revision = vec![0; n];
        self.corr_seq = vec![0; n];
        self.acc = [vec![Vec::new(); n], vec![Vec::new(); n]];
        self.processed_to = position_ns;
        let Some(p) = self.prepared.clone() else {
            return true;
        };
        if p.status != "active" {
            return true;
        }
        let Some(speed) = p.speed.as_ref() else {
            return true;
        };
        let refs: Vec<Arc<ReferenceLap>> = p.slots.iter().filter_map(|s| s.lap.clone()).collect();
        self.map = p
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.lap.is_some())
            .map(|(k, _)| k)
            .collect();
        // last comparable start at or before the position, within the
        // prefix bound; otherwise only later boundaries
        let start = p
            .boundaries
            .iter()
            .rev()
            .find(|&&b| b <= position_ns)
            .copied();
        let (bounds, from) = match start {
            Some(b) if position_ns - b <= MAX_PREFIX_NS => (
                p.boundaries
                    .iter()
                    .copied()
                    .filter(|&x| x >= b)
                    .collect::<Vec<_>>(),
                (b - 1_000_000_000).max(0),
            ),
            _ => (
                p.boundaries
                    .iter()
                    .copied()
                    .filter(|&x| x > position_ns)
                    .collect(),
                position_ns,
            ),
        };
        let mut c = Comparator::new(Params::default(), refs, bounds, None);
        let st = Streams {
            speed,
            yaw: p.yaw.as_ref(),
            gear: p.gear.as_ref(),
            fuel: p.fuel.as_ref(),
        };
        // Stream the prefix in short chunks of source time straight into the
        // bounded history: collecting every emitted point and correction of
        // a long prefix first allocated hundreds of MB transiently (30-min
        // soak). Chunked driving gives the same events as one call.
        let mut ev = Vec::new();
        let mut a = from;
        while a <= position_ns {
            if cancelled() {
                return false;
            }
            let b = a.saturating_add(PREFIX_CHUNK_NS - 1).min(position_ns);
            drive(&mut c, st, a, b, &mut ev);
            for e in ev.drain(..) {
                self.absorb(e);
            }
            a = b.saturating_add(1);
        }
        self.engine = Some(c);
        let us = t.elapsed().as_micros() as u64;
        self.stats.rebuilds += 1;
        self.stats.rebuild_us_last = us;
        self.stats.rebuild_us_max = self.stats.rebuild_us_max.max(us);
        true
    }

    /// Apply one event of the prefix replay to the history only (no
    /// messages, no frames): the history is that of the run in progress.
    fn absorb(&mut self, e: Emit) {
        match e {
            Emit::RunStart { run, .. } => {
                self.run = Some(run);
                for h in &mut self.hist {
                    h.clear();
                }
                self.revision.iter_mut().for_each(|r| *r = 0);
            }
            Emit::RunEnd { .. } => {
                self.run = None;
                for h in &mut self.hist {
                    h.clear();
                }
                self.revision.iter_mut().for_each(|r| *r = 0);
            }
            Emit::Point { slot, point, .. } => {
                let h = &mut self.hist[self.map[slot]];
                match h.back_mut() {
                    Some(l) if l.t_ns == point.t_ns => *l = HPoint::of(&point),
                    _ => {
                        h.push_back(HPoint::of(&point));
                        if h.len() > MAX_HISTORY {
                            h.pop_front();
                        }
                    }
                }
            }
            Emit::Correction { correction, .. } => {
                let s = self.map[correction.slot];
                if correction.revision <= self.revision[s] {
                    return;
                }
                self.revision[s] = correction.revision;
                let h = &mut self.hist[s];
                for q in &correction.points {
                    let k = h.partition_point(|x| x.t_ns < q.t_ns);
                    if k < h.len() && h[k].t_ns == q.t_ns {
                        h[k] = HPoint::of(q);
                    }
                }
            }
            Emit::Match { .. } => {}
        }
    }

    /// Consume stored samples up to `t_to` (inclusive). Returns reliable
    /// messages (corrections, run events) in order.
    pub fn advance(&mut self, t_to: i64) -> Vec<Text> {
        let mut out = Vec::new();
        if let Some(p) = self.pending.as_mut() {
            p.want_to = p.want_to.max(t_to);
            return out;
        }
        if t_to <= self.processed_to {
            return out;
        }
        let Some(p) = self.prepared.clone() else {
            return out;
        };
        let (Some(c), Some(speed)) = (self.engine.as_mut(), p.speed.as_ref()) else {
            self.processed_to = t_to;
            return out;
        };
        let t = std::time::Instant::now();
        let mut ev = Vec::new();
        let st = Streams {
            speed,
            yaw: p.yaw.as_ref(),
            gear: p.gear.as_ref(),
            fuel: p.fuel.as_ref(),
        };
        drive(c, st, self.processed_to + 1, t_to, &mut ev);
        self.processed_to = t_to;
        for e in ev {
            self.route(e, &p, &mut out);
        }
        self.stats.advances += 1;
        self.stats.advance_us_total += t.elapsed().as_micros() as u64;
        out
    }

    /// End of the source: close the run in progress.
    pub fn finish(&mut self) -> Vec<Text> {
        let mut out = Vec::new();
        if let Some(p) = self.pending.as_mut() {
            p.finished = true;
            return out;
        }
        let Some(p) = self.prepared.clone() else {
            return out;
        };
        let Some(c) = self.engine.as_mut() else {
            return out;
        };
        let mut ev = Vec::new();
        c.finish(false, &mut ev);
        for e in ev {
            self.route(e, &p, &mut out);
        }
        out
    }

    fn route(&mut self, e: Emit, p: &Prepared, out: &mut Vec<Text>) {
        match e {
            Emit::RunStart { t_ns, run } => {
                self.run = Some(run);
                for h in &mut self.hist {
                    h.clear();
                }
                self.revision.iter_mut().for_each(|r| *r = 0);
                self.stats.runs += 1;
                let v = json!({"type": "comparison_run", "epoch": self.epoch, "generation": self.generation, "run": run, "event": "start", "t_ns": t_ns});
                out.push(Arc::from(v.to_string().as_str()));
            }
            Emit::Point { slot, point, .. } => {
                let s = self.map[slot];
                for r in 0..2 {
                    self.acc[r][s].push(point);
                }
                let h = &mut self.hist[s];
                match h.back_mut() {
                    Some(l) if l.t_ns == point.t_ns => *l = HPoint::of(&point),
                    _ => {
                        h.push_back(HPoint::of(&point));
                        if h.len() > MAX_HISTORY {
                            h.pop_front();
                        }
                    }
                }
            }
            Emit::Correction { run, correction } => {
                let s = self.map[correction.slot];
                if correction.revision <= self.revision[s] {
                    return;
                }
                self.revision[s] = correction.revision;
                self.corr_seq[s] += 1;
                let h = &mut self.hist[s];
                for q in &correction.points {
                    let k = h.partition_point(|x| x.t_ns < q.t_ns);
                    if k < h.len() && h[k].t_ns == q.t_ns {
                        h[k] = HPoint::of(q);
                    }
                }
                self.stats.corrections += 1;
                self.stats.correction_points_max = self
                    .stats
                    .correction_points_max
                    .max(correction.points.len() as u64);
                let (pts, thinned) = thin(&correction.points, MAX_CORRECTION_POINTS);
                let v = json!({
                    "type": "comparison_correction",
                    "epoch": self.epoch,
                    "generation": self.generation,
                    "slot": s,
                    "reference_id": p.slots[s].id,
                    "run": run,
                    "revision": correction.revision,
                    "seq": self.corr_seq[s],
                    "t_from_ns": correction.t_from_ns,
                    "t_to_ns": correction.t_to_ns,
                    "truncated": correction.truncated,
                    "decimated": thinned,
                    "points": pts.iter().map(point_json).collect::<Vec<_>>(),
                });
                out.push(Arc::from(v.to_string().as_str()));
            }
            Emit::RunEnd {
                t_ns,
                run,
                reason,
                end_pair,
                ..
            } => {
                let finals: Vec<Value> = self
                    .hist
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| p.slots[*k].lap.is_some())
                    .map(|(k, h)| {
                        let l = h.back().map(|x| x.to_cmp());
                        json!({
                            "slot": k,
                            "delta_s": l.and_then(|q| q.delta_s.filter(|_| end_pair && q.quality == Quality::Anchored)).map(|d| (d * 1e4).round() / 1e4),
                            "sigma_t_s": l.and_then(|q| q.sigma_t_s),
                            "quality": l.map(|q| q.quality.key()),
                        })
                    })
                    .collect();
                let v = json!({"type": "comparison_run", "epoch": self.epoch, "generation": self.generation, "run": run, "event": "end", "t_ns": t_ns, "reason": reason.text(), "end_pair": end_pair, "final": finals});
                out.push(Arc::from(v.to_string().as_str()));
            }
            Emit::Match { .. } => {}
        }
    }

    /// Display frame for rate index `r` (or `None` when nothing is new).
    pub fn flush(&mut self, r: usize, position_ns: i64) -> Option<CmpFrame> {
        let p = self.prepared.clone()?;
        self.engine.as_ref()?;
        let mut blocks = Vec::new();
        for (s, acc) in self.acc[r].iter_mut().enumerate() {
            if acc.is_empty() {
                continue;
            }
            let pts = std::mem::take(acc);
            let (pts, dec) = decimate_block(&pts, K_CMP);
            blocks.push(CmpBlock {
                slot: s as u8,
                decimated: dec,
                revision: self.revision[s],
                tag: p.slots[s].tag,
                points: pts,
            });
        }
        if blocks.is_empty() {
            return None;
        }
        self.seq[r] += 1;
        self.stats.frames += 1;
        Some(CmpFrame {
            epoch: self.epoch,
            generation: self.generation,
            seq: self.seq[r],
            position_ns,
            blocks,
        })
    }
}

// ------------------------------------------------------------------ wire

pub const CMP_VERSION: u8 = 2;
pub const MSG_COMPARISON: u8 = 2;
pub const CMP_HEADER_LEN: usize = 36;
pub const CMP_BLOCK_LEN: usize = 12;
pub const CMP_POINT_LEN: usize = 26;
pub const CMP_FLAG_DECIMATED: u16 = 1;
pub const CMP_BLOCK_DECIMATED: u8 = 1;

fn f32_or_nan(x: Option<f64>) -> f32 {
    x.filter(|v| v.is_finite()).map_or(f32::NAN, |v| v as f32)
}

/// Encode a comparison frame (message type 2).
pub fn encode_cmp(f: &CmpFrame, out: &mut Vec<u8>) -> usize {
    out.clear();
    out.resize(CMP_HEADER_LEN, 0);
    let mut any = false;
    let nb = f.blocks.len().min(MAX_SLOTS);
    for b in &f.blocks[..nb] {
        let n = b.points.len().min(K_CMP);
        out.push(b.slot);
        out.push(if b.decimated { CMP_BLOCK_DECIMATED } else { 0 });
        out.extend_from_slice(&(n as u16).to_le_bytes());
        out.extend_from_slice(&b.revision.to_le_bytes());
        out.extend_from_slice(&b.tag.to_le_bytes());
        for p in &b.points[..n] {
            out.extend_from_slice(&p.t_ns.to_le_bytes());
            for x in [p.u_m, p.delta_s, p.dv_mps, p.h_m] {
                out.extend_from_slice(&f32_or_nan(x).to_bits().to_le_bytes());
            }
            out.push(p.quality.code());
            out.push(p.reason.code());
        }
        any |= b.decimated;
    }
    let len = out.len();
    out[0] = CMP_VERSION;
    out[1] = MSG_COMPARISON;
    out[2..4].copy_from_slice(&(if any { CMP_FLAG_DECIMATED } else { 0 }).to_le_bytes());
    out[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    out[8..12].copy_from_slice(&f.epoch.to_le_bytes());
    out[12..16].copy_from_slice(&f.generation.to_le_bytes());
    out[16..24].copy_from_slice(&f.seq.to_le_bytes());
    out[24..32].copy_from_slice(&f.position_ns.to_le_bytes());
    out[32..34].copy_from_slice(&(nb as u16).to_le_bytes());
    len
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedPoint {
    pub t_ns: i64,
    pub u: f32,
    pub delta: f32,
    pub speed_delta: f32,
    pub h: f32,
    pub quality: u8,
    pub reason: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedCmp {
    pub flags: u16,
    pub epoch: u32,
    pub generation: u32,
    pub seq: u64,
    pub position_ns: i64,
    pub blocks: Vec<(u8, u8, u32, u32, Vec<DecodedPoint>)>,
}

/// Validating decoder (tests and vectors; mirrors the dashboard decoder).
pub fn decode_cmp(b: &[u8]) -> Result<DecodedCmp, &'static str> {
    if b.len() < CMP_HEADER_LEN {
        return Err("short");
    }
    if b.len() > crate::protocol::MAX_MESSAGE {
        return Err("too_large");
    }
    if b[0] != CMP_VERSION || b[1] != MSG_COMPARISON {
        return Err("version_or_type");
    }
    let rd16 = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let rd32 = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4"));
    let rd64 = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8"));
    let flags = rd16(2);
    if flags & !CMP_FLAG_DECIMATED != 0 || rd16(34) != 0 {
        return Err("flags");
    }
    if rd32(4) as usize != b.len() {
        return Err("length");
    }
    let nb = rd16(32) as usize;
    if nb > MAX_SLOTS {
        return Err("blocks");
    }
    let mut o = CMP_HEADER_LEN;
    let mut blocks = Vec::with_capacity(nb);
    let mut seen = [false; MAX_SLOTS];
    for _ in 0..nb {
        if b.len() - o < CMP_BLOCK_LEN {
            return Err("overrun");
        }
        let slot = b[o];
        let bflags = b[o + 1];
        let n = rd16(o + 2) as usize;
        let rev = rd32(o + 4);
        let tag = rd32(o + 8);
        if slot as usize >= MAX_SLOTS || seen[slot as usize] {
            return Err("slot");
        }
        seen[slot as usize] = true;
        if bflags & !CMP_BLOCK_DECIMATED != 0 {
            return Err("flags");
        }
        if n == 0 || n > K_CMP {
            return Err("count");
        }
        o += CMP_BLOCK_LEN;
        if b.len() - o < n * CMP_POINT_LEN {
            return Err("overrun");
        }
        let mut pts = Vec::with_capacity(n);
        let mut prev = i64::MIN;
        for _ in 0..n {
            let t_ns = rd64(o) as i64;
            if t_ns < prev {
                return Err("time_order");
            }
            prev = t_ns;
            let f = |k: usize| f32::from_bits(rd32(o + 8 + 4 * k));
            let (q, r) = (b[o + 24], b[o + 25]);
            if q > 5 || r > 11 {
                return Err("enum");
            }
            let (u, d, dv, h) = (f(0), f(1), f(2), f(3));
            if [u, d, dv, h].iter().any(|x| x.is_infinite()) {
                return Err("non_finite");
            }
            pts.push(DecodedPoint {
                t_ns,
                u,
                delta: d,
                speed_delta: dv,
                h,
                quality: q,
                reason: r,
            });
            o += CMP_POINT_LEN;
        }
        blocks.push((slot, bflags, rev, tag, pts));
    }
    if o != b.len() {
        return Err("trailing");
    }
    Ok(DecodedCmp {
        flags,
        epoch: rd32(8),
        generation: rd32(12),
        seq: rd64(16),
        position_ns: rd64(24) as i64,
        blocks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use telemetry_analysis::Reason;

    fn pt(t: i64, d: f64) -> CmpPoint {
        CmpPoint {
            t_ns: t,
            d_m: t as f64,
            u_m: Some(t as f64),
            quality: Quality::Anchored,
            reason: Reason::None,
            h_m: Some(3.0),
            delta_s: Some(d),
            sigma_t_s: Some(0.1),
            dv_mps: None,
            sigma_v_mps: None,
        }
    }

    #[test]
    fn frame_roundtrip_and_validation() {
        let f = CmpFrame {
            epoch: 7,
            generation: 3,
            seq: 11,
            position_ns: 99,
            blocks: vec![CmpBlock {
                slot: 1,
                decimated: true,
                revision: 4,
                tag: 0xdeadbeef,
                points: vec![pt(1, 0.5), pt(2, -0.25)],
            }],
        };
        let mut buf = Vec::new();
        let n = encode_cmp(&f, &mut buf);
        assert_eq!(n, CMP_HEADER_LEN + CMP_BLOCK_LEN + 2 * CMP_POINT_LEN);
        let d = decode_cmp(&buf).unwrap();
        assert_eq!(
            (d.epoch, d.generation, d.seq, d.position_ns),
            (7, 3, 11, 99)
        );
        assert_eq!(d.blocks[0].0, 1);
        assert_eq!(d.blocks[0].4[1].delta, -0.25);
        assert!(d.blocks[0].4[0].speed_delta.is_nan(), "None encodes NaN");
        let mut bad = buf.clone();
        bad[36] = 9; // slot out of range
        assert_eq!(decode_cmp(&bad), Err("slot"));
        let mut bad = buf.clone();
        bad[4] = 0;
        assert_eq!(decode_cmp(&bad), Err("length"));
        assert_eq!(decode_cmp(&buf[..20]), Err("short"));
    }

    #[test]
    fn decimation_keeps_ends_and_extremes() {
        let p: Vec<_> = (0..100)
            .map(|i| pt(i, if i == 40 { 9.0 } else { (i as f64).sin() }))
            .collect();
        let (d, dec) = decimate_block(&p, K_CMP);
        assert!(dec && d.len() <= K_CMP);
        assert_eq!(d.first().unwrap().t_ns, 0);
        assert_eq!(d.last().unwrap().t_ns, 99);
        assert!(d.iter().any(|q| q.t_ns == 40));
        let (t, thinned) = thin(&p, 10);
        assert!(thinned && t.len() <= 10 && t.last().unwrap().t_ns == 99);
    }
}
