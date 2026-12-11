//! Reference laps: the precomputed side of a comparison (ADR-0005 §5).
//!
//! A reference is built from one interval of a stored session with the
//! same [`Track`](crate::align::Track) machinery as the current run, so
//! both sides use identical odometer, curvature and anchor rules. It keeps
//! native samples only (no resampling) plus the derived odometer, grid and
//! anchors. Memory is accounted and bounded (≤ 2 MiB by default).

use crate::Reason;
use crate::align::{Params, Track};
use crate::anchors::Anchor;
use crate::odometer::{OdoStep, UnknownSpan};
use crate::roles::Role;
use crate::series::Series;
use serde::{Deserialize, Serialize};

/// Default budget per loaded reference (SPEC-003 §6).
pub const MAX_REFERENCE_BYTES: usize = 2 * 1024 * 1024;

/// Native samples of one trace channel inside the reference interval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RefTrace {
    pub role: Role,
    /// Time since the start boundary (µs).
    pub t_rel_us: Vec<u32>,
    /// Value in the role's unit; NaN = invalid sample.
    pub v: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReferenceLap {
    pub length_m: f64,
    pub duration_ns: i64,
    /// SPEED points (with the interpolated boundary points) relative to the
    /// start boundary.
    pub t_rel_ns: Vec<i64>,
    pub d_m: Vec<f64>,
    pub v: Vec<f32>,
    /// Final smoothed curvature grid (2 m).
    pub smooth: Vec<f32>,
    pub anchors: Vec<Anchor>,
    pub end_is_crossing: bool,
    pub bridged: Vec<UnknownSpan>,
    pub traces: Vec<RefTrace>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BuildError {
    /// SPEED missing or no valid speed at a boundary.
    NoSpeed,
    /// Reset, reverse or gap inside the interval.
    Discontinuity { t_ns: i64, reason: Reason },
    /// Interval empty or shorter than 100 m.
    TooShort,
    /// Arrays exceed the budget (never silently down-sampled).
    TooLarge { bytes: usize, limit: usize },
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::NoSpeed => f.write_str("no valid speed at the interval boundaries"),
            BuildError::Discontinuity { t_ns, reason } => write!(
                f,
                "discontinuity at {:.3} s: {}",
                *t_ns as f64 * 1e-9,
                reason.text()
            ),
            BuildError::TooShort => f.write_str("interval too short for a reference"),
            BuildError::TooLarge { bytes, limit } => write!(
                f,
                "reference arrays need {bytes} bytes, limit {limit}; rejected (no down-sampling)"
            ),
        }
    }
}

/// Inputs of a reference or comparison run.
#[derive(Clone, Copy, Debug, Default)]
pub struct RunInputs<'a> {
    pub speed: Option<&'a Series>,
    pub yaw: Option<&'a Series>,
    pub gear: Option<&'a Series>,
    pub fuel: Option<&'a Series>,
    pub traces: &'a [(Role, &'a Series)],
}

impl ReferenceLap {
    /// Build from the interval `[t0, t1]`. Fails on a reset, reverse gear
    /// or an unbridged gap inside the interval.
    pub fn build(
        inp: &RunInputs<'_>,
        t0: i64,
        t1: i64,
        end_is_crossing: bool,
        p: &Params,
        limit_bytes: usize,
    ) -> Result<ReferenceLap, BuildError> {
        let speed = inp.speed.ok_or(BuildError::NoSpeed)?;
        if t1 <= t0 {
            return Err(BuildError::TooShort);
        }
        let v0 = speed.at(t0, p.odo.max_step_ns).ok_or(BuildError::NoSpeed)?;
        let v1 = speed.at(t1, p.odo.max_step_ns).ok_or(BuildError::NoSpeed)?;
        if let Some(g) = inp.gear {
            let (a, b) = g.range(t0, t1);
            if let Some(i) = (a..b).find(|&i| g.ok[i] && g.v[i] == -1.0) {
                return Err(BuildError::Discontinuity {
                    t_ns: g.t_ns[i],
                    reason: Reason::Reverse,
                });
            }
        }
        if let Some(f) = inp.fuel {
            let (a, b) = f.range(t0, t1);
            let mut last: Option<f64> = None;
            for i in a..b {
                if f.ok[i] {
                    if let Some(l) = last
                        && f.v[i] - l > p.fuel_jump_l
                    {
                        return Err(BuildError::Discontinuity {
                            t_ns: f.t_ns[i],
                            reason: Reason::Reset,
                        });
                    }
                    last = Some(f.v[i]);
                }
            }
        }
        let mut tr = Track::new(p, t0, v0);
        let (sa, sb) = speed.range(t0, t1);
        let (ya, yb) = inp.yaw.map_or((0, 0), |y| y.range(t0, t1));
        let mut yi = ya;
        for i in sa..sb {
            let t = speed.t_ns[i];
            if let Some(y) = inp.yaw {
                while yi < yb && y.t_ns[yi] <= t {
                    tr.push_yaw(y.t_ns[yi], y.v[yi], y.ok[yi]);
                    yi += 1;
                }
            }
            if t == t0 || t == t1 {
                continue; // the boundary points are added explicitly
            }
            match tr.push_speed(t, speed.v[i], speed.ok[i]) {
                OdoStep::Break { reason, .. } => {
                    return Err(BuildError::Discontinuity { t_ns: t, reason });
                }
                OdoStep::Rejected(Reason::InvalidTime) => {
                    return Err(BuildError::Discontinuity {
                        t_ns: t,
                        reason: Reason::InvalidTime,
                    });
                }
                _ => {}
            }
        }
        if let Some(y) = inp.yaw {
            while yi < yb {
                tr.push_yaw(y.t_ns[yi], y.v[yi], y.ok[yi]);
                yi += 1;
            }
        }
        tr.finish(Some((t1, v1)));
        let length = tr.length();
        if length < 100.0 || tr.pts.len() < 3 {
            return Err(BuildError::TooShort);
        }
        let traces = inp
            .traces
            .iter()
            .map(|(role, s)| {
                let (a, b) = s.range(t0, t1);
                RefTrace {
                    role: *role,
                    t_rel_us: s.t_ns[a..b]
                        .iter()
                        .map(|&t| ((t - t0) / 1000).clamp(0, i64::from(u32::MAX)) as u32)
                        .collect(),
                    v: (a..b)
                        .map(|i| if s.ok[i] { s.v[i] as f32 } else { f32::NAN })
                        .collect(),
                }
            })
            .collect();
        let r = ReferenceLap {
            length_m: length,
            duration_ns: t1 - t0,
            t_rel_ns: tr.pts.iter().map(|x| x.t_ns - t0).collect(),
            d_m: tr.pts.iter().map(|x| x.d).collect(),
            v: tr.pts.iter().map(|x| x.v as f32).collect(),
            smooth: tr.grid.smooth.clone(),
            anchors: tr.finder.anchors.clone(),
            end_is_crossing,
            bridged: tr.bridged.clone(),
            traces,
        };
        let bytes = r.bytes();
        if bytes > limit_bytes {
            return Err(BuildError::TooLarge {
                bytes,
                limit: limit_bytes,
            });
        }
        Ok(r)
    }

    /// Bytes held by the arrays (the accounted budget).
    pub fn bytes(&self) -> usize {
        self.t_rel_ns.len() * 8
            + self.d_m.len() * 8
            + self.v.len() * 4
            + self.smooth.len() * 4
            + self.anchors.len() * std::mem::size_of::<Anchor>()
            + self.bridged.len() * std::mem::size_of::<UnknownSpan>()
            + self
                .traces
                .iter()
                .map(|t| t.t_rel_us.len() * 4 + t.v.len() * 4)
                .sum::<usize>()
    }

    /// Reference time (s since the start boundary) at which the reference
    /// first reached progress `u`. Withheld on a stationary plateau
    /// (ADR-0006: no arbitrary crossing is chosen).
    pub fn time_at(&self, u: f64) -> Result<f64, Reason> {
        if !(u.is_finite() && u >= 0.0) || u > self.length_m {
            return Err(Reason::BeyondReference);
        }
        let d = &self.d_m;
        let lo = d.partition_point(|&x| x < u - 0.05);
        let hi = d.partition_point(|&x| x <= u + 0.05);
        if hi > lo + 1 && self.t_rel_ns[hi - 1] - self.t_rel_ns[lo] > 200_000_000 {
            return Err(Reason::ReferenceStationary);
        }
        let i = d.partition_point(|&x| x < u);
        if i == 0 {
            return Ok(self.t_rel_ns[0] as f64 * 1e-9);
        }
        if i >= d.len() {
            return Err(Reason::BeyondReference);
        }
        let (d0, d1) = (d[i - 1], d[i]);
        let (t0, t1) = (self.t_rel_ns[i - 1] as f64, self.t_rel_ns[i] as f64);
        let t = if d1 > d0 {
            t0 + (u - d0) / (d1 - d0) * (t1 - t0)
        } else {
            t1
        };
        crate::finite(t * 1e-9).ok_or(Reason::BeyondReference)
    }

    /// Reference speed at progress `u` (linear between native samples).
    pub fn speed_at(&self, u: f64) -> Option<f64> {
        let d = &self.d_m;
        if !(u.is_finite() && u >= 0.0) || u > self.length_m || d.is_empty() {
            return None;
        }
        let i = d.partition_point(|&x| x < u);
        if i == 0 {
            return Some(f64::from(self.v[0]));
        }
        if i >= d.len() {
            return None;
        }
        let (d0, d1) = (d[i - 1], d[i]);
        let (v0, v1) = (f64::from(self.v[i - 1]), f64::from(self.v[i]));
        let v = if d1 > d0 {
            v0 + (u - d0) / (d1 - d0) * (v1 - v0)
        } else {
            v1
        };
        crate::finite(v)
    }

    /// Reference progress at time `t_rel` (s since start), for traces.
    pub fn d_at_time(&self, t_rel_ns: i64) -> Option<f64> {
        let t = &self.t_rel_ns;
        let i = t.partition_point(|&x| x < t_rel_ns);
        if i < t.len() && t[i] == t_rel_ns {
            return Some(self.d_m[i]);
        }
        if i == 0 || i >= t.len() {
            return None;
        }
        let f = (t_rel_ns - t[i - 1]) as f64 / (t[i] - t[i - 1]) as f64;
        crate::finite(self.d_m[i - 1] + f * (self.d_m[i] - self.d_m[i - 1]))
    }

    pub fn trace(&self, role: Role) -> Option<&RefTrace> {
        self.traces.iter().find(|t| t.role == role)
    }

    /// Compact binary encoding for the derived cache (pure; the storage
    /// layer adds the checksummed container).
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(self.bytes() + 256);
        o.extend_from_slice(b"REFLAP01");
        put_f64(&mut o, self.length_m);
        put_i64(&mut o, self.duration_ns);
        o.push(u8::from(self.end_is_crossing));
        put_u32(&mut o, self.t_rel_ns.len() as u32);
        for &x in &self.t_rel_ns {
            put_i64(&mut o, x);
        }
        for &x in &self.d_m {
            put_f64(&mut o, x);
        }
        for &x in &self.v {
            o.extend_from_slice(&x.to_le_bytes());
        }
        put_u32(&mut o, self.smooth.len() as u32);
        for &x in &self.smooth {
            o.extend_from_slice(&x.to_le_bytes());
        }
        put_u32(&mut o, self.anchors.len() as u32);
        for a in &self.anchors {
            put_u32(&mut o, a.cell as u32);
            o.push(a.sign as u8);
            o.extend_from_slice(&a.peak.to_le_bytes());
            put_u32(&mut o, a.region_end as u32);
        }
        put_u32(&mut o, self.bridged.len() as u32);
        for b in &self.bridged {
            put_i64(&mut o, b.t_from_ns);
            put_i64(&mut o, b.t_to_ns);
            put_f64(&mut o, b.d_from_m);
            put_f64(&mut o, b.estimate_m);
        }
        put_u32(&mut o, self.traces.len() as u32);
        for t in &self.traces {
            o.push(t.role as u8);
            put_u32(&mut o, t.t_rel_us.len() as u32);
            for &x in &t.t_rel_us {
                put_u32(&mut o, x);
            }
            for &x in &t.v {
                o.extend_from_slice(&x.to_le_bytes());
            }
        }
        o
    }

    /// Decode [`Self::encode`] output, validating every length against the
    /// buffer before allocating.
    pub fn decode(b: &[u8]) -> Option<ReferenceLap> {
        let mut r = Reader { b, i: 0 };
        if r.take(8)? != b"REFLAP01" {
            return None;
        }
        let length_m = r.f64()?;
        let duration_ns = r.i64()?;
        let end_is_crossing = r.u8()? != 0;
        let n = r.len(8 + 8 + 4)?;
        let t_rel_ns = (0..n).map(|_| r.i64()).collect::<Option<Vec<_>>>()?;
        let d_m = (0..n).map(|_| r.f64()).collect::<Option<Vec<_>>>()?;
        let v = (0..n).map(|_| r.f32()).collect::<Option<Vec<_>>>()?;
        let ns = r.len(4)?;
        let smooth = (0..ns).map(|_| r.f32()).collect::<Option<Vec<_>>>()?;
        let na = r.len(13)?;
        let mut anchors = Vec::with_capacity(na);
        for _ in 0..na {
            let cell = r.u32()? as usize;
            let sign = r.u8()? as i8;
            let peak = r.f32()?;
            let region_end = r.u32()? as usize;
            anchors.push(Anchor {
                cell,
                pos_m: cell as f64 * crate::curvature::GRID_M,
                sign,
                peak,
                region_end,
            });
        }
        let nb = r.len(32)?;
        let mut bridged = Vec::with_capacity(nb);
        for _ in 0..nb {
            bridged.push(UnknownSpan {
                t_from_ns: r.i64()?,
                t_to_ns: r.i64()?,
                d_from_m: r.f64()?,
                estimate_m: r.f64()?,
            });
        }
        let nt = r.len(5)?;
        let mut traces = Vec::with_capacity(nt);
        for _ in 0..nt {
            let role = *Role::ALL.get(r.u8()? as usize)?;
            let m = r.len(8)?;
            let t_rel_us = (0..m).map(|_| r.u32()).collect::<Option<Vec<_>>>()?;
            let v = (0..m).map(|_| r.f32()).collect::<Option<Vec<_>>>()?;
            traces.push(RefTrace { role, t_rel_us, v });
        }
        (r.i == b.len()).then_some(ReferenceLap {
            length_m,
            duration_ns,
            t_rel_ns,
            d_m,
            v,
            smooth,
            anchors,
            end_is_crossing,
            bridged,
            traces,
        })
    }
}

fn put_u32(o: &mut Vec<u8>, x: u32) {
    o.extend_from_slice(&x.to_le_bytes());
}
fn put_i64(o: &mut Vec<u8>, x: i64) {
    o.extend_from_slice(&x.to_le_bytes());
}
fn put_f64(o: &mut Vec<u8>, x: f64) {
    o.extend_from_slice(&x.to_le_bytes());
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i.checked_add(n)?)?;
        self.i += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    /// A count whose elements need at least `elem` bytes each.
    fn len(&mut self, elem: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n.checked_mul(elem)? <= self.b.len() - self.i).then_some(n)
    }
}
