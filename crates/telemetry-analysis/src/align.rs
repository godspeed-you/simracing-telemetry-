//! Causal alignment engine (`align-1`, ADR-0006 §3).
//!
//! One implementation serves replay and offline comparison:
//!
//! * [`Track`] follows the current run: odometer, curvature grid and anchor
//!   detection. It is reference-independent and shared by all slots.
//! * [`Slot`] matches the run's confirmed anchors against one reference
//!   and maps every current SPEED sample to reference progress `u`.
//! * [`Comparator`] consumes time-ordered samples of the whole session,
//!   starts a run at each comparable boundary, ends it at the next boundary
//!   or at a discontinuity, and emits points and corrections.
//!
//! The engine only ever uses samples with timestamps up to the sample being
//! processed, boundaries that have been passed, and the precomputed
//! reference. Offline results are obtained by folding the emitted events
//! (`fold`), so they equal the finalized replay result by construction.

use crate::anchors::{AnchorFinder, AnchorParams, refine};
use crate::curvature::{CurvGrid, GRID_M, kappa};
use crate::odometer::{OdoParams, OdoStep, Odometer, UnknownSpan};
use crate::reference::ReferenceLap;
use crate::{Quality, Reason};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;

/// Engine parameters (all part of `align-1`).
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub odo: OdoParams,
    pub anchors: AnchorParams,
    /// Provisional horizon after the last accepted pair (m).
    pub horizon_m: f64,
    /// Horizon after a rejected match in the current segment (m).
    pub horizon_tight_m: f64,
    /// FUEL increase between consecutive samples that ends a run (L).
    pub fuel_jump_l: f64,
    /// Longest run (native SPEED samples) followed; longer runs stop.
    pub max_run_points: usize,
    /// Largest correction (native points); larger ones are truncated to the
    /// most recent points and flagged.
    pub max_correction_points: usize,
    /// Grid cap (cells).
    pub max_grid_cells: usize,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            odo: OdoParams::default(),
            anchors: AnchorParams::default(),
            horizon_m: 300.0,
            horizon_tight_m: 150.0,
            fuel_jump_l: 0.3,
            max_run_points: 120_000,
            max_correction_points: 4096,
            max_grid_cells: 150_000,
        }
    }
}

/// One point of the current run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackPoint {
    pub t_ns: i64,
    pub d: f64,
    pub v: f64,
}

/// Current-run state shared by all slots.
#[derive(Clone, Debug)]
pub struct Track {
    p: Params,
    pub t0_ns: i64,
    odo: Odometer,
    pub pts: Vec<TrackPoint>,
    yaw: VecDeque<(i64, f64)>,
    pub grid: CurvGrid,
    pub finder: AnchorFinder,
    pub bridged: Vec<UnknownSpan>,
    pub finished: bool,
    /// The seed point is a real sample (boundary exactly at a sample).
    pub seed_is_sample: bool,
}

impl Track {
    /// Start a run at boundary time `t0` with interpolated speed `v0`.
    pub fn new(p: &Params, t0_ns: i64, v0: f64) -> Track {
        let mut odo = Odometer::new(p.odo);
        odo.seed(t0_ns, v0);
        Track {
            p: p.clone(),
            t0_ns,
            odo,
            pts: vec![TrackPoint {
                t_ns: t0_ns,
                d: 0.0,
                v: v0,
            }],
            yaw: VecDeque::new(),
            grid: CurvGrid::new(p.max_grid_cells),
            finder: AnchorFinder::default(),
            bridged: Vec::new(),
            finished: false,
            seed_is_sample: false,
        }
    }

    pub fn length(&self) -> f64 {
        self.pts.last().map_or(0.0, |p| p.d)
    }

    /// Push a SPEED sample. Returns the odometer step.
    pub fn push_speed(&mut self, t_ns: i64, v: f64, ok: bool) -> OdoStep {
        let st = self.odo.push(t_ns, v, ok);
        match st {
            OdoStep::Advance { bridged } => {
                if let Some(b) = bridged {
                    self.bridged.push(b);
                }
                self.pts.push(TrackPoint {
                    t_ns,
                    d: self.odo.distance(),
                    v,
                });
                self.process_yaw();
            }
            OdoStep::Start => {
                // Not reachable after seed(); kept total.
                self.pts.push(TrackPoint { t_ns, d: 0.0, v });
            }
            _ => {}
        }
        st
    }

    /// Push a yaw-rate sample (processed once a later SPEED sample exists).
    pub fn push_yaw(&mut self, t_ns: i64, r: f64, ok: bool) {
        if !ok || t_ns < self.t0_ns || self.finished {
            return;
        }
        self.yaw.push_back((t_ns, r));
        self.process_yaw();
    }

    fn process_yaw(&mut self) {
        let Some(last) = self.pts.last().copied() else {
            return;
        };
        while let Some(&(t, r)) = self.yaw.front() {
            if t > last.t_ns {
                break;
            }
            self.yaw.pop_front();
            // bracketing SPEED points (t_a <= t <= t_b)
            let i = self.pts.partition_point(|p| p.t_ns < t);
            let (a, b) = if i < self.pts.len() && self.pts[i].t_ns == t {
                (self.pts[i], self.pts[i])
            } else if i == 0 {
                continue;
            } else {
                (self.pts[i - 1], self.pts[i])
            };
            if b.t_ns - a.t_ns > self.p.odo.max_step_ns {
                continue; // inside a bridged step: curvature undefined
            }
            let f = if b.t_ns == a.t_ns {
                0.0
            } else {
                (t - a.t_ns) as f64 / (b.t_ns - a.t_ns) as f64
            };
            let v = a.v + f * (b.v - a.v);
            let d = a.d + f * (b.d - a.d);
            if let Some(k) = kappa(r, v) {
                self.grid.add(d, k);
            }
        }
        self.finder
            .advance(&self.grid.smooth, false, &self.p.anchors);
    }

    /// End the run at `t_end` with speed `v_end` (an interpolated boundary
    /// point) or at the last sample (`None`).
    pub fn finish(&mut self, end: Option<(i64, f64)>) {
        if self.finished {
            return;
        }
        if let Some((t, v)) = end
            && t > self.pts.last().map_or(i64::MIN, |p| p.t_ns)
            && let OdoStep::Advance { .. } = self.odo.push(t, v, true)
        {
            self.pts.push(TrackPoint {
                t_ns: t,
                d: self.odo.distance(),
                v,
            });
        }
        self.process_yaw();
        self.yaw.clear();
        let len = self.length();
        self.grid.finish(len);
        self.finished = true;
        self.finder
            .advance(&self.grid.smooth, true, &self.p.anchors);
    }

    /// Anchors whose full right-hand window is final.
    pub fn confirmed_anchors(&self) -> usize {
        if self.finished {
            return self.finder.anchors.len();
        }
        let n = self.grid.final_cells();
        let need = self.p.anchors.right_cells() + 1;
        self.finder
            .anchors
            .iter()
            .take_while(|a| a.cell + need <= n)
            .count()
    }

    /// Index of the first point with `d >= x`.
    fn index_at_d(&self, x: f64) -> usize {
        self.pts.partition_point(|p| p.d < x)
    }

    fn in_bridged(&self, t: i64) -> bool {
        self.bridged
            .iter()
            .any(|b| t > b.t_from_ns && t <= b.t_to_ns)
    }
}

/// A matched pair (current position, reference position).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub cur_m: f64,
    pub ref_m: f64,
    /// Shape correlation; `None` for boundary pairs.
    pub corr: Option<f64>,
    pub kind: PairKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairKind {
    Start,
    Anchor,
    End,
}

/// Outcome of one matching attempt (diagnostics and tests).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum MatchOutcome {
    Accepted {
        cur_m: f64,
        ref_m: f64,
        corr: f64,
        /// Current distance when the match was confirmed.
        at_m: f64,
        /// False when the centroid pair was kept (flat refinement).
        refined: bool,
    },
    NoCandidate {
        cur_m: f64,
    },
    Ambiguous {
        cur_m: f64,
    },
    Window {
        cur_m: f64,
    },
    LowCorrelation {
        cur_m: f64,
        corr: f64,
    },
    /// Refinement not localized (flat correlation peak or edge shift).
    Flat {
        cur_m: f64,
        sharpness: f64,
    },
    Order {
        cur_m: f64,
    },
    Spacing {
        cur_m: f64,
        ref_m: f64,
        diff_m: f64,
    },
}

impl MatchOutcome {
    pub fn is_rejection(&self) -> bool {
        !matches!(
            self,
            MatchOutcome::Accepted { .. } | MatchOutcome::NoCandidate { .. }
        )
    }
}

/// Comparison of one current sample with one reference.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CmpPoint {
    pub t_ns: i64,
    /// Current odometer since the run start (m).
    pub d_m: f64,
    /// Matched reference progress (m).
    pub u_m: Option<f64>,
    pub quality: Quality,
    pub reason: Reason,
    /// Heuristic scale (m); not a confidence interval.
    pub h_m: Option<f64>,
    /// Estimated elapsed-time delta (s), positive = current slower.
    pub delta_s: Option<f64>,
    /// Time scale of the delta (s) = h / max(v_ref, 5 m/s).
    pub sigma_t_s: Option<f64>,
    /// Current minus reference speed at matched progress (m/s).
    pub dv_mps: Option<f64>,
    /// Speed scale of `dv` (m/s): largest reference speed change within
    /// ±h of the matched progress (local gradient); heuristic.
    pub sigma_v_mps: Option<f64>,
}

impl CmpPoint {
    pub fn unavailable(t_ns: i64, d_m: f64, reason: Reason) -> CmpPoint {
        CmpPoint {
            t_ns,
            d_m,
            u_m: None,
            quality: Quality::Unavailable,
            reason,
            h_m: None,
            delta_s: None,
            sigma_t_s: None,
            dv_mps: None,
            sigma_v_mps: None,
        }
    }
}

/// A retrospective correction of one slot's points in `[t_from, t_to]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Correction {
    pub slot: usize,
    pub revision: u32,
    pub t_from_ns: i64,
    pub t_to_ns: i64,
    /// True when older points of the segment were not re-sent (cap).
    pub truncated: bool,
    pub points: Vec<CmpPoint>,
}

/// Per-reference matching state.
#[derive(Clone, Debug)]
pub struct Slot {
    pub reference: Arc<ReferenceLap>,
    pub pairs: Vec<Pair>,
    next_anchor: usize,
    offset: f64,
    rejected_since_pair: bool,
    pub revision: u32,
    pub outcomes: Vec<MatchOutcome>,
    /// Reference time at the start pair (s), for partial inspection.
    tau0: f64,
}

impl Slot {
    fn new(reference: Arc<ReferenceLap>, start_u: f64) -> Slot {
        let tau0 = reference.time_at(start_u).unwrap_or(0.0);
        Slot {
            reference,
            pairs: vec![Pair {
                cur_m: 0.0,
                ref_m: start_u,
                corr: None,
                kind: PairKind::Start,
            }],
            next_anchor: 0,
            offset: start_u,
            rejected_since_pair: false,
            revision: 0,
            outcomes: Vec::new(),
            tau0,
        }
    }

    fn last(&self) -> Pair {
        self.pairs[self.pairs.len() - 1]
    }

    fn horizon(&self, p: &Params) -> f64 {
        if self.rejected_since_pair {
            p.horizon_tight_m
        } else {
            p.horizon_m
        }
    }

    /// Try to match every newly confirmed anchor. Returns true when at
    /// least one pair was accepted.
    fn match_confirmed(&mut self, track: &Track, p: &Params) -> bool {
        let n = track.confirmed_anchors();
        let mut accepted = false;
        let at = track.length();
        while self.next_anchor < n {
            let a = track.finder.anchors[self.next_anchor];
            self.next_anchor += 1;
            let o = self.try_match(track, a.cell, a.pos_m, a.sign, at, &p.anchors);
            if let MatchOutcome::Accepted {
                cur_m, ref_m, corr, ..
            } = o
            {
                self.pairs.push(Pair {
                    cur_m,
                    ref_m,
                    corr: Some(corr),
                    kind: PairKind::Anchor,
                });
                self.offset = ref_m - cur_m;
                self.rejected_since_pair = false;
                accepted = true;
            } else if o.is_rejection() {
                self.rejected_since_pair = true;
            }
            self.outcomes.push(o);
        }
        accepted
    }

    fn try_match(
        &self,
        track: &Track,
        cell: usize,
        xc: f64,
        sign: i8,
        at: f64,
        ap: &AnchorParams,
    ) -> MatchOutcome {
        let last = self.last();
        let pred = xc + self.offset;
        let r = &self.reference;
        let cands: Vec<_> = r
            .anchors
            .iter()
            .filter(|x| {
                x.sign == sign && x.pos_m > last.ref_m && (pred - x.pos_m).abs() <= ap.tol_m
            })
            .collect();
        let Some(nearest) = cands
            .iter()
            .copied()
            .min_by(|a, b| (pred - a.pos_m).abs().total_cmp(&(pred - b.pos_m).abs()))
        else {
            return MatchOutcome::NoCandidate { cur_m: xc };
        };
        if ap.ambiguity_guard {
            let close = cands
                .iter()
                .filter(|x| (pred - x.pos_m).abs() <= ap.spacing_tol(x.pos_m - last.ref_m))
                .count();
            if close >= 2 {
                return MatchOutcome::Ambiguous { cur_m: xc };
            }
        }
        let Some(rf) = refine(&r.smooth, nearest.cell, &track.grid.smooth, cell, ap) else {
            return MatchOutcome::Window { cur_m: xc };
        };
        let mut rf = rf;
        let mut refined = true;
        if ap.loc_guard && (rf.at_edge || rf.sharpness < ap.loc_margin) {
            if !ap.loc_centroid_fallback {
                return MatchOutcome::Flat {
                    cur_m: xc,
                    sharpness: rf.sharpness,
                };
            }
            // the refinement is uninformative: keep the centroid pair
            rf.cur_m = xc;
            rf.corr = rf.corr0;
            refined = false;
        }
        if rf.corr < ap.min_corr {
            return MatchOutcome::LowCorrelation {
                cur_m: xc,
                corr: rf.corr,
            };
        }
        if rf.cur_m <= last.cur_m {
            return MatchOutcome::Order { cur_m: xc };
        }
        if ap.spacing_guard {
            let sp_r = nearest.pos_m - last.ref_m;
            let sp_c = rf.cur_m - last.cur_m;
            if (sp_r - sp_c).abs() > ap.spacing_tol(sp_r) {
                return MatchOutcome::Spacing {
                    cur_m: rf.cur_m,
                    ref_m: nearest.pos_m,
                    diff_m: sp_c - sp_r,
                };
            }
        }
        MatchOutcome::Accepted {
            cur_m: rf.cur_m,
            ref_m: nearest.pos_m,
            corr: rf.corr,
            at_m: at,
            refined,
        }
    }

    /// End pair when both runs end at a crossing.
    fn try_end(&mut self, len: f64, ap: &AnchorParams) -> bool {
        let r = &self.reference;
        let last = self.last();
        let sp_r = r.length_m - last.ref_m;
        let sp_c = len - last.cur_m;
        if sp_r <= 0.0 || sp_c <= 0.0 {
            return false;
        }
        if ap.spacing_guard && (sp_r - sp_c).abs() > ap.spacing_tol(sp_r) {
            self.outcomes.push(MatchOutcome::Spacing {
                cur_m: len,
                ref_m: r.length_m,
                diff_m: sp_c - sp_r,
            });
            return false;
        }
        self.pairs.push(Pair {
            cur_m: len,
            ref_m: r.length_m,
            corr: None,
            kind: PairKind::End,
        });
        true
    }

    /// Output for a track point given the current pairs and horizon.
    fn point(&self, track: &Track, tp: TrackPoint, p: &Params) -> CmpPoint {
        let d = tp.d;
        let last = self.last();
        let k = self.pairs.partition_point(|x| x.cur_m < d);
        let (u, q, h) = if k < self.pairs.len() && (k > 0 || self.pairs[0].cur_m == d) {
            // inside [pairs[k-1], pairs[k]] (or exactly on the first pair)
            let b = self.pairs[k];
            let a = if k > 0 { self.pairs[k - 1] } else { b };
            let u = if b.cur_m > a.cur_m {
                a.ref_m + (d - a.cur_m) * (b.ref_m - a.ref_m) / (b.cur_m - a.cur_m)
            } else {
                b.ref_m
            };
            let near = (d - a.cur_m).min(b.cur_m - d).max(0.0);
            (u, Quality::Anchored, 3.0 + 0.01 * near)
        } else {
            let since = d - last.cur_m;
            if since > self.horizon(p) {
                return CmpPoint::unavailable(tp.t_ns, d, Reason::Horizon);
            }
            (last.ref_m + since, Quality::Provisional, 3.0 + 0.03 * since)
        };
        let r = &self.reference;
        if !(u.is_finite() && u >= 0.0) || u > r.length_m {
            return CmpPoint::unavailable(tp.t_ns, d, Reason::BeyondReference);
        }
        let reason = if track.in_bridged(tp.t_ns) {
            Reason::BridgedGap
        } else {
            Reason::None
        };
        let v_ref = r.speed_at(u);
        let (delta, sigma, reason) = match r.time_at(u) {
            Ok(tau) => {
                let el = (tp.t_ns - track.t0_ns) as f64 * 1e-9;
                let delta = crate::finite(el - (tau - self.tau0));
                let sigma = v_ref.and_then(|v| crate::finite(h / v.max(5.0)));
                (delta, sigma, reason)
            }
            Err(why) => (None, None, why),
        };
        let dv = v_ref.and_then(|vr| crate::finite(tp.v - vr));
        let sigma_v = v_ref.map(|vr| {
            [u - h, u + h]
                .iter()
                .filter_map(|&x| r.speed_at(x.clamp(0.0, r.length_m)))
                .map(|x| (x - vr).abs())
                .fold(0.0, f64::max)
        });
        CmpPoint {
            t_ns: tp.t_ns,
            d_m: d,
            u_m: Some(u),
            quality: q,
            reason,
            h_m: Some(h),
            delta_s: delta,
            sigma_t_s: sigma,
            dv_mps: dv,
            sigma_v_mps: sigma_v,
        }
    }
}

/// Events emitted by the comparator, in processing order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Emit {
    RunStart {
        t_ns: i64,
        run: u32,
    },
    Point {
        slot: usize,
        run: u32,
        point: CmpPoint,
    },
    Correction {
        run: u32,
        correction: Correction,
    },
    Match {
        slot: usize,
        run: u32,
        outcome: MatchOutcome,
    },
    RunEnd {
        t_ns: i64,
        run: u32,
        reason: Reason,
        end_pair: bool,
        /// Final matched pairs per slot (segments, events, reports).
        pairs: Vec<Vec<Pair>>,
    },
}

/// Discontinuity input channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Speed,
    Yaw,
    Gear,
    Fuel,
}

/// Session-level driver: boundaries, discontinuities and slots.
#[derive(Debug)]
pub struct Comparator {
    p: Params,
    refs: Vec<Arc<ReferenceLap>>,
    /// Sorted boundary times (comparable starts/ends) known in advance as
    /// recording metadata; each is used only once the stream passes it.
    boundaries: Vec<i64>,
    next_boundary: usize,
    pending_boundary: Option<i64>,
    /// Inputs after a pending boundary, applied to the new run.
    held_yaw: Vec<(i64, f64, bool)>,
    held_break: Option<(i64, Reason)>,
    last_speed: Option<(i64, f64, bool)>,
    last_fuel: Option<f64>,
    run: Option<(Track, Vec<Slot>)>,
    run_no: u32,
    /// Reason for unavailability while no run is active.
    idle_reason: Reason,
    start_u: f64,
    /// Set after a partial inspection run ended: no further runs.
    single_run: bool,
    done: bool,
    rejected_samples: u64,
}

impl Comparator {
    /// `boundaries`: comparable boundary times (ns). `start_u` is the
    /// reference progress at the start of a run (0 for full comparisons;
    /// user-selected for partial inspection, which then follows one run).
    pub fn new(
        p: Params,
        refs: Vec<Arc<ReferenceLap>>,
        mut boundaries: Vec<i64>,
        start_u: Option<f64>,
    ) -> Comparator {
        boundaries.sort_unstable();
        boundaries.dedup();
        Comparator {
            p,
            refs,
            boundaries,
            next_boundary: 0,
            pending_boundary: None,
            held_yaw: Vec::new(),
            held_break: None,
            last_speed: None,
            last_fuel: None,
            run: None,
            run_no: 0,
            idle_reason: Reason::NoStart,
            start_u: start_u.unwrap_or(0.0),
            single_run: start_u.is_some(),
            done: false,
            rejected_samples: 0,
        }
    }

    pub fn params(&self) -> &Params {
        &self.p
    }

    pub fn rejected_samples(&self) -> u64 {
        self.rejected_samples
    }

    /// Current run's track and slots (diagnostics).
    pub fn run(&self) -> Option<(&Track, &[Slot])> {
        self.run.as_ref().map(|(t, s)| (t, s.as_slice()))
    }

    /// Push one sample. Samples of all inputs must arrive in
    /// non-decreasing time order (the replay merge order).
    pub fn push(&mut self, input: Input, t_ns: i64, v: f64, ok: bool, out: &mut Vec<Emit>) {
        if self.done {
            return;
        }
        // Note a boundary as soon as any input passes it; it is resolved on
        // the next SPEED sample (which provides the interpolated speed).
        while self.next_boundary < self.boundaries.len()
            && self.boundaries[self.next_boundary] <= t_ns
        {
            let b = self.boundaries[self.next_boundary];
            self.next_boundary += 1;
            if self.pending_boundary.is_some() {
                // two boundaries without a SPEED sample between them: the
                // first one cannot be resolved; keep the later one
                self.held_yaw.clear();
                self.held_break = None;
            }
            self.pending_boundary = Some(b);
        }
        let pending = self.pending_boundary;
        match input {
            Input::Speed => self.on_speed(t_ns, v, ok, out),
            Input::Yaw => {
                if let Some(b) = pending
                    && t_ns > b
                {
                    self.held_yaw.push((t_ns, v, ok));
                    return;
                }
                if let Some((tr, _)) = self.run.as_mut() {
                    tr.push_yaw(t_ns, v, ok);
                }
                self.after_track_update(out);
            }
            Input::Gear => {
                if ok && v == -1.0 {
                    self.discontinuity(t_ns, Reason::Reverse, pending, out);
                }
            }
            Input::Fuel => {
                if ok && v.is_finite() {
                    if let Some(f0) = self.last_fuel
                        && v - f0 > self.p.fuel_jump_l
                    {
                        self.discontinuity(t_ns, Reason::Reset, pending, out);
                    }
                    self.last_fuel = Some(v);
                }
            }
        }
    }

    fn discontinuity(&mut self, t: i64, reason: Reason, pending: Option<i64>, out: &mut Vec<Emit>) {
        match pending {
            // belongs to the run that starts at the pending boundary
            Some(b) if t > b => {
                if self.held_break.is_none() {
                    self.held_break = Some((t, reason));
                }
            }
            _ => self.break_run(t, reason, out),
        }
    }

    fn on_speed(&mut self, t: i64, v: f64, ok: bool, out: &mut Vec<Emit>) {
        if let Some((lt, _, _)) = self.last_speed
            && t <= lt
        {
            self.rejected_samples += 1;
            return;
        }
        // A boundary passed between the previous and this sample (or at
        // this sample) is processed now, with the interpolated speed.
        if let Some(b) = self.pending_boundary.take() {
            let vb = if b == t {
                ok.then_some(v)
            } else {
                match self.last_speed {
                    Some((lt, lv, lok))
                        if lok && ok && lt <= b && t - lt <= self.p.odo.max_step_ns =>
                    {
                        let f = (b - lt) as f64 / (t - lt) as f64;
                        Some(lv + f * (v - lv))
                    }
                    _ => None,
                }
            };
            self.at_boundary(b, vb, out);
            if b == t
                && let Some((tr, _)) = self.run.as_mut()
            {
                tr.seed_is_sample = true;
            }
            for (ty, ry, oky) in std::mem::take(&mut self.held_yaw) {
                if let Some((tr, _)) = self.run.as_mut() {
                    tr.push_yaw(ty, ry, oky);
                }
            }
            if let Some((tb, r)) = self.held_break.take() {
                self.break_run(tb, r, out);
            }
        }
        self.last_speed = Some((t, v, ok));
        let Some((track, _)) = self.run.as_mut() else {
            for s in 0..self.refs.len() {
                out.push(Emit::Point {
                    slot: s,
                    run: self.run_no,
                    point: CmpPoint::unavailable(t, 0.0, self.idle_reason),
                });
            }
            return;
        };
        if track.t0_ns == t {
            // boundary exactly at this sample: the seed point is the sample
            self.emit_points(out);
            return;
        }
        if track.pts.len() >= self.p.max_run_points {
            self.break_run(t, Reason::RunTooLong, out);
            return;
        }
        match track.push_speed(t, v, ok) {
            OdoStep::Advance { .. } | OdoStep::Start => {
                self.after_track_update(out);
                self.emit_points(out);
            }
            OdoStep::Rejected(r) => {
                self.rejected_samples += 1;
                let d = track.length();
                for s in 0..self.refs.len() {
                    out.push(Emit::Point {
                        slot: s,
                        run: self.run_no,
                        point: CmpPoint::unavailable(t, d, r),
                    });
                }
            }
            OdoStep::Break { reason, .. } => self.break_run(t, reason, out),
        }
    }

    fn at_boundary(&mut self, b: i64, vb: Option<f64>, out: &mut Vec<Emit>) {
        // end the active run at the boundary (a crossing)
        if self.run.is_some() {
            self.end_run(b, vb.map(|v| (b, v)), true, Reason::None, out);
            if self.single_run {
                self.done = true;
                return;
            }
        }
        let Some(v0) = vb else {
            self.idle_reason = Reason::Gap;
            return;
        };
        self.run_no += 1;
        let track = Track::new(&self.p, b, v0);
        let slots = self
            .refs
            .iter()
            .map(|r| Slot::new(r.clone(), self.start_u))
            .collect();
        self.run = Some((track, slots));
        out.push(Emit::RunStart {
            t_ns: b,
            run: self.run_no,
        });
    }

    fn after_track_update(&mut self, out: &mut Vec<Emit>) {
        let run_no = self.run_no;
        let p = &self.p;
        let Some((track, slots)) = self.run.as_mut() else {
            return;
        };
        for (si, slot) in slots.iter_mut().enumerate() {
            let before_pairs = slot.pairs.len();
            let before_outcomes = slot.outcomes.len();
            let accepted = slot.match_confirmed(track, p);
            for o in &slot.outcomes[before_outcomes..] {
                out.push(Emit::Match {
                    slot: si,
                    run: run_no,
                    outcome: *o,
                });
            }
            if accepted {
                let from_pair = slot.pairs[before_pairs - 1];
                if let Some(c) = correction(track, slot, si, from_pair.cur_m, p) {
                    out.push(Emit::Correction {
                        run: run_no,
                        correction: c,
                    });
                }
            }
        }
    }

    fn emit_points(&mut self, out: &mut Vec<Emit>) {
        let run_no = self.run_no;
        let Some((track, slots)) = self.run.as_ref() else {
            return;
        };
        let tp = *track.pts.last().expect("run has a point");
        for (si, slot) in slots.iter().enumerate() {
            out.push(Emit::Point {
                slot: si,
                run: run_no,
                point: slot.point(track, tp, &self.p),
            });
        }
    }

    fn break_run(&mut self, t: i64, reason: Reason, out: &mut Vec<Emit>) {
        if self.run.is_some() {
            self.end_run(t, None, false, reason, out);
            if self.single_run {
                self.done = true;
            }
        }
        self.idle_reason = reason;
    }

    fn end_run(
        &mut self,
        t: i64,
        end: Option<(i64, f64)>,
        crossing: bool,
        reason: Reason,
        out: &mut Vec<Emit>,
    ) {
        let run_no = self.run_no;
        let Some((mut track, mut slots)) = self.run.take() else {
            return;
        };
        let clean = reason == Reason::None;
        let mut end_pair = false;
        if clean {
            // A clean end (boundary or end of stream): the right edge of
            // the grid is now final, remaining anchors can be attempted.
            track.finish(end);
            if let Some(tp) = end.and_then(|_| track.pts.last().copied()) {
                for (si, slot) in slots.iter().enumerate() {
                    out.push(Emit::Point {
                        slot: si,
                        run: run_no,
                        point: slot.point(&track, tp, &self.p),
                    });
                }
            }
            for (si, slot) in slots.iter_mut().enumerate() {
                let before_pairs = slot.pairs.len();
                let before_outcomes = slot.outcomes.len();
                let mut accepted = slot.match_confirmed(&track, &self.p);
                let mut ended = false;
                if crossing && slot.reference.end_is_crossing && self.start_u == 0.0 {
                    ended = slot.try_end(track.length(), &self.p.anchors);
                    accepted |= ended;
                }
                end_pair |= ended;
                for o in &slot.outcomes[before_outcomes..] {
                    out.push(Emit::Match {
                        slot: si,
                        run: run_no,
                        outcome: *o,
                    });
                }
                if accepted {
                    let from = slot.pairs[before_pairs - 1].cur_m;
                    if let Some(c) = correction(&track, slot, si, from, &self.p) {
                        out.push(Emit::Correction {
                            run: run_no,
                            correction: c,
                        });
                    }
                }
            }
        }
        out.push(Emit::RunEnd {
            t_ns: t,
            run: run_no,
            reason,
            end_pair,
            pairs: slots.iter().map(|s| s.pairs.clone()).collect(),
        });
    }

    /// End of stream. `end_is_crossing`: the last sample is a crossing (the
    /// limiter-speed end-edge rule), so the run may close with an end pair.
    pub fn finish(&mut self, end_is_crossing: bool, out: &mut Vec<Emit>) {
        if self.done {
            return;
        }
        if self.run.is_some() {
            let t = self.last_speed.map_or(0, |s| s.0);
            self.end_run(t, None, end_is_crossing, Reason::None, out);
        }
        self.done = true;
    }
}

/// Recompute the slot's points from `from_m` to the newest track point.
fn correction(
    track: &Track,
    slot: &mut Slot,
    si: usize,
    from_m: f64,
    p: &Params,
) -> Option<Correction> {
    let i0 = track.index_at_d(from_m);
    let n = track.pts.len();
    if i0 >= n {
        return None;
    }
    let (i0, truncated) = if n - i0 > p.max_correction_points {
        (n - p.max_correction_points, true)
    } else {
        (i0, false)
    };
    // An interpolated seed point (index 0) is never emitted as a point.
    let i0 = if track.seed_is_sample { i0 } else { i0.max(1) };
    if i0 >= n {
        return None;
    }
    slot.revision += 1;
    let points: Vec<CmpPoint> = track.pts[i0..n]
        .iter()
        .map(|&tp| slot.point(track, tp, p))
        .collect();
    Some(Correction {
        slot: si,
        revision: slot.revision,
        t_from_ns: track.pts[i0].t_ns,
        t_to_ns: track.pts[n - 1].t_ns,
        truncated,
        points,
    })
}

/// Fold emitted events into the final per-slot series (points replaced by
/// later corrections of the same run). This is how both offline results and
/// the final state of a replay are defined. At a boundary that coincides
/// with a sample, the next run's start point replaces the previous run's
/// end point; use [`fold_run`] for one run's complete result.
pub fn fold(events: &[Emit], slots: usize) -> Vec<Vec<CmpPoint>> {
    fold_filtered(events, slots, None)
}

/// [`fold`] restricted to the events of one run (offline interval results).
pub fn fold_run(events: &[Emit], slots: usize, run: u32) -> Vec<Vec<CmpPoint>> {
    fold_filtered(events, slots, Some(run))
}

/// Run number of the first run that started at or after `t_ns`.
pub fn run_at(events: &[Emit], t_ns: i64) -> Option<u32> {
    events.iter().find_map(|e| match e {
        Emit::RunStart { t_ns: t, run } if *t >= t_ns => Some(*run),
        _ => None,
    })
}

fn fold_filtered(events: &[Emit], slots: usize, only: Option<u32>) -> Vec<Vec<CmpPoint>> {
    let mut outs: Vec<Vec<CmpPoint>> = vec![Vec::new(); slots];
    // newest applied revision per (run, slot): stale or repeated
    // corrections are ignored, so folding is idempotent and ordered
    let mut applied: std::collections::HashMap<(u32, usize), u32> =
        std::collections::HashMap::new();
    for e in events {
        match e {
            Emit::Point { slot, point, run } => {
                if only.is_some_and(|r| r != *run) {
                    continue;
                }
                let v = &mut outs[*slot];
                match v.last() {
                    Some(l) if l.t_ns == point.t_ns => {
                        let k = v.len() - 1;
                        v[k] = *point;
                    }
                    Some(l) if l.t_ns > point.t_ns => {} // out of order: ignored
                    _ => v.push(*point),
                }
            }
            Emit::Correction { run, correction: c } => {
                if only.is_some_and(|r| r != *run) {
                    continue;
                }
                let rev = applied.entry((*run, c.slot)).or_insert(0);
                if c.revision <= *rev {
                    continue;
                }
                *rev = c.revision;
                let v = &mut outs[c.slot];
                for p in &c.points {
                    let k = v.partition_point(|x| x.t_ns < p.t_ns);
                    if k < v.len() && v[k].t_ns == p.t_ns {
                        v[k] = *p;
                    }
                }
            }
            _ => {}
        }
    }
    outs
}

/// Final pairs of every ended run: `(run, pairs per slot)`.
pub fn final_pairs(events: &[Emit]) -> Vec<(u32, Vec<Vec<Pair>>)> {
    events
        .iter()
        .filter_map(|e| match e {
            Emit::RunEnd { run, pairs, .. } => Some((*run, pairs.clone())),
            _ => None,
        })
        .collect()
}

/// The input series of one comparison (borrowed).
#[derive(Clone, Copy, Debug)]
pub struct Streams<'a> {
    pub speed: &'a crate::series::Series,
    pub yaw: Option<&'a crate::series::Series>,
    pub gear: Option<&'a crate::series::Series>,
    pub fuel: Option<&'a crate::series::Series>,
}

/// Time-ordered merge of the inputs the comparator needs, for offline use
/// and replay: every sample with `t_from <= t <= t_to`. Ties are broken by
/// input order (speed, yaw, gear, fuel).
pub fn drive(cmp: &mut Comparator, s: Streams, t_from: i64, t_to: i64, out: &mut Vec<Emit>) {
    let srcs: [(Input, Option<&crate::series::Series>); 4] = [
        (Input::Speed, Some(s.speed)),
        (Input::Yaw, s.yaw),
        (Input::Gear, s.gear),
        (Input::Fuel, s.fuel),
    ];
    let mut idx: Vec<(usize, usize)> = srcs
        .iter()
        .map(|(_, s)| s.map_or((0, 0), |s| s.range(t_from, t_to)))
        .collect();
    loop {
        let mut best: Option<(usize, i64)> = None;
        for (k, (_, s)) in srcs.iter().enumerate() {
            let Some(s) = s else { continue };
            let (i, end) = idx[k];
            if i < end {
                let t = s.t_ns[i];
                if best.is_none_or(|(_, bt)| t < bt) {
                    best = Some((k, t));
                }
            }
        }
        let Some((k, t)) = best else { break };
        let s = srcs[k].1.expect("source present");
        let i = idx[k].0;
        idx[k].0 += 1;
        cmp.push(srcs[k].0, t, s.v[i], s.ok[i], out);
    }
}

/// Convenience: grid step re-export for reports.
pub const GRID_STEP_M: f64 = GRID_M;
