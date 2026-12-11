//! Interval boundaries, session facts and classification (`laps-1`).
//!
//! Port of `docs/research/LAP-BOUNDARIES.md` §3–§5. Two phases:
//!
//! 1. [`facts`] reads one session's native samples and records boundary
//!    candidates (LDX markers with raw value, inferred unit and resolution;
//!    recording edges with their speeds), resets, stops, reverse spans,
//!    odometer breaks and cumulative distance/heading at every candidate.
//!    Facts depend only on the session and the rule version, so they can
//!    be cached.
//! 2. [`intervals`] + [`classify`] turn facts into intervals using two
//!    layout-level inputs (limiter speed, median closed distance) that the
//!    caller computes over family representatives of the same layout.
//!
//! Nothing here verifies timing: `verified` is reserved for independent
//! evidence and is never produced.

use crate::odometer::{OdoParams, integrate};
use crate::series::Series;
use serde::{Deserialize, Serialize};

pub const FUEL_JUMP_L: f64 = 0.3;
pub const STOP_MPS: f64 = 0.5;
pub const STOP_MIN_NS: i64 = 1_000_000_000;
pub const CROSSING_TOL_MPS: f64 = 1.5;
pub const MOVING_MIN_MPS: f64 = 10.0;
pub const HEADING_TOL_TURNS: f64 = 0.05;
pub const DISTANCE_TOL_REL: f64 = 0.005;
/// Minimum closed candidates for the distance check.
pub const MIN_CLOSED_FOR_MEDIAN: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoundarySource {
    /// LDX marker (time unit inferred).
    Ldx,
    /// Recording start that looks like a crossing (inferred).
    FileStart,
    /// Recording end that looks like a crossing (inferred).
    FileEnd,
    /// Plain recording edge, no crossing evidence.
    Edge,
}

impl BoundarySource {
    pub fn is_crossing(self) -> bool {
        !matches!(self, BoundarySource::Edge)
    }
}

/// An LDX marker as stored with the session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub t_ns: i64,
    /// Raw `Time` value reconstructed from the stored boundary.
    pub raw_value: f64,
    /// Unit as inferred at import (e.g. `microseconds`), never verified.
    pub unit: String,
    /// Upper estimate of the quantization (trailing zeros of the value).
    pub resolution_ns: i64,
    pub speed_mps: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResetEvent {
    pub t_ns: i64,
    pub fuel_before: f64,
    pub fuel_after: f64,
    pub rpm_zero: bool,
    pub stopped_before: bool,
}

/// Per-session facts (cacheable; depend on the session and `laps-1`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionFacts {
    pub version: String,
    pub duration_ns: i64,
    pub speed_hz: Option<f64>,
    pub first_t_ns: Option<i64>,
    pub last_t_ns: Option<i64>,
    pub start_speed: Option<f64>,
    pub end_speed: Option<f64>,
    pub markers: Vec<Marker>,
    pub resets: Vec<ResetEvent>,
    pub stops: Vec<(i64, i64)>,
    pub reverse: Vec<(i64, i64)>,
    /// Odometer breaks (missing data > 1 s): distance across is unknown.
    pub breaks: Vec<i64>,
    /// Bridged gaps (≤ 1 s, estimated distance).
    pub bridged: Vec<(i64, i64)>,
    /// (t_ns, cumulative distance m, cumulative heading rad) at every
    /// boundary candidate time, in time order.
    pub cum: Vec<(i64, f64, Option<f64>)>,
    /// `LAP_BEACON` content: no timing evidence either way.
    pub lap_beacon: String,
    pub missing: Vec<String>,
}

/// Inputs to [`facts`].
#[derive(Clone, Copy, Debug)]
pub struct FactInputs<'a> {
    pub speed: &'a Series,
    pub yaw: Option<&'a Series>,
    pub fuel: Option<&'a Series>,
    pub rpm: Option<&'a Series>,
    pub gear: Option<&'a Series>,
    pub lap_beacon: Option<&'a Series>,
    pub duration_ns: i64,
    /// Marker times (ns) with the unit inferred at import and its ns factor.
    pub markers: &'a [(i64, String, f64)],
}

fn resolution_ns(raw: f64, ns_per_unit: f64) -> i64 {
    // largest power of ten (units) that divides the raw value
    let mut best = 1e-3;
    for p in (-3..=9).rev() {
        let q = 10f64.powi(p);
        let r = raw / q;
        if (r - r.round()).abs() <= 1e-6 * r.abs().max(1.0) {
            best = q;
            break;
        }
    }
    (best * ns_per_unit).round().max(1.0) as i64
}

fn heading_at(yaw: &Series) -> Vec<f64> {
    let mut psi = Vec::with_capacity(yaw.len());
    let mut acc = 0.0;
    for i in 0..yaw.len() {
        if i > 0 {
            let dt = (yaw.t_ns[i] - yaw.t_ns[i - 1]) as f64 * 1e-9;
            let (a, b) = (yaw.v[i - 1], yaw.v[i]);
            if yaw.ok[i] && yaw.ok[i - 1] && dt > 0.0 && dt <= 1.0 {
                acc += 0.5 * (a + b) * dt;
            }
        }
        psi.push(acc);
    }
    psi
}

fn interp_at(t: &[i64], y: &[f64], x: i64) -> Option<f64> {
    if t.is_empty() || x < t[0] || x > t[t.len() - 1] {
        return None;
    }
    let i = t.partition_point(|&v| v < x);
    if t[i] == x {
        return crate::finite(y[i]);
    }
    let f = (x - t[i - 1]) as f64 / (t[i] - t[i - 1]) as f64;
    crate::finite(y[i - 1] + f * (y[i] - y[i - 1]))
}

/// Compute per-session facts from native samples.
pub fn facts(inp: &FactInputs<'_>) -> SessionFacts {
    let sp = inp.speed;
    let mut f = SessionFacts {
        version: crate::LAPS_VERSION.into(),
        duration_ns: inp.duration_ns,
        ..SessionFacts::default()
    };
    if sp.is_empty() {
        f.missing.push("speed: no samples".into());
        return f;
    }
    f.first_t_ns = Some(sp.t_ns[0]);
    f.last_t_ns = Some(sp.t_ns[sp.len() - 1]);
    if sp.len() > 1 {
        let span = (sp.t_ns[sp.len() - 1] - sp.t_ns[0]) as f64 * 1e-9;
        f.speed_hz = (span > 0.0).then(|| (sp.len() - 1) as f64 / span);
    }
    f.start_speed = sp.ok[0].then_some(sp.v[0]);
    f.end_speed = sp.ok[sp.len() - 1].then_some(sp.v[sp.len() - 1]);
    let (d, spans, breaks) = integrate(&sp.t_ns, &sp.v, &sp.ok, OdoParams::default());
    f.bridged = spans.iter().map(|s| (s.t_from_ns, s.t_to_ns)).collect();
    f.breaks = breaks.iter().map(|b| b.0).collect();
    // forward-fill rejected samples for cumulative lookups
    let mut dd = d.clone();
    let mut last = 0.0;
    for x in &mut dd {
        if x.is_finite() {
            last = *x;
        } else {
            *x = last;
        }
    }
    for (t_ns, unit, k) in inp.markers {
        let raw = *t_ns as f64 / *k;
        f.markers.push(Marker {
            t_ns: *t_ns,
            raw_value: raw,
            unit: unit.clone(),
            resolution_ns: resolution_ns(raw, *k),
            speed_mps: sp.at(*t_ns, 100_000_000),
        });
    }
    // resets
    if let Some(fu) = inp.fuel {
        let mut prev: Option<usize> = None;
        for i in 0..fu.len() {
            if !fu.ok[i] {
                continue;
            }
            if let Some(j) = prev
                && fu.v[i] - fu.v[j] > FUEL_JUMP_L
            {
                let t = fu.t_ns[i];
                let rpm_zero = inp.rpm.is_some_and(|r| {
                    let (a, b) = r.range(t - 1_000_000_000, t + 1_000_000_000);
                    (a..b).any(|k| r.ok[k] && r.v[k] <= 1.0)
                });
                let (a, b) = sp.range(t - 3_000_000_000, t - 300_000_000);
                let stopped = b > a && (a..b).all(|k| !sp.ok[k] || sp.v[k] < STOP_MPS);
                f.resets.push(ResetEvent {
                    t_ns: t,
                    fuel_before: fu.v[j],
                    fuel_after: fu.v[i],
                    rpm_zero,
                    stopped_before: stopped,
                });
            }
            prev = Some(i);
        }
    } else {
        f.missing.push("fuel: reset detection not possible".into());
    }
    // stops
    let mut i = 0;
    while i < sp.len() {
        if sp.ok[i] && sp.v[i] < STOP_MPS {
            let a = i;
            while i < sp.len() && sp.ok[i] && sp.v[i] < STOP_MPS {
                i += 1;
            }
            let (ta, tb) = (sp.t_ns[a], sp.t_ns[i.min(sp.len() - 1)]);
            if tb - ta >= STOP_MIN_NS {
                f.stops.push((ta, tb));
            }
        } else {
            i += 1;
        }
    }
    if let Some(g) = inp.gear {
        let mut i = 0;
        while i < g.len() {
            if g.ok[i] && g.v[i] == -1.0 {
                let a = i;
                while i < g.len() && g.ok[i] && g.v[i] == -1.0 {
                    i += 1;
                }
                f.reverse.push((g.t_ns[a], g.t_ns[i.min(g.len() - 1)]));
            } else {
                i += 1;
            }
        }
    }
    f.lap_beacon = match inp.lap_beacon {
        None => "absent".into(),
        Some(b) if (0..b.len()).all(|i| !b.ok[i] || b.v[i] == 0.0) => {
            "all zero (no timing evidence)".into()
        }
        Some(_) => "non-zero values (semantics unknown; not used)".into(),
    };
    let psi = inp.yaw.map(heading_at);
    if inp.yaw.is_none() {
        f.missing
            .push("yaw rate: heading check not possible".into());
    }
    let mut times: Vec<i64> = f.markers.iter().map(|m| m.t_ns).collect();
    times.push(sp.t_ns[0]);
    times.push(sp.t_ns[sp.len() - 1]);
    times.sort_unstable();
    times.dedup();
    for t in times {
        let dist = interp_at(&sp.t_ns, &dd, t).unwrap_or(f64::NAN);
        let h = match (inp.yaw, &psi) {
            (Some(y), Some(p)) if !y.is_empty() => {
                interp_at(&y.t_ns, p, t.clamp(y.t_ns[0], y.t_ns[y.len() - 1]))
            }
            _ => None,
        };
        f.cum.push((t, dist, h));
    }
    f
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalClass {
    Verified,
    Consistent,
    Inconsistent,
    Interrupted,
    Partial,
}

impl IntervalClass {
    pub fn label(self) -> &'static str {
        match self {
            IntervalClass::Verified => "verified",
            IntervalClass::Consistent => "consistent (unverified)",
            IntervalClass::Inconsistent => "inconsistent",
            IntervalClass::Interrupted => "interrupted",
            IntervalClass::Partial => "partial",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    pub t_ns: i64,
    pub source: BoundarySource,
    pub raw_value: Option<f64>,
    pub unit: Option<String>,
    pub resolution_ns: i64,
    pub speed_mps: Option<f64>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interval {
    pub index: u32,
    /// Stable key within the session: `<index>:<t0_ns>:<t1_ns>`.
    pub key: String,
    pub start: Boundary,
    pub end: Boundary,
    pub class: IntervalClass,
    pub reasons: Vec<String>,
    pub duration_ns: i64,
    /// Integrated SPEED between the boundaries (`None` across a break).
    pub distance_m: Option<f64>,
    pub turns: Option<f64>,
    pub resets: u32,
    pub stops: u32,
    pub stopped_ns: i64,
    pub reverse: bool,
    pub breaks: u32,
    pub bridged: u32,
    /// Always `unverified` for this corpus (no independent timing).
    pub timing: String,
    /// `clockwise`/`counter-clockwise` from the heading sign (inferred).
    pub direction: Option<String>,
    /// Distance check: `pass`, `fail`, `not-evaluable (<why>)`.
    pub distance_check: String,
}

impl Interval {
    pub fn is_closed_candidate(&self) -> bool {
        self.start.source.is_crossing()
            && self.end.source.is_crossing()
            && self.resets == 0
            && self.breaks == 0
            && !self.reverse
            && self
                .turns
                .is_some_and(|t| (t.abs() - 1.0).abs() <= HEADING_TOL_TURNS)
    }
}

/// Layout-level inputs of the classification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LayoutStats {
    /// Median SPEED at LDX markers of the layout (m/s).
    pub limiter_mps: Option<f64>,
    pub limiter_n: usize,
    /// Median distance of closed candidates (m).
    pub median_m: Option<f64>,
    pub closed_n: usize,
}

pub fn median(xs: &mut [f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(f64::total_cmp);
    let n = xs.len();
    Some(if n % 2 == 1 {
        xs[n / 2]
    } else {
        0.5 * (xs[n / 2 - 1] + xs[n / 2])
    })
}

fn cum_at(f: &SessionFacts, t: i64) -> (Option<f64>, Option<f64>) {
    f.cum
        .iter()
        .find(|c| c.0 == t)
        .map_or((None, None), |c| (crate::finite(c.1), c.2))
}

/// Boundaries and unclassified intervals (class `Partial` placeholder).
pub fn intervals(f: &SessionFacts, limiter_mps: Option<f64>) -> Vec<Interval> {
    let (Some(first), Some(last)) = (f.first_t_ns, f.last_t_ns) else {
        return Vec::new();
    };
    let rate = f.speed_hz.unwrap_or(60.0);
    let step_ns = (1e9 / rate).round() as i64;
    let mut cross: Vec<Boundary> = f
        .markers
        .iter()
        .filter(|m| m.t_ns >= first && m.t_ns <= last)
        .map(|m| Boundary {
            t_ns: m.t_ns,
            source: BoundarySource::Ldx,
            raw_value: Some(m.raw_value),
            unit: Some(format!("{} (inferred)", m.unit)),
            resolution_ns: m.resolution_ns,
            speed_mps: m.speed_mps,
            note: None,
        })
        .collect();
    if let (Some(lim), Some(v0)) = (limiter_mps, f.start_speed)
        && v0 > MOVING_MIN_MPS
        && (v0 - lim).abs() < CROSSING_TOL_MPS
    {
        cross.push(Boundary {
            t_ns: first,
            source: BoundarySource::FileStart,
            raw_value: None,
            unit: None,
            resolution_ns: step_ns,
            speed_mps: Some(v0),
            note: Some("recording start at limiter speed: crossing inferred".into()),
        });
    }
    if let (Some(lim), Some(v1)) = (limiter_mps, f.end_speed)
        && (v1 - lim).abs() < CROSSING_TOL_MPS
        && !cross.iter().any(|c| (c.t_ns - last).abs() < 500_000_000)
    {
        cross.push(Boundary {
            t_ns: last,
            source: BoundarySource::FileEnd,
            raw_value: None,
            unit: None,
            resolution_ns: step_ns,
            speed_mps: Some(v1),
            note: Some(
                "recording end at limiter speed: crossing inferred (known early bias 17-37 ms)"
                    .into(),
            ),
        });
    }
    cross.sort_by_key(|c| c.t_ns);
    let edge = |t: i64| Boundary {
        t_ns: t,
        source: BoundarySource::Edge,
        raw_value: None,
        unit: None,
        resolution_ns: step_ns,
        speed_mps: None,
        note: Some("recording edge without crossing evidence".into()),
    };
    let mut b: Vec<Boundary> = Vec::new();
    if cross.first().is_none_or(|c| c.t_ns - first > step_ns / 2) {
        b.push(edge(first));
    }
    let last_cross = cross.last().map(|c| c.t_ns);
    b.extend(cross);
    if last_cross.is_none_or(|t| t < last - 500_000_000) {
        b.push(edge(last));
    }
    let mut out = Vec::new();
    for (k, w) in b.windows(2).enumerate() {
        let (s, e) = (&w[0], &w[1]);
        if e.t_ns <= s.t_ns {
            continue;
        }
        let (d0, h0) = cum_at(f, s.t_ns);
        let (d1, h1) = cum_at(f, e.t_ns);
        let inside = |t: i64| t > s.t_ns && t < e.t_ns;
        let breaks = f.breaks.iter().filter(|&&t| inside(t)).count() as u32;
        let distance = match (d0, d1) {
            (Some(a), Some(c)) if breaks == 0 => Some(c - a),
            _ => None,
        };
        let turns = match (h0, h1) {
            (Some(a), Some(c)) => Some((c - a) / (2.0 * std::f64::consts::PI)),
            _ => None,
        };
        let stops: Vec<_> = f
            .stops
            .iter()
            .filter(|(a, c)| *c > s.t_ns && *a < e.t_ns)
            .collect();
        let stopped_ns = stops
            .iter()
            .map(|(a, c)| (*c).min(e.t_ns) - (*a).max(s.t_ns))
            .sum();
        out.push(Interval {
            index: k as u32,
            key: format!("{k}:{}:{}", s.t_ns, e.t_ns),
            start: s.clone(),
            end: e.clone(),
            class: IntervalClass::Partial,
            reasons: Vec::new(),
            duration_ns: e.t_ns - s.t_ns,
            distance_m: distance,
            turns,
            resets: f.resets.iter().filter(|r| inside(r.t_ns)).count() as u32,
            stops: stops.len() as u32,
            stopped_ns,
            reverse: f.reverse.iter().any(|(a, c)| *c > s.t_ns && *a < e.t_ns),
            breaks,
            bridged: f.bridged.iter().filter(|(a, _)| inside(*a)).count() as u32,
            timing: "unverified".into(),
            direction: turns.and_then(|t| {
                if t <= -0.5 {
                    Some("clockwise".into())
                } else if t >= 0.5 {
                    Some("counter-clockwise".into())
                } else {
                    None
                }
            }),
            distance_check: "not evaluated".into(),
        });
    }
    out
}

/// Classify in place (rules in order; structure, never duration).
pub fn classify(ivs: &mut [Interval], stats: &LayoutStats) {
    for iv in ivs.iter_mut() {
        iv.reasons.clear();
        if !iv.start.source.is_crossing() || !iv.end.source.is_crossing() {
            iv.class = IntervalClass::Partial;
            iv.reasons
                .push("recording edge without crossing evidence".into());
            if iv.resets > 0 {
                iv.reasons.push(format!("{} reset(s) inside", iv.resets));
            }
            continue;
        }
        if iv.resets > 0 {
            iv.class = IntervalClass::Interrupted;
            iv.reasons.push(format!("{} reset(s) inside", iv.resets));
            continue;
        }
        let mut ok = true;
        if iv.breaks > 0 {
            ok = false;
            iv.reasons
                .push(format!("{} data gap(s) longer than 1 s", iv.breaks));
        }
        if iv.reverse {
            ok = false;
            iv.reasons.push("reverse gear inside (inferred)".into());
        }
        match iv.turns {
            Some(t) if (t.abs() - 1.0).abs() <= HEADING_TOL_TURNS => {}
            Some(t) => {
                ok = false;
                iv.reasons.push(format!(
                    "heading change {t:+.3} turns (closed lap needs |1| ± {HEADING_TOL_TURNS})"
                ));
            }
            None => {
                ok = false;
                iv.reasons
                    .push("heading not evaluable (yaw rate missing)".into());
            }
        }
        match (iv.distance_m, stats.median_m) {
            (Some(d), Some(m)) if stats.closed_n >= MIN_CLOSED_FOR_MEDIAN => {
                if (d / m - 1.0).abs() > DISTANCE_TOL_REL {
                    ok = false;
                    iv.distance_check = "fail".into();
                    iv.reasons.push(format!(
                        "distance {d:.0} m outside ±{:.1} % of the layout median {m:.0} m",
                        DISTANCE_TOL_REL * 100.0
                    ));
                } else {
                    iv.distance_check = "pass".into();
                }
            }
            (None, _) => {
                ok = false;
                iv.distance_check = "not-evaluable (distance unknown)".into();
                iv.reasons.push("distance unknown".into());
            }
            _ => {
                ok = false;
                iv.distance_check = format!(
                    "not-evaluable ({} closed candidate(s) for the layout, need {MIN_CLOSED_FOR_MEDIAN})",
                    stats.closed_n
                );
                iv.reasons
                    .push(format!("distance check {}", iv.distance_check));
            }
        }
        if iv.start.source != BoundarySource::Ldx || iv.end.source != BoundarySource::Ldx {
            iv.reasons.push(
                "boundary inferred from a recording edge at limiter speed (no LDX marker)".into(),
            );
        }
        iv.reasons
            .push("no independent timing source (MoTeC i2 / in-game timing unavailable)".into());
        iv.class = if ok {
            IntervalClass::Consistent
        } else {
            IntervalClass::Inconsistent
        };
    }
}

/// Layout statistics from the facts/intervals of family representatives.
pub fn layout_stats(reps: &[&SessionFacts]) -> LayoutStats {
    let mut speeds: Vec<f64> = reps
        .iter()
        .flat_map(|f| f.markers.iter().filter_map(|m| m.speed_mps))
        .collect();
    let limiter_n = speeds.len();
    let limiter = median(&mut speeds);
    let mut ds: Vec<f64> = reps
        .iter()
        .flat_map(|f| intervals(f, limiter))
        .filter(|iv| iv.is_closed_candidate())
        .filter_map(|iv| iv.distance_m)
        .collect();
    LayoutStats {
        limiter_mps: limiter,
        limiter_n,
        closed_n: ds.len(),
        median_m: median(&mut ds),
    }
}
