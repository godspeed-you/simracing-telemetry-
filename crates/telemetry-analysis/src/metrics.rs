//! Comparison metrics (`metrics-1`): event detectors on native samples,
//! anchor-to-anchor segments, event differences and the display policy.
//!
//! Port of `research/simref/metrics.py` (Investigation E). Detectors work
//! on one channel at its own timestamps; a threshold crossing is
//! interpolated only between two valid samples that are at most
//! [`MAX_GAP_NS`] apart (never across a gap). A missing crossing is
//! unavailable, never zero. Both laps use the same [`Thresholds`].

use crate::Quality;
use crate::align::{CmpPoint, Pair, PairKind};
use crate::reference::ReferenceLap;
use crate::roles::Role;
use crate::series::Series;
use serde::{Deserialize, Serialize};

/// Versioned detector thresholds (identical for both laps).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thresholds {
    /// Brake onset, % pedal rising.
    pub brake_on: f64,
    /// Brake release / hysteresis, % pedal.
    pub brake_off: f64,
    /// Throttle reapplication, % rising after the minimum.
    pub throttle_on: f64,
    /// Full throttle, % rising after the minimum.
    pub throttle_full: f64,
    /// Time below `brake_off` that arms an onset (s).
    pub min_off_s: f64,
    /// Minimum time from onset to release (s).
    pub min_brake_s: f64,
}

impl Default for Thresholds {
    fn default() -> Thresholds {
        Thresholds {
            brake_on: 5.0,
            brake_off: 2.0,
            throttle_on: 30.0,
            throttle_full: 98.0,
            min_off_s: 0.2,
            min_brake_s: 0.15,
        }
    }
}

/// Largest sample spacing across which a crossing is interpolated.
pub const MAX_GAP_NS: i64 = 250_000_000;

fn pair_ok(s: &Series, i: usize) -> bool {
    i > 0 && s.ok[i] && s.ok[i - 1] && s.t_ns[i] - s.t_ns[i - 1] <= MAX_GAP_NS
}

fn cross(s: &Series, i: usize, thr: f64) -> i64 {
    let (x0, x1) = (s.v[i - 1], s.v[i]);
    let (t0, t1) = (s.t_ns[i - 1], s.t_ns[i]);
    if x1 == x0 {
        return t1;
    }
    t0 + (((thr - x0) / (x1 - x0)) * (t1 - t0) as f64).round() as i64
}

/// Onsets rising through `on` inside `[lo, hi]`, armed only after the
/// signal stayed below `off` for at least `min_off_s` (samples before `lo`
/// are used for that check). A gap disarms.
pub fn rising(s: &Series, on: f64, off: f64, min_off_s: f64, lo: i64, hi: i64) -> Vec<i64> {
    let min_off = (min_off_s * 1e9).round() as i64;
    let (a, b) = s.range(lo - min_off - 1, hi);
    let mut out = Vec::new();
    if b < a + 2 {
        return out;
    }
    let mut below_since = (s.ok[a] && s.v[a] < off).then_some(s.t_ns[a]);
    let mut armed = false;
    for i in a + 1..b {
        if !pair_ok(s, i) {
            below_since = (s.ok[i] && s.v[i] < off).then_some(s.t_ns[i]);
            armed = false;
            continue;
        }
        if s.v[i - 1] < off {
            let since = *below_since.get_or_insert(s.t_ns[i - 1]);
            if s.t_ns[i - 1] - since >= min_off - 1 {
                armed = true;
            }
        } else {
            below_since = None;
        }
        if armed && s.v[i] >= on && on > s.v[i - 1] && s.t_ns[i] >= lo {
            out.push(cross(s, i, on));
            armed = false;
            below_since = None;
        }
    }
    out
}

/// Crossings falling below `thr` inside `[lo, hi]`.
pub fn falling(s: &Series, thr: f64, lo: i64, hi: i64) -> Vec<i64> {
    let (a, b) = s.range(lo, hi);
    (a + 1..b)
        .filter(|&i| pair_ok(s, i) && s.v[i] < thr && thr <= s.v[i - 1])
        .map(|i| cross(s, i, thr))
        .collect()
}

/// First crossing rising through `thr` inside `[lo, hi]`.
pub fn first_rise(s: &Series, thr: f64, lo: i64, hi: i64) -> Option<i64> {
    let (a, b) = s.range(lo, hi);
    (a + 1..b)
        .find(|&i| pair_ok(s, i) && s.v[i] >= thr && thr > s.v[i - 1])
        .map(|i| cross(s, i, thr))
}

/// Minimum of valid samples in `[lo, hi]` with parabolic refinement
/// through valid, evenly spaced neighbours: `(t, v, index)`.
pub fn min_speed(s: &Series, lo: i64, hi: i64) -> Option<(i64, f64, usize)> {
    let (a, b) = s.range(lo, hi);
    let i = (a..b)
        .filter(|&i| s.ok[i] && s.v[i].is_finite())
        .min_by(|&x, &y| s.v[x].total_cmp(&s.v[y]))?;
    if i > 0 && i + 1 < s.len() && s.ok[i - 1] && s.ok[i + 1] {
        let (h0, h1) = (s.t_ns[i] - s.t_ns[i - 1], s.t_ns[i + 1] - s.t_ns[i]);
        if h0 == h1 && h0 <= MAX_GAP_NS {
            let (x0, x1, x2) = (s.v[i - 1], s.v[i], s.v[i + 1]);
            let den = x0 - 2.0 * x1 + x2;
            if den > 0.0 {
                let p = 0.5 * (x0 - x2) / den;
                return Some((
                    s.t_ns[i] + (p * h1 as f64).round() as i64,
                    x1 - 0.25 * (x0 - x2) * p,
                    i,
                ));
            }
        }
    }
    Some((s.t_ns[i], s.v[i], i))
}

/// Events of one corner window (times in the series' clock).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CornerEvents {
    /// The minimum was at the window edge: no corner minimum identified,
    /// no event is defined relative to it.
    pub min_at_edge: bool,
    pub t_min_speed: Option<i64>,
    pub min_speed: Option<f64>,
    pub t_brake_on: Option<i64>,
    pub t_brake_off: Option<i64>,
    pub t_throttle_on: Option<i64>,
    pub t_full_throttle: Option<i64>,
}

/// Event times of one corner window `[lo, hi]` (research definitions).
pub fn corner_events(
    speed: &Series,
    brake: Option<&Series>,
    throttle: Option<&Series>,
    lo: i64,
    hi: i64,
    th: &Thresholds,
) -> CornerEvents {
    let mut out = CornerEvents::default();
    let Some((t_min, v_min, i)) = min_speed(speed, lo, hi) else {
        return out;
    };
    let dt = if i > 0 {
        speed.t_ns[i] - speed.t_ns[i - 1]
    } else {
        MAX_GAP_NS
    };
    if t_min - lo < dt * 3 / 2 || hi - t_min < dt * 3 / 2 {
        out.min_at_edge = true;
        return out;
    }
    out.t_min_speed = Some(t_min);
    out.min_speed = Some(v_min);
    if let Some(b) = brake {
        let ons = rising(b, th.brake_on, th.brake_off, th.min_off_s, lo, t_min);
        if let Some(&on) = ons.last() {
            out.t_brake_on = Some(on);
            let min_brake = (th.min_brake_s * 1e9).round() as i64;
            out.t_brake_off = falling(b, th.brake_off, on, hi)
                .into_iter()
                .find(|&x| x - on >= min_brake);
        }
    }
    if let Some(t) = throttle {
        out.t_throttle_on = first_rise(t, th.throttle_on, t_min, hi);
        out.t_full_throttle = first_rise(t, th.throttle_full, t_min, hi);
    }
    out
}

/// Display resolution of an elapsed-time delta (s) for its time scale;
/// `None` = too uncertain to display a number.
pub fn delta_resolution(sigma_t_s: f64) -> Option<f64> {
    match sigma_t_s {
        s if !s.is_finite() || s < 0.0 => None,
        s if s <= 0.05 => Some(0.1),
        s if s <= 0.25 => Some(0.5),
        s if s <= 1.0 => Some(1.0),
        _ => None,
    }
}

/// Display resolution of a speed delta (m/s) for its speed scale.
pub fn speed_resolution(sigma_v_mps: f64) -> Option<f64> {
    match sigma_v_mps {
        s if !s.is_finite() || s < 0.0 => None,
        s if s <= 0.05 => Some(0.1),
        s if s <= 0.25 => Some(0.5),
        s if s <= 1.0 => Some(1.0),
        s if s <= 2.5 => Some(5.0),
        _ => None,
    }
}

/// Round to a display resolution (half away from zero).
pub fn round_to(x: f64, res: f64) -> f64 {
    (x / res).round() * res
}

/// Conservative significance policy: a directional claim needs an
/// anchored estimate and a difference of at least twice the local
/// heuristic scale. This is not a statistical guarantee.
pub fn directional(quality: Quality, diff: f64, scale: f64) -> bool {
    quality == Quality::Anchored
        && diff.is_finite()
        && scale.is_finite()
        && diff.abs() >= 2.0 * scale
}

/// Reference series reconstructed from a reference lap (relative clock).
pub fn reference_series(r: &ReferenceLap, role: Role) -> Option<Series> {
    if role == Role::Speed {
        return Some(Series::new(
            r.t_rel_ns.clone(),
            r.v.iter().map(|&x| f64::from(x)).collect(),
        ));
    }
    let t = r.trace(role)?;
    Some(Series::new(
        t.t_rel_us.iter().map(|&x| i64::from(x) * 1000).collect(),
        t.v.iter().map(|&x| f64::from(x)).collect(),
    ))
}

/// Current-lap inputs of the event comparison (recording clock).
#[derive(Clone, Copy, Debug)]
pub struct CurrentInputs<'a> {
    pub speed: &'a Series,
    pub brake: Option<&'a Series>,
    pub throttle: Option<&'a Series>,
    /// Run start (boundary) in the recording clock.
    pub t0_ns: i64,
}

/// One segment between consecutive matched pairs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    pub from: String,
    pub to: String,
    pub ref_from_m: f64,
    pub ref_to_m: f64,
    pub ref_s: Option<f64>,
    pub cur_s: Option<f64>,
    /// Current minus reference (s), positive = current slower.
    pub diff_s: Option<f64>,
    /// Heuristic time scale of the boundaries (s).
    pub scale_s: Option<f64>,
    pub directional: bool,
    /// Why the segment time is unavailable (`None` = available).
    pub missing: Option<String>,
}

/// One event compared between current and reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventCmp {
    /// Window id `A{reference anchor index}`.
    pub window: String,
    pub event: String,
    /// Reference progress of the reference event (m).
    pub ref_m: Option<f64>,
    /// Reference progress matched to the current event (m).
    pub cur_m: Option<f64>,
    /// Positional difference (m), positive = current event later.
    pub diff_m: Option<f64>,
    /// Heuristic positional scale at the current event (m).
    pub scale_m: Option<f64>,
    pub quality: Quality,
    /// Event value (min speed, m/s) where applicable.
    pub ref_value: Option<f64>,
    pub cur_value: Option<f64>,
    pub directional: bool,
    /// Why the event is not compared (`None` = compared).
    pub missing: Option<String>,
}

/// Segments and events of one finalized comparison.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    pub thresholds: Option<Thresholds>,
    pub segments: Vec<Segment>,
    pub events: Vec<EventCmp>,
}

fn anchor_label(r: &ReferenceLap, p: &Pair) -> String {
    match p.kind {
        PairKind::Start => "start".into(),
        PairKind::End => "end".into(),
        PairKind::Anchor => r
            .anchors
            .iter()
            .position(|a| (a.pos_m - p.ref_m).abs() < 0.5)
            .map_or_else(|| "A?".into(), |k| format!("A{k}")),
    }
}

/// Current time at which current odometer `d` was reached (from the
/// folded points, which are time ordered with non-decreasing `d`).
fn t_at_d(pts: &[CmpPoint], d: f64) -> Option<i64> {
    let i = pts.partition_point(|p| p.d_m < d);
    if i == 0 {
        return pts.first().filter(|p| p.d_m == d).map(|p| p.t_ns);
    }
    let (a, b) = (pts.get(i - 1)?, pts.get(i)?);
    if b.d_m <= a.d_m {
        return Some(b.t_ns);
    }
    let f = (d - a.d_m) / (b.d_m - a.d_m);
    Some(a.t_ns + (f * (b.t_ns - a.t_ns) as f64).round() as i64)
}

/// Matched reference progress, quality and scale at current time `t`.
fn u_at_t(pts: &[CmpPoint], t: i64) -> Option<(f64, Quality, f64)> {
    let i = pts.partition_point(|p| p.t_ns < t);
    let b = pts.get(i)?;
    let a = if i > 0 { &pts[i - 1] } else { b };
    let (ua, ub) = (a.u_m?, b.u_m?);
    let q = if a.quality == b.quality {
        a.quality
    } else {
        Quality::Provisional
    };
    let f = if b.t_ns > a.t_ns {
        (t - a.t_ns) as f64 / (b.t_ns - a.t_ns) as f64
    } else {
        1.0
    };
    Some((ua + f * (ub - ua), q, a.h_m?.max(b.h_m?)))
}

/// Segment times and event comparison of a finalized comparison.
/// `pts` are the folded final points of one slot, `pairs` its final
/// matched pairs.
pub fn analyse(
    r: &ReferenceLap,
    cur: &CurrentInputs,
    pts: &[CmpPoint],
    pairs: &[Pair],
    th: &Thresholds,
) -> Analysis {
    let mut out = Analysis {
        thresholds: Some(*th),
        ..Analysis::default()
    };
    let ref_t0 = r
        .time_at(pairs.first().map_or(0.0, |p| p.ref_m))
        .unwrap_or(0.0);
    // segments
    for w in pairs.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let (la, lb) = (anchor_label(r, a), anchor_label(r, b));
        let ref_s = match (r.time_at(a.ref_m), r.time_at(b.ref_m)) {
            (Ok(x), Ok(y)) => Some(y - x),
            _ => None,
        };
        let ct = |p: &Pair| {
            if p.kind == PairKind::Start {
                Some(cur.t0_ns)
            } else {
                t_at_d(pts, p.cur_m)
            }
        };
        let (ta, tb) = (ct(a), ct(b));
        // segments crossing a bridged gap or unknown span are unavailable
        let cur_gap = match (ta, tb) {
            (Some(x), Some(y)) => pts.iter().filter(|q| q.t_ns >= x && q.t_ns <= y).any(|q| {
                q.reason == crate::Reason::BridgedGap
                    || q.quality != crate::Quality::Anchored && q.t_ns > x
            }),
            _ => true,
        };
        let ref_gap = r
            .bridged
            .iter()
            .any(|g| g.d_from_m < b.ref_m && g.d_from_m + g.estimate_m > a.ref_m);
        let missing = if ref_gap {
            Some("reference segment crosses a bridged gap".to_string())
        } else if cur_gap {
            Some("current segment not fully anchored or crosses a bridged gap".to_string())
        } else {
            None
        };
        let cur_s = match (ta, tb) {
            (Some(x), Some(y)) if missing.is_none() => Some((y - x) as f64 * 1e-9),
            _ => None,
        };
        let edge = |p: &Pair| match p.kind {
            PairKind::Anchor => r.speed_at(p.ref_m).map(|v| 3.0 / v.max(5.0)),
            _ => Some(0.0),
        };
        let scale = match (edge(a), edge(b)) {
            (Some(x), Some(y)) => Some(x + y),
            _ => None,
        };
        let diff = match (cur_s, ref_s) {
            (Some(c), Some(f)) => crate::finite(c - f),
            _ => None,
        };
        let dir = match (diff, scale) {
            (Some(d), Some(s)) => directional(Quality::Anchored, d, s.max(1e-3)),
            _ => false,
        };
        out.segments.push(Segment {
            id: format!("{la}-{lb}"),
            from: la,
            to: lb,
            ref_from_m: a.ref_m,
            ref_to_m: b.ref_m,
            ref_s,
            cur_s,
            diff_s: diff,
            scale_s: scale,
            directional: dir,
            missing,
        });
    }
    // event windows around each matched anchor
    let rs = reference_series(r, Role::Speed);
    let rb = reference_series(r, Role::Brake);
    let rt = reference_series(r, Role::Throttle);
    let Some(rs) = rs else { return out };
    for (k, p) in pairs.iter().enumerate() {
        if p.kind != PairKind::Anchor || k == 0 || k + 1 >= pairs.len() {
            continue;
        }
        let (prev, next) = (&pairs[k - 1], &pairs[k + 1]);
        let label = anchor_label(r, p);
        let rlo = r.time_at(0.5 * (prev.ref_m + p.ref_m));
        let rhi = r.time_at(0.5 * (p.ref_m + next.ref_m));
        let clo = t_at_d(pts, 0.5 * (prev.cur_m + p.cur_m));
        let chi = t_at_d(pts, 0.5 * (p.cur_m + next.cur_m));
        let (Ok(rlo), Ok(rhi), Some(clo), Some(chi)) = (rlo, rhi, clo, chi) else {
            continue;
        };
        let to_ns = |s: f64| (s * 1e9).round() as i64;
        let re = corner_events(&rs, rb.as_ref(), rt.as_ref(), to_ns(rlo), to_ns(rhi), th);
        let ce = corner_events(cur.speed, cur.brake, cur.throttle, clo, chi, th);
        let names: [(&str, Option<i64>, Option<i64>, bool); 5] = [
            (
                "brake_on",
                re.t_brake_on,
                ce.t_brake_on,
                rb.is_some() && cur.brake.is_some(),
            ),
            (
                "brake_off",
                re.t_brake_off,
                ce.t_brake_off,
                rb.is_some() && cur.brake.is_some(),
            ),
            ("min_speed", re.t_min_speed, ce.t_min_speed, true),
            (
                "throttle_on",
                re.t_throttle_on,
                ce.t_throttle_on,
                rt.is_some() && cur.throttle.is_some(),
            ),
            (
                "full_throttle",
                re.t_full_throttle,
                ce.t_full_throttle,
                rt.is_some() && cur.throttle.is_some(),
            ),
        ];
        for (name, tr, tc, have) in names {
            let ref_m = tr.and_then(|t| r.d_at_time(t));
            let m = tc.and_then(|t| u_at_t(pts, t));
            let missing = if !have {
                Some("channel unavailable".to_string())
            } else if re.min_at_edge || ce.min_at_edge {
                Some("minimum at window edge".to_string())
            } else if tr.is_none() || tc.is_none() {
                Some("no crossing".to_string())
            } else if ref_m.is_none() || m.is_none() {
                Some("not aligned".to_string())
            } else {
                None
            };
            let (cur_m, q, h) = m.map_or((None, Quality::Unavailable, None), |(u, q, h)| {
                (Some(u), q, Some(h))
            });
            let diff = match (cur_m, ref_m) {
                (Some(c), Some(f)) if missing.is_none() => crate::finite(c - f),
                _ => None,
            };
            let (rv, cv) = if name == "min_speed" {
                (re.min_speed, ce.min_speed)
            } else {
                (None, None)
            };
            out.events.push(EventCmp {
                window: label.clone(),
                event: name.into(),
                ref_m,
                cur_m,
                diff_m: diff,
                scale_m: h,
                quality: q,
                ref_value: rv,
                cur_value: cv,
                directional: diff.is_some_and(|d| directional(q, d, h.unwrap_or(f64::INFINITY))),
                missing,
            });
        }
    }
    let _ = ref_t0;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(vals: &[(i64, f64)]) -> Series {
        Series::new(
            vals.iter().map(|x| x.0 * 1_000_000).collect(),
            vals.iter().map(|x| x.1).collect(),
        )
    }

    #[test]
    fn rising_needs_hysteresis_and_no_gap() {
        // 50 ms samples: 0 for 0.3 s then a ramp to 100
        let mut v: Vec<(i64, f64)> = (0..6).map(|i| (i * 50, 0.0)).collect();
        v.extend((6..10).map(|i| (i * 50, (i - 5) as f64 * 25.0)));
        let x = s(&v);
        let r = rising(&x, 5.0, 2.0, 0.2, 0, 1_000_000_000);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], 250_000_000 + 10_000_000); // 5 % of 25 %/50 ms
        // too short below the release threshold: not armed
        let short = s(&[(0, 50.0), (50, 0.0), (100, 0.0), (150, 50.0)]);
        assert!(rising(&short, 5.0, 2.0, 0.2, 0, 1_000_000_000).is_empty());
        // a gap > MAX_GAP_NS between the bracketing samples: no crossing
        let gap = s(&[
            (0, 0.0),
            (50, 0.0),
            (100, 0.0),
            (150, 0.0),
            (200, 0.0),
            (250, 0.0),
            (700, 50.0),
        ]);
        assert!(rising(&gap, 5.0, 2.0, 0.2, 0, 1_000_000_000).is_empty());
    }

    #[test]
    fn missing_crossing_is_unavailable_and_edge_minimum_flagged() {
        let v: Vec<(i64, f64)> = (0..40).map(|i| (i * 50, 50.0 - i as f64)).collect();
        let speed = s(&v);
        let e = corner_events(&speed, None, None, 0, 2_000_000_000, &Thresholds::default());
        assert!(e.min_at_edge);
        assert_eq!(e.t_min_speed, None);
        let v: Vec<(i64, f64)> = (0..40)
            .map(|i| (i * 50, ((i - 20) as f64).powi(2)))
            .collect();
        let speed = s(&v);
        let thr = s(&(0..40).map(|i| (i * 50, 10.0)).collect::<Vec<_>>());
        let e = corner_events(
            &speed,
            None,
            Some(&thr),
            0,
            2_000_000_000,
            &Thresholds::default(),
        );
        assert_eq!(e.t_min_speed, Some(1_000_000_000));
        assert_eq!(e.t_throttle_on, None);
    }

    #[test]
    fn display_policy() {
        assert_eq!(delta_resolution(0.03), Some(0.1));
        assert_eq!(delta_resolution(0.2), Some(0.5));
        assert_eq!(delta_resolution(2.0), None);
        assert_eq!(speed_resolution(f64::NAN), None);
        assert!(!directional(Quality::Provisional, 100.0, 1.0));
        assert!(!directional(Quality::Anchored, 5.9, 3.0));
        assert!(directional(Quality::Anchored, -6.0, 3.0));
        assert!((round_to(0.26, 0.5) - 0.5).abs() < 1e-12);
    }
}
