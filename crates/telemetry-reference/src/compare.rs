//! Offline comparison and the comparison report (`simtel-comparison-1`).
//!
//! Offline results are the fold of the same causal engine the replay uses
//! (ADR-0006 §3), finalized at the interval end. Offline-only fallbacks
//! (`normalized`, `distance-only`) fill spans the causal output left
//! unavailable beyond the horizon; they are labelled and never directional.
//!
//! The report separates the deterministic `payload` (same inputs and
//! config give the same bytes) from `export` metadata (wall clock, tool
//! version). It contains no file paths and no source file names.

use crate::data::SessionData;
use crate::intervals::{SessionIntervals, classify_sessions};
use crate::refs::{Compatibility, Identity, compatibility, load, validate};
use crate::{Library, Result, ServiceError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use telemetry_analysis::align::{
    CmpPoint, Comparator, Emit, MatchOutcome, Pair, PairKind, Params, Streams, drive, final_pairs,
    fold_run, run_at,
};
use telemetry_analysis::intervals::Interval;
use telemetry_analysis::metrics::{Analysis, CurrentInputs, Thresholds, analyse, delta_resolution};
use telemetry_analysis::reference::ReferenceLap;
use telemetry_analysis::roles::Role;
use telemetry_analysis::{Quality, Reason, rule_versions};
use telemetry_storage::v2::ReferenceRow;

pub const REPORT_FORMAT: &str = "simtel-comparison-1";
/// At most this many references per comparison (primary + 3 overlays).
pub const MAX_REFERENCES: usize = 4;

const CUR_ROLES: [Role; 6] = [
    Role::Speed,
    Role::YawRate,
    Role::Gear,
    Role::Fuel,
    Role::Brake,
    Role::Throttle,
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RefInfo {
    pub id: String,
    pub version: i64,
    pub kind: String,
    pub label: String,
    pub car: String,
    pub layout: String,
    pub session: String,
    pub interval_key: String,
    pub length_m: Option<f64>,
    pub duration_s: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// Elapsed-time delta at the interval end (full comparisons with an
    /// accepted end pair only; positive = current slower).
    pub final_delta_s: Option<f64>,
    /// Display resolution of `final_delta_s` from its time scale.
    pub final_delta_resolution_s: Option<f64>,
    pub final_quality: Option<Quality>,
    /// Share of the interval's points by quality key.
    pub coverage: BTreeMap<String, f64>,
    pub anchors_accepted: usize,
    pub anchors_rejected: usize,
    pub rejections: BTreeMap<String, usize>,
    pub corrections: usize,
    pub end_pair: bool,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlotReport {
    pub slot: usize,
    pub reference: RefInfo,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub compatibility: Compatibility,
    pub summary: Summary,
    pub pairs: Vec<Pair>,
    pub analysis: Analysis,
    /// Final points (CSV only; omitted from the JSON report).
    #[serde(skip)]
    pub points: Vec<CmpPoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurrentInfo {
    pub session: String,
    pub interval_key: String,
    pub class: String,
    pub reasons: Vec<String>,
    pub car: Option<String>,
    pub layout: Option<String>,
    pub layout_status: String,
    pub direction: Option<String>,
    pub timing: String,
    pub duration_s: f64,
    pub start_source: String,
    pub end_source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    pub format: String,
    pub comparison_type: String,
    pub rules: Vec<(String, String)>,
    pub thresholds: Thresholds,
    pub current: CurrentInfo,
    pub slots: Vec<SlotReport>,
    pub units: BTreeMap<String, String>,
    pub caveats: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportMeta {
    pub tool: String,
    pub exported_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub payload: Payload,
    pub export: ExportMeta,
}

fn caveats() -> Vec<String> {
    vec![
        "Estimated comparison: 'anchored' means matched curvature features, not a verified track position.".into(),
        "Timing is unverified: no independent timing source (MoTeC i2, in-game timing) was available.".into(),
        "Heuristic scales (h, sigma) are not confidence intervals or bounds on the true error.".into(),
        "No personal best, Bridge-to-Gantry time or official lap time is claimed.".into(),
        "Directional statements need an anchored estimate and a difference of at least twice the heuristic scale.".into(),
    ]
}

fn units() -> BTreeMap<String, String> {
    [
        ("t_s", "s since the current interval start"),
        ("d_m", "m, current odometer since the interval start"),
        ("u_m", "m, matched reference progress"),
        ("h_m", "m, heuristic positional scale"),
        (
            "delta_s",
            "s, current minus reference elapsed time (positive = current slower)",
        ),
        ("sigma_t_s", "s, heuristic time scale of the delta"),
        ("dv_mps", "m/s, current minus reference speed"),
        ("sigma_v_mps", "m/s, heuristic speed-delta scale"),
        (
            "diff_m",
            "m, event position difference (positive = current event later)",
        ),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect()
}

fn ref_info(row: &ReferenceRow, lap: Option<&ReferenceLap>) -> RefInfo {
    RefInfo {
        id: row.id.clone(),
        version: row.version,
        kind: row.kind.clone(),
        label: row.label.clone(),
        car: row.car.clone(),
        layout: row.layout.clone(),
        session: row.session_id.clone(),
        interval_key: row.interval_key.clone(),
        length_m: lap.map(|l| l.length_m),
        duration_s: lap.map(|l| l.duration_ns as f64 * 1e-9),
    }
}

/// Fill spans left unavailable beyond the horizon (offline only).
fn fallbacks(pts: &mut [CmpPoint], pairs: &[Pair], r: &ReferenceLap, t0: i64, end_crossing: bool) {
    let Some(last) = pairs.last() else { return };
    if last.kind == PairKind::End {
        return;
    }
    let l_cur = pts.iter().map(|p| p.d_m).fold(0.0, f64::max);
    for p in pts.iter_mut() {
        if !(p.quality == Quality::Unavailable && p.reason == Reason::Horizon) || p.d_m < last.cur_m
        {
            continue;
        }
        let since = p.d_m - last.cur_m;
        let (u, q, h) = if end_crossing && r.end_is_crossing && l_cur > last.cur_m {
            let f = (r.length_m - last.ref_m) / (l_cur - last.cur_m);
            (last.ref_m + since * f, Quality::Normalized, 6.0)
        } else {
            (
                last.ref_m + since,
                Quality::DistanceOnly,
                3.0 + 0.02 * since,
            )
        };
        if !(0.0..=r.length_m).contains(&u) {
            continue;
        }
        let Ok(tau) = r.time_at(u) else { continue };
        let tau0 = r.time_at(pairs[0].ref_m).unwrap_or(0.0);
        let v_ref = r.speed_at(u);
        p.u_m = Some(u);
        p.quality = q;
        p.reason = Reason::None;
        p.h_m = Some(h);
        p.delta_s = Some((p.t_ns - t0) as f64 * 1e-9 - (tau - tau0));
        p.sigma_t_s = v_ref.map(|v| h / v.max(5.0));
    }
}

fn summarize(pts: &[CmpPoint], ev: &[Emit], slot: usize, pairs: &[Pair], kind: &str) -> Summary {
    let mut s = Summary::default();
    let n = pts.len().max(1) as f64;
    for p in pts {
        *s.coverage.entry(p.quality.key().to_string()).or_insert(0.0) += 1.0 / n;
    }
    for e in ev {
        match e {
            Emit::Match {
                slot: k, outcome, ..
            } if *k == slot => {
                if matches!(outcome, MatchOutcome::Accepted { .. }) {
                    s.anchors_accepted += 1;
                } else if outcome.is_rejection() {
                    s.anchors_rejected += 1;
                    let name = serde_json::to_value(outcome)
                        .ok()
                        .and_then(|v| v.get("result").and_then(|x| x.as_str()).map(str::to_string))
                        .unwrap_or_default();
                    *s.rejections.entry(name).or_insert(0) += 1;
                }
            }
            Emit::Correction { correction, .. } if correction.slot == slot => s.corrections += 1,
            _ => {}
        }
    }
    s.end_pair = pairs.last().is_some_and(|p| p.kind == PairKind::End);
    if let Some(p) = pts.last() {
        s.final_quality = Some(p.quality);
        if kind == "full" && s.end_pair && p.quality == Quality::Anchored {
            s.final_delta_s = p.delta_s;
            s.final_delta_resolution_s = p.sigma_t_s.and_then(delta_resolution);
        }
    }
    if kind != "full" {
        s.notes
            .push("partial inspection: no whole-run delta".into());
    } else if !s.end_pair {
        s.notes
            .push("no accepted end pair: no interval delta".into());
    }
    s
}

/// Inputs of an offline comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub session: String,
    pub interval_key: String,
    pub references: Vec<String>,
    /// Partial inspection: the user-selected current start (ns) matching
    /// the reference start. Required for partial references.
    pub partial_start_ns: Option<i64>,
}

pub fn compare(lib: &mut Library, req: &Request) -> Result<Report> {
    if req.references.is_empty() || req.references.len() > MAX_REFERENCES {
        return Err(ServiceError::Refused(format!(
            "1 to {MAX_REFERENCES} references"
        )));
    }
    let si: SessionIntervals =
        classify_sessions(lib, std::slice::from_ref(&req.session))?.remove(0);
    let iv: Interval = si
        .intervals
        .iter()
        .find(|i| i.key == req.interval_key)
        .cloned()
        .ok_or_else(|| ServiceError::NotFound(format!("interval {}", req.interval_key)))?;
    let mut rows = Vec::new();
    for id in &req.references {
        rows.push(
            lib.store
                .reference(id)?
                .ok_or_else(|| ServiceError::NotFound(format!("reference {id}")))?,
        );
    }
    let kinds: Vec<&str> = rows.iter().map(|r| r.kind.as_str()).collect();
    let kind = if kinds.iter().all(|k| *k == "full") {
        "full"
    } else if kinds.iter().all(|k| *k == "partial-inspection") {
        "partial-inspection"
    } else {
        return Err(ServiceError::Refused(
            "full and partial-inspection references cannot be mixed".into(),
        ));
    };
    let t_start = if kind == "full" {
        iv.start.t_ns
    } else {
        let t = req.partial_start_ns.ok_or_else(|| {
            ServiceError::Refused("partial inspection needs a selected current start".into())
        })?;
        if !(iv.start.t_ns <= t && t < iv.end.t_ns) {
            return Err(ServiceError::Refused(
                "selected start lies outside the interval".into(),
            ));
        }
        t
    };
    let end_crossing = kind == "full" && iv.end.source.is_crossing();
    // load and validate references; unavailable ones keep their slot
    let mut laps: Vec<Option<Arc<ReferenceLap>>> = Vec::new();
    let mut slot_state = Vec::new();
    for row in &rows {
        let ident: Option<Identity> = serde_json::from_str(&row.identity_json).ok();
        let why = validate(lib, row)?;
        let comp = ident.as_ref().map_or_else(
            || Compatibility {
                compatible: false,
                refusals: vec!["identity unreadable".into()],
                notes: Vec::new(),
            },
            |i| compatibility(i, &si, &iv),
        );
        let usable = why.is_none() && comp.compatible;
        let lap = if usable { Some(load(lib, row)?) } else { None };
        let reason = why.or_else(|| (!comp.compatible).then(|| comp.refusals.join("; ")));
        laps.push(lap);
        slot_state.push((reason, comp));
    }
    let d = SessionData::load(&lib.store, &req.session, &CUR_ROLES, false)?;
    let speed = d.get(Role::Speed).ok_or_else(|| {
        ServiceError::Refused("current session has no usable SPEED channel".into())
    })?;
    let active: Vec<Arc<ReferenceLap>> = laps.iter().flatten().cloned().collect();
    let mut ev = Vec::new();
    let mut folded: Vec<Vec<CmpPoint>> = Vec::new();
    let mut run_pairs: Vec<Vec<Pair>> = Vec::new();
    if !active.is_empty() {
        let mut b = vec![t_start];
        if end_crossing {
            b.push(iv.end.t_ns);
        }
        let mut c = Comparator::new(
            Params::default(),
            active.clone(),
            b,
            (kind != "full").then_some(0.0),
        );
        let streams = Streams {
            speed,
            yaw: d.get(Role::YawRate),
            gear: d.get(Role::Gear),
            fuel: d.get(Role::Fuel),
        };
        // one second past the end so a boundary there is resolved
        drive(&mut c, streams, 0, iv.end.t_ns + 1_000_000_000, &mut ev);
        c.finish(end_crossing, &mut ev);
        // the interval's run only: a run starting at the end boundary must
        // not replace the interval's final point
        let run = run_at(&ev, t_start);
        if let Some(run) = run {
            folded = fold_run(&ev, active.len(), run)
                .into_iter()
                .map(|v| {
                    v.into_iter()
                        .filter(|p| p.t_ns > t_start && p.t_ns <= iv.end.t_ns)
                        .collect()
                })
                .collect();
            run_pairs = final_pairs(&ev)
                .into_iter()
                .find(|(r, _)| *r == run)
                .map(|(_, p)| p)
                .unwrap_or_default();
            ev.retain(|e| match e {
                Emit::Match { run: r, .. }
                | Emit::Correction { run: r, .. }
                | Emit::Point { run: r, .. } => *r == run,
                _ => true,
            });
        }
    }
    let cur_inp = CurrentInputs {
        speed,
        brake: d.get(Role::Brake),
        throttle: d.get(Role::Throttle),
        t0_ns: t_start,
    };
    let th = Thresholds::default();
    let mut slots = Vec::new();
    let mut k_active = 0;
    for (k, (row, lap)) in rows.iter().zip(&laps).enumerate() {
        let (reason, comp) = slot_state[k].clone();
        let Some(lap) = lap else {
            slots.push(SlotReport {
                slot: k,
                reference: ref_info(row, None),
                available: false,
                unavailable_reason: reason,
                compatibility: comp,
                summary: Summary::default(),
                pairs: Vec::new(),
                analysis: Analysis::default(),
                points: Vec::new(),
            });
            continue;
        };
        let mut pts = folded.get(k_active).cloned().unwrap_or_default();
        let pairs = run_pairs.get(k_active).cloned().unwrap_or_default();
        fallbacks(&mut pts, &pairs, lap, t_start, end_crossing);
        let analysis = analyse(lap, &cur_inp, &pts, &pairs, &th);
        let summary = summarize(&pts, &ev, k_active, &pairs, kind);
        slots.push(SlotReport {
            slot: k,
            reference: ref_info(row, Some(lap)),
            available: true,
            unavailable_reason: None,
            compatibility: comp,
            summary,
            pairs,
            analysis,
            points: pts,
        });
        k_active += 1;
    }
    let payload = Payload {
        format: REPORT_FORMAT.into(),
        comparison_type: kind.into(),
        rules: rule_versions()
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        thresholds: th,
        current: CurrentInfo {
            session: si.session.clone(),
            interval_key: iv.key.clone(),
            class: iv.class.label().into(),
            reasons: iv.reasons.clone(),
            car: si.car.clone(),
            layout: si.layout.resolved().map(str::to_string),
            layout_status: si.layout.status.clone(),
            direction: iv.direction.clone(),
            timing: iv.timing.clone(),
            duration_s: (iv.end.t_ns - t_start) as f64 * 1e-9,
            start_source: format!("{:?}", iv.start.source),
            end_source: format!("{:?}", iv.end.source),
        },
        slots,
        units: units(),
        caveats: caveats(),
    };
    Ok(Report {
        payload,
        export: ExportMeta {
            tool: format!("simtel {}", env!("CARGO_PKG_VERSION")),
            exported_at_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
        },
    })
}

fn num(x: Option<f64>) -> String {
    x.map_or_else(String::new, |v| format!("{v:.6}"))
}

/// CSV of the final points of every available slot.
pub fn traces_csv(r: &Report, t0_ns: i64) -> String {
    let mut s = String::from(
        "slot,reference,t_s,d_m,u_m,quality,reason,h_m,delta_s,sigma_t_s,dv_mps,sigma_v_mps\n",
    );
    for sl in &r.payload.slots {
        for p in &sl.points {
            s.push_str(&format!(
                "{},{},{:.6},{:.3},{},{},{},{},{},{},{},{}\n",
                sl.slot,
                sl.reference.id,
                (p.t_ns - t0_ns) as f64 * 1e-9,
                p.d_m,
                num(p.u_m),
                p.quality.key(),
                p.reason.text(),
                num(p.h_m),
                num(p.delta_s),
                num(p.sigma_t_s),
                num(p.dv_mps),
                num(p.sigma_v_mps)
            ));
        }
    }
    s
}

/// CSV of segments and events of every available slot.
pub fn events_csv(r: &Report) -> String {
    let mut s = String::from(
        "slot,reference,type,id,event,ref_m,cur_m,diff,diff_unit,scale,quality,directional,missing\n",
    );
    for sl in &r.payload.slots {
        for g in &sl.analysis.segments {
            s.push_str(&format!(
                "{},{},segment,{},,{:.3},,{},s,{},,{},{}\n",
                sl.slot,
                sl.reference.id,
                g.id,
                g.ref_from_m,
                num(g.diff_s),
                num(g.scale_s),
                g.directional,
                g.missing.clone().unwrap_or_default()
            ));
        }
        for e in &sl.analysis.events {
            s.push_str(&format!(
                "{},{},event,{},{},{},{},{},m,{},{},{},{}\n",
                sl.slot,
                sl.reference.id,
                e.window,
                e.event,
                num(e.ref_m),
                num(e.cur_m),
                num(e.diff_m),
                num(e.scale_m),
                e.quality.key(),
                e.directional,
                e.missing.clone().unwrap_or_default()
            ));
        }
    }
    s
}
