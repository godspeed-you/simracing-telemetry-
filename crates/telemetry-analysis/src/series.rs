//! Native sample series used by the algorithms.
//!
//! A [`Series`] holds one channel's native timestamps (ns), engineering
//! values and per-sample validity. It is built from a stored channel
//! without resampling; values that are not finite are invalid.

use telemetry_core::sample::{ChannelData, SampleValidity};

/// One channel's native samples.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub t_ns: Vec<i64>,
    pub v: Vec<f64>,
    pub ok: Vec<bool>,
}

impl Series {
    pub fn new(t_ns: Vec<i64>, v: Vec<f64>) -> Series {
        let ok = v.iter().map(|x| x.is_finite()).collect();
        Series { t_ns, v, ok }
    }

    /// Engineering values in the source unit (`si = false`) or converted to
    /// SI (`si = true`, requires a resolved unit). Samples whose conversion
    /// is not finite or whose validity is not `Valid` are invalid.
    pub fn from_channel(ch: &ChannelData, si: bool) -> Option<Series> {
        if si && ch.descriptor.unit.is_none() {
            return None;
        }
        let n = ch.len();
        let mut s = Series {
            t_ns: Vec::with_capacity(n),
            v: Vec::with_capacity(n),
            ok: Vec::with_capacity(n),
        };
        for i in 0..n {
            let t = ch.timestamps.at(i)?;
            let (x, q) = if si { ch.si_value(i)? } else { ch.value(i)? };
            s.t_ns.push(t);
            let good = q == SampleValidity::Valid && x.is_finite();
            s.v.push(if good { x } else { f64::NAN });
            s.ok.push(good);
        }
        Some(s)
    }

    pub fn len(&self) -> usize {
        self.t_ns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.t_ns.is_empty()
    }

    /// Index range `[a, b)` of samples with `t0 <= t <= t1`.
    pub fn range(&self, t0: i64, t1: i64) -> (usize, usize) {
        let a = self.t_ns.partition_point(|&t| t < t0);
        let b = self.t_ns.partition_point(|&t| t <= t1);
        (a, b.max(a))
    }

    /// Copy of the samples with `t0 <= t <= t1`.
    pub fn window(&self, t0: i64, t1: i64) -> Series {
        let (a, b) = self.range(t0, t1);
        Series {
            t_ns: self.t_ns[a..b].to_vec(),
            v: self.v[a..b].to_vec(),
            ok: self.ok[a..b].to_vec(),
        }
    }

    /// Linear interpolation at `t` between the two bracketing samples if
    /// both are valid and at most `max_step_ns` apart. Exact sample times
    /// return the sample. Never extrapolates.
    pub fn at(&self, t: i64, max_step_ns: i64) -> Option<f64> {
        let i = self.t_ns.partition_point(|&x| x < t);
        if i < self.len() && self.t_ns[i] == t {
            return self.ok[i].then_some(self.v[i]);
        }
        if i == 0 || i >= self.len() {
            return None;
        }
        let (t0, t1) = (self.t_ns[i - 1], self.t_ns[i]);
        if !(self.ok[i - 1] && self.ok[i]) || t1 - t0 > max_step_ns || t1 <= t0 {
            return None;
        }
        let f = (t - t0) as f64 / (t1 - t0) as f64;
        crate::finite(self.v[i - 1] + f * (self.v[i] - self.v[i - 1]))
    }

    /// Most recent valid sample at or before `t` within `ttl_ns`
    /// (sample-and-hold for discrete channels).
    pub fn hold(&self, t: i64, ttl_ns: i64) -> Option<f64> {
        let i = self.t_ns.partition_point(|&x| x <= t);
        (0..i)
            .rev()
            .take(4)
            .find(|&k| self.ok[k])
            .filter(|&k| t - self.t_ns[k] <= ttl_ns)
            .map(|k| self.v[k])
    }
}
