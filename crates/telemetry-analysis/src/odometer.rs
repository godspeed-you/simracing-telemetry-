//! Gap-aware trapezoid odometer on native SPEED samples (`odometer-1`).
//!
//! Travelled distance along the driven path, integrated from a speed
//! magnitude. It is an approximate odometer, never a track position
//! (constraint D8). Steps longer than `max_step_ns` are either bridged
//! linearly as an *estimate* (up to `max_bridge_ns`, recorded as an
//! unknown span) or are a discontinuity.

use crate::Reason;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OdoParams {
    /// Longest step integrated as measured (default 0.1 s).
    pub max_step_ns: i64,
    /// Longest missing span bridged linearly as an estimate (default 1 s).
    pub max_bridge_ns: i64,
    /// Below this speed a sample counts as stationary (default 0.5 m/s).
    pub stop_mps: f64,
}

impl Default for OdoParams {
    fn default() -> Self {
        OdoParams {
            max_step_ns: 100_000_000,
            max_bridge_ns: 1_000_000_000,
            stop_mps: 0.5,
        }
    }
}

/// A bridged span: distance there is an estimate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnknownSpan {
    pub t_from_ns: i64,
    pub t_to_ns: i64,
    pub d_from_m: f64,
    pub estimate_m: f64,
}

/// Result of pushing one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OdoStep {
    /// First valid sample; distance 0.
    Start,
    /// Distance advanced; `bridged` is set when the step was an estimate.
    Advance { bridged: Option<UnknownSpan> },
    /// The sample was not used (invalid value or non-increasing time).
    Rejected(Reason),
    /// Missing span longer than the bridging limit: the odometer cannot
    /// continue this run.
    Break { reason: Reason, t_from_ns: i64 },
}

#[derive(Clone, Debug)]
pub struct Odometer {
    p: OdoParams,
    last_valid: Option<(i64, f64)>,
    last_t: Option<i64>,
    d: f64,
}

impl Odometer {
    pub fn new(p: OdoParams) -> Odometer {
        Odometer {
            p,
            last_valid: None,
            last_t: None,
            d: 0.0,
        }
    }

    /// Start at a boundary that lies between samples: the boundary point
    /// `(t, v)` becomes the first point (distance 0).
    pub fn seed(&mut self, t_ns: i64, v: f64) {
        self.last_valid = Some((t_ns, v));
        self.last_t = Some(t_ns);
        self.d = 0.0;
    }

    pub fn distance(&self) -> f64 {
        self.d
    }

    pub fn params(&self) -> OdoParams {
        self.p
    }

    pub fn push(&mut self, t_ns: i64, v: f64, ok: bool) -> OdoStep {
        if let Some(lt) = self.last_t
            && t_ns <= lt
        {
            return OdoStep::Rejected(Reason::InvalidTime);
        }
        self.last_t = Some(t_ns);
        if !ok || !v.is_finite() || v < 0.0 {
            return OdoStep::Rejected(Reason::InvalidSample);
        }
        let Some((t0, v0)) = self.last_valid else {
            self.last_valid = Some((t_ns, v));
            self.d = 0.0;
            return OdoStep::Start;
        };
        let dt = t_ns - t0;
        if dt > self.p.max_bridge_ns {
            self.last_valid = None;
            return OdoStep::Break {
                reason: Reason::Gap,
                t_from_ns: t0,
            };
        }
        let inc = 0.5 * (v + v0) * (dt as f64 * 1e-9);
        let from = self.d;
        self.d += inc;
        self.last_valid = Some((t_ns, v));
        let bridged = (dt > self.p.max_step_ns).then_some(UnknownSpan {
            t_from_ns: t0,
            t_to_ns: t_ns,
            d_from_m: from,
            estimate_m: inc,
        });
        OdoStep::Advance { bridged }
    }
}

/// Batch odometer over a series window (used by interval facts and the
/// reference builder). Returns cumulative distance per input sample (NaN
/// for rejected samples), bridged spans and the first break, if any.
pub fn integrate(
    t_ns: &[i64],
    v: &[f64],
    ok: &[bool],
    p: OdoParams,
) -> (Vec<f64>, Vec<UnknownSpan>, Vec<(i64, Reason)>) {
    let mut o = Odometer::new(p);
    let mut d = Vec::with_capacity(t_ns.len());
    let mut spans = Vec::new();
    let mut breaks = Vec::new();
    let mut offset = 0.0;
    for i in 0..t_ns.len() {
        match o.push(t_ns[i], v[i], ok[i]) {
            OdoStep::Start => d.push(offset + o.distance()),
            OdoStep::Advance { bridged } => {
                if let Some(mut s) = bridged {
                    s.d_from_m += offset;
                    spans.push(s);
                }
                d.push(offset + o.distance());
            }
            OdoStep::Rejected(_) => d.push(f64::NAN),
            OdoStep::Break { reason, .. } => {
                // Continue counting after the break for interval facts,
                // but record it: distance across the break is unknown.
                breaks.push((t_ns[i], reason));
                offset += o.distance();
                o = Odometer::new(p);
                o.push(t_ns[i], v[i], ok[i]);
                d.push(offset);
            }
        }
    }
    (d, spans, breaks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trapezoid_constant_speed() {
        let mut o = Odometer::new(OdoParams::default());
        let step = 16_666_667;
        assert_eq!(o.push(0, 10.0, true), OdoStep::Start);
        for i in 1..=60 {
            assert!(matches!(
                o.push(i * step, 10.0, true),
                OdoStep::Advance { bridged: None }
            ));
        }
        assert!((o.distance() - 10.0 * 60.0 * step as f64 * 1e-9).abs() < 1e-9);
    }

    #[test]
    fn gaps_bridge_or_break_and_time_must_increase() {
        let mut o = Odometer::new(OdoParams::default());
        o.push(0, 10.0, true);
        assert_eq!(
            o.push(0, 10.0, true),
            OdoStep::Rejected(Reason::InvalidTime)
        );
        assert_eq!(
            o.push(-5, 10.0, true),
            OdoStep::Rejected(Reason::InvalidTime)
        );
        assert_eq!(
            o.push(10_000_000, f64::NAN, true),
            OdoStep::Rejected(Reason::InvalidSample)
        );
        assert_eq!(
            o.push(20_000_000, -1.0, true),
            OdoStep::Rejected(Reason::InvalidSample)
        );
        match o.push(500_000_000, 10.0, true) {
            OdoStep::Advance { bridged: Some(s) } => assert!((s.estimate_m - 5.0).abs() < 1e-9),
            x => panic!("{x:?}"),
        }
        assert!(matches!(
            o.push(1_600_000_000, 10.0, true),
            OdoStep::Break { .. }
        ));
    }
}
