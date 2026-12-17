//! Position providers (ADR-0010 §4).
//!
//! * [`ChannelPositionSource`]: world-coordinate channels of a recorded
//!   session, mapped by an explicit per-source table ([`ChannelMap`]). Only
//!   the synthetic table exists: no production source carries validated
//!   world coordinates (SPEC-005). Speed/yaw dead reckoning, integrated
//!   distance and curvature alignment are never used as positions.
//! * [`SyntheticField`]: development/benchmark opponents moving along a
//!   synthetic geometry (never attached to a non-synthetic session).
//! * [`Continuity`]: discontinuity detection per vehicle.

use crate::geometry::{Geometry, Polyline, ProvenanceKind, SectionKind};
use crate::position::{PosQuality, VehiclePosition};
use std::sync::Arc;
use telemetry_core::sample::SampleValidity;
use telemetry_core::session::Session;

/// A position sample older than this is stale.
pub const STALE_NS: i64 = 1_000_000_000;
/// A source gap longer than this breaks continuity.
pub const GAP_NS: i64 = 1_000_000_000;
/// Invalid samples skipped back to the last valid one (bounded work).
pub const MAX_BACKTRACK: usize = 400;
/// Fastest plausible movement (m/s) plus a fixed allowance (m): larger
/// jumps are teleports/respawns.
pub const MAX_SPEED_MPS: f64 = 120.0;
pub const JUMP_ALLOWANCE_M: f64 = 25.0;

/// Explicit mapping of a source's channels to position roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelMap {
    pub name: &'static str,
    pub coordinate_system: &'static str,
    pub x: &'static str,
    pub y: &'static str,
    pub heading: Option<&'static str>,
    pub quality: PosQuality,
    /// Only for sessions marked synthetic in the catalog.
    pub requires_synthetic: bool,
}

/// Synthetic world coordinates written by `simtel synth-ld --profile laps`.
pub const SYNTHETIC_CHANNELS: ChannelMap = ChannelMap {
    name: "synthetic-channels-1",
    coordinate_system: SYNTHETIC_CS,
    x: "motec.SIM_POS_X",
    y: "motec.SIM_POS_Y",
    heading: Some("motec.SIM_HEADING"),
    quality: PosQuality::Synthetic,
    requires_synthetic: true,
};

pub const SYNTHETIC_CS: &str = "simtel-synthetic-xy-1";

/// Every known mapping. Native AC EVO coordinates are added only after
/// validation (SPEC-005).
pub const CHANNEL_MAPS: &[ChannelMap] = &[SYNTHETIC_CHANNELS];

/// Why a session has no position source.
pub const NO_POSITION_SOURCE: &str =
    "This recording contains no world coordinates or verified track-position channel.";

/// Latest-sample-at-or-before lookup of world-coordinate channels.
#[derive(Clone, Debug)]
pub struct ChannelPositionSource {
    pub map: ChannelMap,
    session: Arc<Session>,
    x: usize,
    y: usize,
    heading: Option<usize>,
}

impl ChannelPositionSource {
    /// The first mapping whose channels exist in `session` (and whose
    /// synthetic requirement matches).
    pub fn find(session: &Arc<Session>) -> Option<ChannelPositionSource> {
        let idx = |id: &str| session.channels.iter().position(|c| c.descriptor.id == id);
        CHANNEL_MAPS.iter().find_map(|m| {
            if m.requires_synthetic && !session.meta.source.synthetic {
                return None;
            }
            Some(ChannelPositionSource {
                map: *m,
                session: session.clone(),
                x: idx(m.x)?,
                y: idx(m.y)?,
                heading: m.heading.and_then(idx),
            })
        })
    }

    /// Newest valid sample of channel `c` at or before `t_ns`.
    fn latest(&self, c: usize, t_ns: i64) -> Option<(i64, f64)> {
        let ch = &self.session.channels[c];
        let n = ch.len();
        let mut i = ch.timestamps.first_at_or_after(t_ns.saturating_add(1), n);
        // invalid samples (dropouts) are skipped back to the newest valid
        // one, bounded; it is then reported with its age (stale after
        // STALE_NS). Never a value after t.
        for _ in 0..MAX_BACKTRACK {
            if i == 0 {
                return None;
            }
            i -= 1;
            if let (Some(t), Some((v, SampleValidity::Valid))) = (ch.timestamps.at(i), ch.value(i))
                && v.is_finite()
            {
                return Some((t, v));
            }
        }
        None
    }

    /// The own vehicle (id 0) at `t_ns`; no future sample is used.
    pub fn sample(&self, t_ns: i64) -> VehiclePosition {
        let mut v = VehiclePosition {
            id: 0,
            xy: None,
            heading: None,
            progress: None,
            race_pos: None,
            in_pit: None,
            age_ms: 0,
            stale: false,
            discontinuity: false,
            quality: self.map.quality,
        };
        let (Some((tx, x)), Some((ty, y))) = (self.latest(self.x, t_ns), self.latest(self.y, t_ns))
        else {
            v.quality = PosQuality::Unavailable;
            return v;
        };
        let age = t_ns - tx.min(ty);
        v.xy = Some([x as f32, y as f32]);
        v.age_ms = u32::try_from(age.max(0) / 1_000_000).unwrap_or(u32::MAX);
        v.stale = age > STALE_NS;
        v.heading = self
            .heading
            .and_then(|h| self.latest(h, t_ns))
            .filter(|(th, _)| t_ns - th <= STALE_NS)
            .map(|(_, h)| h as f32);
        v
    }
}

/// Per-vehicle continuity: the first sample, gaps and implausible jumps
/// are discontinuities.
#[derive(Clone, Debug, Default)]
pub struct Continuity {
    last: Vec<Option<(i64, [f32; 2])>>,
}

impl Continuity {
    pub fn reset(&mut self) {
        self.last.clear();
    }

    /// Whether `(t_ns, xy)` of vehicle `id` continues its previous sample.
    pub fn is_discontinuous(&mut self, id: u8, t_ns: i64, xy: Option<[f32; 2]>) -> bool {
        let k = usize::from(id);
        if self.last.len() <= k {
            self.last.resize(k + 1, None);
        }
        let Some(p) = xy else {
            self.last[k] = None;
            return true;
        };
        let disc = match self.last[k] {
            None => true,
            Some((t0, q)) => {
                let dt = t_ns - t0;
                if !(0..=GAP_NS).contains(&dt) {
                    true
                } else {
                    let d = f64::from(p[0] - q[0]).hypot(f64::from(p[1] - q[1]));
                    d > MAX_SPEED_MPS * dt as f64 * 1e-9 + JUMP_ALLOWANCE_M
                }
            }
        };
        self.last[k] = Some((t_ns, p));
        disc
    }
}

/// Synthetic opponents for development and benchmarks: N-1 vehicles at
/// deterministic speeds along the racing section of a synthetic geometry.
#[derive(Clone, Debug)]
pub struct SyntheticField {
    line: Polyline,
    cars: Vec<(f64, f64)>,
}

impl SyntheticField {
    /// `None` unless the geometry is synthetic and has a racing section.
    pub fn new(g: &Geometry, vehicles: usize) -> Option<SyntheticField> {
        if g.provenance.kind != ProvenanceKind::Synthetic || vehicles < 2 {
            return None;
        }
        let sec = g.sections.iter().find(|s| s.kind == SectionKind::Racing)?;
        let line = Polyline::new(sec);
        let len = line.length();
        let n = vehicles.min(crate::position::MAX_VEHICLES) - 1;
        let cars = (0..n)
            .map(|k| {
                let k = k as f64;
                // spread around the lap, speeds 38..52 m/s
                (
                    (k * 0.618_033_988_75).fract() * len,
                    38.0 + (k * 7.3) % 14.0,
                )
            })
            .collect();
        Some(SyntheticField { line, cars })
    }

    /// Opponents (ids 1..) at replay time `t_ns`, with race positions among
    /// themselves by distance covered.
    pub fn sample(&self, t_ns: i64) -> Vec<VehiclePosition> {
        let t = t_ns as f64 * 1e-9;
        let dist: Vec<f64> = self
            .cars
            .iter()
            .map(|(s0, v)| s0 + v * t.max(0.0))
            .collect();
        let mut order: Vec<usize> = (0..dist.len()).collect();
        order.sort_by(|a, b| dist[*b].total_cmp(&dist[*a]));
        let mut pos = vec![0u8; dist.len()];
        for (rank, k) in order.into_iter().enumerate() {
            pos[k] = (rank + 1).min(255) as u8;
        }
        dist.iter()
            .enumerate()
            .map(|(k, d)| {
                let (p, h) = self.line.at(*d);
                VehiclePosition {
                    id: (k + 1) as u8,
                    xy: Some([p[0] as f32, p[1] as f32]),
                    heading: Some(h as f32),
                    progress: None,
                    race_pos: Some(pos[k]),
                    in_pit: None,
                    age_ms: 0,
                    stale: false,
                    discontinuity: false,
                    quality: PosQuality::Synthetic,
                }
            })
            .collect()
    }
}
