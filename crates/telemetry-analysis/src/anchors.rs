//! Curvature anchors (`anchors-1`): detection, refinement and matching
//! guards. Port of the research locator (`research/simref/align.py`) with
//! the predeclared guards of ADR-0006 §2.

use crate::curvature::GRID_M;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnchorParams {
    /// Minimum |κ| of a corner region (1/m).
    pub k_min: f64,
    /// Skip after a region (m).
    pub sep_m: f64,
    /// Locator: centroid of cells >= `core_frac` of the peak.
    pub core_frac: f64,
    /// Use the superseded plateau-centre locator (negative control only).
    pub plateau_locator: bool,
    /// Half window of the correlation (m).
    pub win_m: f64,
    /// Maximum refinement shift (m).
    pub shift_m: f64,
    /// Search tolerance around the predicted position (m).
    pub tol_m: f64,
    /// Minimum shape correlation.
    pub min_corr: f64,
    /// Spacing guard: absolute (m) and relative tolerance.
    pub spacing_m: f64,
    pub spacing_rel: f64,
    /// Disable the spacing guard (negative control only).
    pub spacing_guard: bool,
    /// Minimum finite fraction of a correlation window.
    pub min_finite: f64,
    /// Reject when two candidates are within the spacing tolerance of the
    /// prediction.
    pub ambiguity_guard: bool,
    /// Localization guard: reject a refinement whose correlation peak is
    /// flat (featureless window, e.g. a long constant-radius arc) or lies
    /// at the edge of the shift range. ADR-0006 amendment 1.
    pub loc_guard: bool,
    /// Shifts at least this far from the best one (m) ...
    pub loc_shift_m: f64,
    /// ... must correlate at least this much worse.
    pub loc_margin: f64,
    /// On a flat (non-localized) refinement, keep the unrefined centroid
    /// pair (still subject to the correlation and spacing guards) instead
    /// of rejecting the anchor. ADR-0006 amendment 1.
    pub loc_centroid_fallback: bool,
}

impl Default for AnchorParams {
    fn default() -> Self {
        AnchorParams {
            k_min: 1.0 / 500.0,
            sep_m: 80.0,
            core_frac: 0.5,
            plateau_locator: false,
            win_m: 150.0,
            shift_m: 40.0,
            tol_m: 250.0,
            min_corr: 0.9,
            spacing_m: 15.0,
            spacing_rel: 0.02,
            spacing_guard: true,
            min_finite: 0.5,
            ambiguity_guard: true,
            loc_guard: true,
            loc_shift_m: 10.0,
            loc_margin: 0.002,
            loc_centroid_fallback: false,
        }
    }
}

impl AnchorParams {
    pub fn win_cells(&self) -> usize {
        (self.win_m / GRID_M) as usize
    }
    pub fn shift_cells(&self) -> usize {
        (self.shift_m / GRID_M) as usize
    }
    /// Cells needed to the right of an anchor before it can be matched.
    pub fn right_cells(&self) -> usize {
        self.win_cells() + self.shift_cells()
    }
    /// Spacing tolerance for a spacing `sp` (m).
    pub fn spacing_tol(&self, sp: f64) -> f64 {
        self.spacing_m.max(self.spacing_rel * sp)
    }
}

/// A corner feature on the grid.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    /// Grid cell of the anchor.
    pub cell: usize,
    /// Position (m) = cell × 2 m.
    pub pos_m: f64,
    pub sign: i8,
    /// Peak |κ| of the region (1/m).
    pub peak: f32,
    /// First cell after the region.
    pub region_end: usize,
}

/// Incremental anchor finder over final smoothed cells.
#[derive(Clone, Debug, Default)]
pub struct AnchorFinder {
    next: usize,
    region: Option<usize>,
    skip_until: usize,
    pub anchors: Vec<Anchor>,
}

impl AnchorFinder {
    /// Scan newly final cells. `finished` closes an open region at the end.
    /// Returns the number of new anchors.
    pub fn advance(&mut self, smooth: &[f32], finished: bool, p: &AnchorParams) -> usize {
        let before = self.anchors.len();
        let n = smooth.len();
        let a = |i: usize| {
            let v = smooth[i];
            if v.is_finite() {
                f64::from(v).abs()
            } else {
                0.0
            }
        };
        let half = ((p.sep_m / GRID_M) as usize).max(1);
        while self.next < n {
            let i = self.next;
            match self.region {
                None => {
                    if i >= self.skip_until && a(i) >= p.k_min {
                        self.region = Some(i);
                    }
                    self.next += 1;
                }
                Some(s) => {
                    if a(i) >= p.k_min {
                        self.next += 1;
                    } else {
                        self.close(smooth, s, i, p);
                        self.skip_until = i + half;
                        self.next = i + half;
                    }
                }
            }
        }
        if finished && let Some(s) = self.region {
            self.close(smooth, s, n, p);
            self.next = n + half;
            self.skip_until = self.next;
        }
        self.anchors.len() - before
    }

    fn close(&mut self, smooth: &[f32], s: usize, j: usize, p: &AnchorParams) {
        self.region = None;
        if j <= s {
            return;
        }
        let a = |i: usize| f64::from(smooth[i]).abs();
        let mut m = s;
        for i in s..j {
            if a(i) > a(m) {
                m = i;
            }
        }
        let peak = a(m);
        let c = if p.plateau_locator {
            let core: Vec<usize> = (s..j).filter(|&i| a(i) >= 0.98 * peak).collect();
            let mean = core.iter().sum::<usize>() as f64 / core.len() as f64;
            round_half_even(mean)
        } else {
            let mut w = 0.0;
            let mut wx = 0.0;
            for i in (s..j).filter(|&i| a(i) >= p.core_frac * peak) {
                w += a(i);
                wx += a(i) * i as f64;
            }
            round_half_even(wx / w)
        };
        let sign = if smooth[c] > 0.0 {
            1
        } else if smooth[c] < 0.0 {
            -1
        } else {
            0
        };
        self.anchors.push(Anchor {
            cell: c,
            pos_m: c as f64 * GRID_M,
            sign,
            peak: peak as f32,
            region_end: j,
        });
    }
}

/// Python/numpy `round` semantics (half to even) for cell indices.
fn round_half_even(x: f64) -> usize {
    let f = x.floor();
    let d = x - f;
    let r = if d > 0.5 || (d == 0.5 && (f as i64) % 2 != 0) {
        f + 1.0
    } else {
        f
    };
    r.max(0.0) as usize
}

/// Result of refining a candidate pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Refined {
    /// Refined current position (m).
    pub cur_m: f64,
    pub corr: f64,
    /// Best correlation minus the best correlation at shifts at least
    /// `loc_shift_m` away (peak sharpness).
    pub sharpness: f64,
    /// The best shift is at the edge of the search range.
    pub at_edge: bool,
    /// Correlation without shift (centroid against centroid).
    pub corr0: f64,
}

/// Cross-correlate the reference window around `ref_cell` with current
/// windows around `cur_cell` shifted by up to ±shift. `None` when a window
/// is out of range or has too few finite cells.
pub fn refine(
    ref_smooth: &[f32],
    ref_cell: usize,
    cur_smooth: &[f32],
    cur_cell: usize,
    p: &AnchorParams,
) -> Option<Refined> {
    let w = p.win_cells();
    let s = p.shift_cells();
    if ref_cell < w || ref_cell + w >= ref_smooth.len() || cur_cell < w + s {
        return None;
    }
    if cur_cell + w + s >= cur_smooth.len() {
        return None;
    }
    let a = &ref_smooth[ref_cell - w..=ref_cell + w];
    let fin = |xs: &[f32]| xs.iter().filter(|v| v.is_finite()).count() as f64 / xs.len() as f64;
    if fin(a) < p.min_finite {
        return None;
    }
    let z = |v: f32| if v.is_finite() { f64::from(v) } else { 0.0 };
    let na = a.iter().map(|&v| z(v) * z(v)).sum::<f64>().sqrt();
    let mut best: Option<(i64, f64)> = None;
    let mut curve = Vec::with_capacity(2 * s + 1);
    for sh in -(s as i64)..=(s as i64) {
        let c0 = (cur_cell as i64 + sh) as usize;
        let b = &cur_smooth[c0 - w..=c0 + w];
        let nb = b.iter().map(|&v| z(v) * z(v)).sum::<f64>().sqrt();
        let den = na * nb;
        let c = if den > 0.0 {
            a.iter().zip(b).map(|(&x, &y)| z(x) * z(y)).sum::<f64>() / den
        } else {
            -1.0
        };
        curve.push((sh, c));
        if best.is_none_or(|(_, bc)| c > bc) {
            best = Some((sh, c));
        }
    }
    let (sh, corr) = best?;
    let far = (p.loc_shift_m / GRID_M).round() as i64;
    let second = curve
        .iter()
        .filter(|(x, _)| (x - sh).abs() >= far)
        .map(|&(_, c)| c)
        .fold(f64::NEG_INFINITY, f64::max);
    let c0 = (cur_cell as i64 + sh) as usize;
    if fin(&cur_smooth[c0 - w..=c0 + w]) < p.min_finite || !corr.is_finite() {
        return None;
    }
    Some(Refined {
        cur_m: cur_cell as f64 * GRID_M + sh as f64 * GRID_M,
        corr,
        sharpness: corr - second,
        at_edge: sh.unsigned_abs() as usize == s,
        corr0: curve
            .iter()
            .find(|(x, _)| *x == 0)
            .map_or(f64::NAN, |c| c.1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bump(n: usize, centre: usize, width: usize, k: f32) -> Vec<f32> {
        (0..n)
            .map(|i| {
                let x = (i as f32 - centre as f32) / width as f32;
                k * (-x * x).exp()
            })
            .collect()
    }

    #[test]
    fn finds_centroid_and_sign() {
        let g = bump(400, 200, 20, -0.02);
        let mut f = AnchorFinder::default();
        f.advance(&g, true, &AnchorParams::default());
        assert_eq!(f.anchors.len(), 1);
        assert_eq!(f.anchors[0].cell, 200);
        assert_eq!(f.anchors[0].sign, -1);
    }

    #[test]
    fn incremental_equals_batch() {
        let mut g = bump(1000, 200, 15, 0.02);
        for (i, v) in bump(1000, 600, 25, -0.03).into_iter().enumerate() {
            g[i] += v;
        }
        let p = AnchorParams::default();
        let mut batch = AnchorFinder::default();
        batch.advance(&g, true, &p);
        let mut inc = AnchorFinder::default();
        for n in (0..=g.len()).step_by(7) {
            inc.advance(&g[..n], false, &p);
        }
        inc.advance(&g, true, &p);
        assert_eq!(batch.anchors, inc.anchors);
        assert_eq!(batch.anchors.len(), 2);
    }

    #[test]
    fn refine_recovers_shift() {
        let r = bump(600, 300, 20, 0.02);
        let c = bump(600, 310, 20, 0.02);
        let x = refine(&r, 300, &c, 300, &AnchorParams::default()).unwrap();
        assert_eq!(x.cur_m, 620.0);
        assert!(x.corr > 0.999);
        assert!(x.sharpness > 0.01 && !x.at_edge);
        // a featureless window (constant arc) has a flat peak
        let flat = vec![0.005f32; 600];
        let y = refine(&flat, 300, &flat, 300, &AnchorParams::default()).unwrap();
        assert!(y.sharpness < 1e-9);
        assert!(refine(&r, 300, &c[..350], 300, &AnchorParams::default()).is_none());
    }
}
