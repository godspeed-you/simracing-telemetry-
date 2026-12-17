//! Curvature on a distance grid (`curvature-1`).
//!
//! κ = yaw rate / speed at the yaw-rate timestamps, placed at the odometer
//! distance of that timestamp, then linearly interpolated onto a 2 m grid
//! and smoothed over 10 m. The grid is built incrementally: a cell is
//! *final* only when every input that can influence it has arrived, so a
//! causal consumer never sees a value that a later sample could change.
//! The stored samples are not modified; the grid is an analysis view.

/// Grid step (m).
pub const GRID_M: f64 = 2.0;
/// Smoothing window in cells (10 m).
pub const SMOOTH_CELLS: usize = 5;
/// Curvature is undefined at or below this speed (m/s).
pub const V_MIN: f64 = 5.0;
/// Curvature points further apart than this are not interpolated (m).
pub const MAX_POINT_GAP_M: f64 = 10.0;

#[derive(Clone, Copy, Debug)]
struct Pt {
    d: f64,
    k_sum: f64,
    n: u32,
}

impl Pt {
    fn k(&self) -> f64 {
        self.k_sum / f64::from(self.n)
    }
}

/// Incremental curvature grid.
#[derive(Clone, Debug, Default)]
pub struct CurvGrid {
    prev: Option<Pt>,
    last: Option<Pt>,
    seen_first: bool,
    /// Final raw (unsmoothed) cells; NaN = undefined.
    pub raw: Vec<f32>,
    /// Final smoothed cells; NaN = undefined.
    pub smooth: Vec<f32>,
    finished: bool,
    max_cells: usize,
}

impl CurvGrid {
    /// `max_cells` bounds memory (e.g. 100,000 cells = 200 km).
    pub fn new(max_cells: usize) -> CurvGrid {
        CurvGrid {
            max_cells,
            ..CurvGrid::default()
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Add a curvature point. Points must arrive with non-decreasing
    /// distance; equal distances are averaged (standstill collapse).
    fn push(&mut self, d: f64, k: f64) {
        if self.finished || !d.is_finite() || !k.is_finite() || d < 0.0 {
            return;
        }
        match self.last {
            Some(ref mut l) if d == l.d => {
                l.k_sum += k;
                l.n += 1;
                return;
            }
            Some(l) if d < l.d => return,
            _ => {}
        }
        // A strictly larger distance makes the cells before `last` final.
        if let Some(l) = self.last {
            self.finalize_raw_below(l.d, false);
        }
        self.prev = self.last;
        self.last = Some(Pt { d, k_sum: k, n: 1 });
        self.advance_smooth(false);
    }

    fn cell_value(&self, x: f64) -> f32 {
        match (self.prev, self.last) {
            (_, Some(l)) if x == l.d => l.k() as f32,
            (Some(p), Some(l)) if x >= p.d && x <= l.d => {
                if x == p.d {
                    return p.k() as f32;
                }
                if l.d - p.d > MAX_POINT_GAP_M {
                    return f32::NAN;
                }
                let f = (x - p.d) / (l.d - p.d);
                (p.k() + f * (l.k() - p.k())) as f32
            }
            _ => f32::NAN,
        }
    }

    /// Finalize raw cells with x < limit (x <= limit when `inclusive`).
    fn finalize_raw_below(&mut self, limit: f64, inclusive: bool) {
        loop {
            if self.raw.len() >= self.max_cells {
                return;
            }
            let x = self.raw.len() as f64 * GRID_M;
            if x > limit || (!inclusive && x == limit) {
                return;
            }
            // Cells before the first point stay undefined; cells between
            // `prev` and `last` are interpolated.
            let v = if !self.seen_first {
                f32::NAN
            } else {
                self.cell_value(x)
            };
            self.raw.push(v);
        }
    }

    fn advance_smooth(&mut self, at_end: bool) {
        let h = SMOOTH_CELLS / 2;
        let n = self.raw.len();
        while self.smooth.len() < n && (at_end || self.smooth.len() + h < n) {
            let i = self.smooth.len();
            let lo = i.saturating_sub(h);
            let hi = (i + h).min(n - 1);
            let mut s = 0.0f64;
            let mut c = 0usize;
            for &v in &self.raw[lo..=hi] {
                if v.is_finite() {
                    s += f64::from(v);
                    c += 1;
                }
            }
            // den = c / window > 0.5  <=>  2c > window
            let y = if 2 * c > SMOOTH_CELLS {
                (s / c as f64) as f32
            } else {
                f32::NAN
            };
            self.smooth.push(y);
        }
    }

    /// Mark that `prev`/`last` bracket logic may start: called once the
    /// first point exists (before that every cell is undefined).
    fn note_first(&mut self) {
        if !self.seen_first && self.last.is_some() {
            self.seen_first = true;
        }
    }

    /// Push variant used by callers: records the first point properly.
    pub fn add(&mut self, d: f64, k: f64) {
        let had = self.last.is_some();
        if !had {
            // Cells before the first point are undefined.
            if d.is_finite() && d >= 0.0 && k.is_finite() {
                self.finalize_raw_below(d, false);
            }
        }
        self.push(d, k);
        self.note_first();
    }

    /// The run ended at `length_m`: finalize all cells up to the end.
    pub fn finish(&mut self, length_m: f64) {
        if self.finished {
            return;
        }
        if let Some(l) = self.last {
            self.finalize_raw_below(l.d.min(length_m), true);
        }
        let end_cells = ((length_m.max(0.0) / GRID_M).floor() as usize + 1).min(self.max_cells);
        while self.raw.len() < end_cells {
            self.raw.push(f32::NAN);
        }
        self.finished = true;
        self.advance_smooth(true);
    }

    /// Number of final smoothed cells.
    pub fn final_cells(&self) -> usize {
        self.smooth.len()
    }
}

/// κ at a yaw-rate sample, or `None` where it is undefined.
pub fn kappa(yaw_rate: f64, speed: f64) -> Option<f64> {
    (speed > V_MIN && yaw_rate.is_finite() && speed.is_finite())
        .then(|| yaw_rate / speed)
        .and_then(crate::finite)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_and_finalizes_causally() {
        let mut g = CurvGrid::new(10_000);
        g.add(1.0, 0.01);
        assert!(g.raw.is_empty() || g.raw[0].is_nan());
        g.add(5.0, 0.05);
        // cells 0 (x=0) finalized as NaN, x=2,4 wait until a point beyond 5
        g.add(9.0, 0.09);
        assert!(g.raw[0].is_nan());
        assert!((g.raw[1] - 0.02).abs() < 1e-6);
        assert!((g.raw[2] - 0.04).abs() < 1e-6);
        g.finish(9.0);
        assert_eq!(g.raw.len(), 5);
        assert!((g.raw[4] - 0.08).abs() < 1e-6);
    }

    #[test]
    fn large_point_gaps_stay_undefined() {
        let mut g = CurvGrid::new(10_000);
        g.add(0.0, 0.01);
        g.add(40.0, 0.01);
        g.add(42.0, 0.01);
        assert!(g.raw[1].is_nan());
        assert!(g.raw[10].is_nan());
    }

    #[test]
    fn prefix_cells_do_not_change_when_more_points_arrive() {
        let mut a = CurvGrid::new(10_000);
        let mut b = CurvGrid::new(10_000);
        for i in 0..200 {
            let d = i as f64 * 3.7;
            let k = (d / 50.0).sin() * 0.01;
            a.add(d, k);
            b.add(d, k);
        }
        let snap = a.smooth.clone();
        for i in 200..400 {
            a.add(i as f64 * 3.7, 0.02);
        }
        assert_eq!(&a.smooth[..snap.len()], &snap[..]);
        assert_eq!(b.smooth, snap);
    }
}
