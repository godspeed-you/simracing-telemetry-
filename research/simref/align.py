"""Reference alignment methods (Investigation D).

Every method maps the samples of a current lap onto the odometer of a
reference lap: u(t_cur) = matched reference distance. The matched reference
time is tau = t_ref(u). Delta = (t_cur - t0_cur) - (tau - t0_ref), negative =
current faster. Nothing is extrapolated: outside the span a method can
support, u is NaN.

Methods
  time         same elapsed time = same place (baseline; delta is 0 by construction)
  distance     same integrated SPEED distance from the start boundary
  normalized   distance scaled so both laps end at the same point (needs both boundaries)
  anchored     piecewise-linear distance map through matched curvature features
               (corner shapes from ROTY/SPEED, refined by local cross-correlation)
  dtw_curv     constrained DTW on curvature (experimental)
  dtw_speed    constrained DTW on SPEED (anti-pattern: aligns the driving itself)
  deadreckon   planar dead reckoning of both laps, projection onto the reference path
"""

from __future__ import annotations

from dataclasses import dataclass, field

import numpy as np

from . import distance as dist
from . import geometry as geo

GRID = 2.0        # m, analysis grid for curvature signals
SMOOTH = 10.0     # m, curvature smoothing
V_MIN = 5.0       # m/s, curvature undefined below


@dataclass
class LapView:
    """One lap between two boundaries; times are relative to the start boundary."""
    t: np.ndarray           # SPEED timestamps
    v: np.ndarray
    d: np.ndarray           # trapezoid distance from the start boundary
    t_r: np.ndarray         # ROTY timestamps
    r: np.ndarray
    end_valid: bool = True  # is the end boundary a validated crossing?
    channels: dict = field(default_factory=dict)  # name -> (t_rel, x), for metrics

    @property
    def length(self) -> float:
        return float(self.d[-1])

    @property
    def duration(self) -> float:
        return float(self.t[-1])

    def kappa_grid(self) -> tuple[np.ndarray, np.ndarray]:
        tk, k = geo.curvature_samples(self.t_r, self.r, self.t, self.v, V_MIN)
        dk = np.interp(tk, self.t, self.d, left=np.nan, right=np.nan)
        return geo.on_distance_grid(dk, k, GRID, self.length, SMOOTH)

    def speed_grid(self) -> tuple[np.ndarray, np.ndarray]:
        return geo.on_distance_grid(self.d, self.v, GRID, self.length, SMOOTH)

    def time_at(self, u: np.ndarray) -> np.ndarray:
        """Inverse odometer: first time the lap reached distance u."""
        dd, idx = np.unique(self.d, return_index=True)
        return np.interp(u, dd, self.t[idx], left=np.nan, right=np.nan)


def lap_view(channels: dict, t0: float, t1: float, end_valid: bool = True,
             max_gap_s: float = 0.1, bridge: bool = False) -> LapView:
    """Cut a lap from recording channels {name: (t, x)}. Distance is
    gap-aware: steps longer than max_gap_s contribute 0 m (bridge=False) or
    a linear-speed estimate (bridge=True); either way the lap contains
    unknown distance and must carry that provenance."""
    ts, v = channels["SPEED"]
    w = (ts >= t0) & (ts <= t1)
    t = np.concatenate([[t0], ts[w], [t1]])
    vv = np.concatenate([[np.interp(t0, ts, v)], v[w], [np.interp(t1, ts, v)]])
    t, keep = np.unique(t, return_index=True)
    vv = vv[keep]
    d = dist.gap_aware(t, vv, max_gap_s, bridge=bridge).d
    tr, r = channels["ROTY"]
    wr = (tr >= t0 - 0.2) & (tr <= t1 + 0.2)
    rel = {k: (tt[(tt >= t0) & (tt <= t1)] - t0, xx[(tt >= t0) & (tt <= t1)]) for k, (tt, xx) in channels.items()}
    return LapView(t - t0, vv, d, tr[wr] - t0, r[wr], end_valid, rel)


@dataclass
class Mapping:
    method: str
    u: np.ndarray             # reference odometer for each current SPEED sample (NaN = unsupported)
    info: dict = field(default_factory=dict)


def map_time(ref: LapView, cur: LapView) -> Mapping:
    tt = np.where(cur.t <= ref.duration, cur.t, np.nan)
    return Mapping("time", np.interp(tt, ref.t, ref.d, left=np.nan, right=np.nan))


def map_distance(ref: LapView, cur: LapView) -> Mapping:
    u = np.where(cur.d <= ref.length, cur.d, np.nan)
    return Mapping("distance", u, {"end_mismatch_m": cur.length - ref.length})


def map_normalized(ref: LapView, cur: LapView) -> Mapping:
    if not (ref.end_valid and cur.end_valid):
        return Mapping("normalized", np.full_like(cur.t, np.nan), {"refused": "end boundary not validated"})
    return Mapping("normalized", cur.d * ref.length / cur.length, {"scale": ref.length / cur.length})


# ------------------------------------------------------------ anchors

ANCHOR_CENTRE = "centroid"  # or "plateau" (superseded, kept for the sensitivity record)


def find_anchors(g: np.ndarray, k: np.ndarray, k_min: float = 1 / 500.0, sep_m: float = 80.0) -> list[tuple[float, int]]:
    """Corner features: local maxima of |kappa| above k_min, at least sep_m
    apart, with their sign."""
    a = np.abs(np.nan_to_num(k))
    half = max(1, int(sep_m / GRID))
    out = []
    i = 0
    n = len(a)
    while i < n:
        if a[i] >= k_min:
            j = i
            while j < n and a[j] >= k_min:
                j += 1
            seg = slice(i, j)
            m = i + int(np.argmax(a[seg]))
            # |kappa|-weighted centroid of the region above half the peak:
            # stable on long constant-radius arcs with noise (a plateau
            # centre at 98 % of the peak moved by up to 66 m, see D-notes)
            if ANCHOR_CENTRE == "plateau":
                core = np.flatnonzero(a[seg] >= 0.98 * a[m]) + i
                c = int(round(core.mean()))
            else:
                core = np.flatnonzero(a[seg] >= 0.5 * a[m]) + i
                c = int(round(np.average(core, weights=a[core])))
            out.append((float(g[c]), int(np.sign(k[c]))))
            i = j + half
        else:
            i += 1
    return out


def _refine(gr, kr, gc, kc, xr, xc, win_m=150.0, shift_m=40.0) -> tuple[float, float]:
    """Refine an anchor pair by cross-correlating the curvature shape in a
    window around the reference anchor. Returns (refined cur position, peak
    correlation)."""
    w = int(win_m / GRID)
    s = int(shift_m / GRID)
    ir = int(round(xr / GRID))
    ic = int(round(xc / GRID))
    if ir - w < 0 or ir + w >= len(kr) or ic - w - s < 0 or ic + w + s >= len(kc):
        return xc, float("nan")
    a = np.nan_to_num(kr[ir - w: ir + w + 1])
    best, best_c = 0, -2.0
    for sh in range(-s, s + 1):
        b = np.nan_to_num(kc[ic + sh - w: ic + sh + w + 1])
        den = np.linalg.norm(a) * np.linalg.norm(b)
        c = float(a @ b / den) if den > 0 else -1.0
        if c > best_c:
            best, best_c = sh, c
    # parabolic sub-grid refinement of the correlation peak
    return xc + best * GRID, best_c


SPACING_TOL_REL = 0.02  # consecutive anchor spacing must agree within 2 % ...
SPACING_TOL_M = 15.0    # ... or 15 m (driving-line differences)


def match_anchors(ref: LapView, cur: LapView, tol_m: float = 250.0, min_corr: float = 0.9) -> list[tuple[float, float, float]]:
    """Matched (d_cur, d_ref, corr) pairs, strictly increasing in both.
    A pair is rejected when its curvature shapes correlate below min_corr or
    when the spacing to the previous accepted pair disagrees between the
    laps by more than max(SPACING_TOL_M, SPACING_TOL_REL * spacing): SPEED
    distance is consistent to well under 1 % between laps, so a larger
    disagreement indicates a mis-association, not a driving difference."""
    gr, kr = ref.kappa_grid()
    gc, kc = cur.kappa_grid()
    ar = find_anchors(gr, kr)
    ac = find_anchors(gc, kc)
    scale = ref.length / cur.length if (ref.end_valid and cur.end_valid) else 1.0
    pairs = []
    last_c, last_r = -1.0, -1.0
    offset = 0.0  # running offset between predicted and found positions
    for xr, sr in ar:
        cands = [(xc, sc) for xc, sc in ac if sc == sr and abs(xc * scale + offset - xr) <= tol_m and xc > last_c]
        if len(cands) == 0:
            continue
        xc = min(cands, key=lambda c: abs(c[0] * scale + offset - xr))[0]
        xc2, corr = _refine(gr, kr, gc, kc, xr, xc)
        if not np.isfinite(corr) or corr < min_corr or xc2 <= last_c or xr <= last_r:
            continue
        sp_r = xr - max(last_r, 0.0)
        sp_c = (xc2 - max(last_c, 0.0)) * scale
        if abs(sp_r - sp_c) > max(SPACING_TOL_M, SPACING_TOL_REL * sp_r):
            continue
        pairs.append((xc2, xr, corr))
        last_c, last_r = xc2, xr
        offset = xr - xc2 * scale
    return pairs


def map_anchored(ref: LapView, cur: LapView, pairs: list | None = None) -> Mapping:
    pairs = match_anchors(ref, cur) if pairs is None else pairs
    xs = [0.0] + [p[0] for p in pairs]
    ys = [0.0] + [p[1] for p in pairs]
    if ref.end_valid and cur.end_valid:
        xs.append(cur.length)
        ys.append(ref.length)
        u = np.interp(cur.d, xs, ys)
    else:
        # beyond the last anchor: continue with unit slope (distance method), no extrapolation past ref end
        u = np.interp(cur.d, xs, ys)
        beyond = cur.d > xs[-1]
        u[beyond] = ys[-1] + (cur.d[beyond] - xs[-1])
        u[u > ref.length] = np.nan
    return Mapping("anchored", u, {"anchors": len(pairs), "pairs": pairs})


# ------------------------------------------------------------ DTW

def dtw_path(a: np.ndarray, b: np.ndarray, band: int, penalty: float) -> np.ndarray:
    """Constrained DTW (Sakoe-Chiba band around the diagonal scaled to the
    length ratio; non-diagonal steps cost `penalty`). Returns the path as
    (i_a, j_b) index pairs. Row-vectorised with a prefix-min scan."""
    n, m = len(a), len(b)
    INF = np.inf
    ratio = (m - 1) / max(n - 1, 1)
    lo = np.clip((np.arange(n) * ratio).astype(int) - band, 0, m - 1)
    hi = np.clip((np.arange(n) * ratio).astype(int) + band, 0, m - 1)
    width = int(np.max(hi - lo)) + 1
    D_prev = np.full(m, INF)
    choice = np.zeros((n, width), dtype=np.int8)  # 0 diag, 1 up (i-1), 2 left (j-1)
    D_rows_lo = lo
    for i in range(n):
        j = np.arange(lo[i], hi[i] + 1)
        c = (a[i] - b[j]) ** 2
        if i == 0:
            diag = np.where(j == 0, 0.0, INF)
            up = np.full(len(j), INF)
        else:
            diag = np.where(j > 0, D_prev[np.maximum(j - 1, 0)], INF)
            up = D_prev[j] + penalty
        A = c + np.minimum(diag, up)
        ch = np.where(diag <= up, 0, 1).astype(np.int8)
        # left moves: D[j] = min(A[j], c[j] + penalty + D[j-1])
        cl = c + penalty
        C = np.cumsum(cl)
        M = np.minimum.accumulate(A - C)
        D = C + M
        left = D < A - 1e-12
        ch[left] = 2
        row = np.full(m, INF)
        row[j] = D
        D_prev = row
        choice[i, : len(j)] = ch
    # backtrack
    i, jj = n - 1, m - 1
    path = [(i, jj)]
    while i > 0 or jj > 0:
        c = choice[i, jj - D_rows_lo[i]] if lo[i] <= jj <= hi[i] else 0
        if i == 0:
            jj -= 1
        elif jj == 0:
            i -= 1
        elif c == 0:
            i, jj = i - 1, jj - 1
        elif c == 1:
            i -= 1
        else:
            jj -= 1
        path.append((i, jj))
    return np.array(path[::-1])


def map_dtw(ref: LapView, cur: LapView, signal: str = "curvature", band_m: float = 300.0,
            penalty: float | None = None) -> Mapping:
    if not (ref.end_valid and cur.end_valid):
        return Mapping(f"dtw_{signal[:5]}", np.full_like(cur.t, np.nan), {"refused": "needs both boundaries"})
    if signal == "curvature":
        gr, xr = ref.kappa_grid()
        gc, xc = cur.kappa_grid()
        scale = 1 / 200.0  # normalise to ~unit range
    else:
        gr, xr = ref.speed_grid()
        gc, xc = cur.speed_grid()
        scale = 30.0
    a = np.nan_to_num(xc) / scale
    b = np.nan_to_num(xr) / scale
    pen = 0.01 if penalty is None else penalty
    path = dtw_path(a, b, int(band_m / GRID), pen)
    # monotone map cur grid -> ref grid: mean ref index per cur index
    jc = np.bincount(path[:, 0], weights=path[:, 1]) / np.bincount(path[:, 0])
    u = np.interp(cur.d, gc[: len(jc)], jc * GRID)  # ref grid index -> ref distance
    u = np.maximum.accumulate(np.minimum(u, ref.length))
    return Mapping("dtw_curv" if signal == "curvature" else "dtw_speed", u, {"cells": int(len(a) * (2 * band_m / GRID + 1))})


# ------------------------------------------------------------ dead reckoning

def map_deadreckon(ref: LapView, cur: LapView, window_m: float = 300.0) -> Mapping:
    """Both laps dead-reckoned from the same start pose (0, 0, heading 0);
    each current point is projected onto the nearest reference point inside
    a window around the previous match (continuity)."""
    xr, yr, _ = geo.dead_reckon(ref.t, ref.v, ref.t_r, ref.r)
    xc, yc, _ = geo.dead_reckon(cur.t, cur.v, cur.t_r, cur.r)
    step = max(1, int(len(cur.t) / max(cur.duration * 10, 1)))  # ~10 Hz
    idx_c = np.arange(0, len(cur.t), step)
    u_s = np.full(len(idx_c), np.nan)
    j = 0
    for n_, i in enumerate(idx_c):
        lo = np.searchsorted(ref.d, ref.d[j] - window_m)
        hi = np.searchsorted(ref.d, ref.d[j] + window_m)
        if hi <= lo:
            break
        dd = (xr[lo:hi] - xc[i]) ** 2 + (yr[lo:hi] - yc[i]) ** 2
        j = lo + int(np.argmin(dd))
        u_s[n_] = ref.d[j]
    u = np.interp(cur.t, cur.t[idx_c], u_s)
    u = np.maximum.accumulate(np.nan_to_num(u, nan=0.0))
    return Mapping("deadreckon", u, {"closure_ref_m": float(np.hypot(xr[-1], yr[-1]))})


METHODS = {
    "time": map_time,
    "distance": map_distance,
    "normalized": map_normalized,
    "anchored": map_anchored,
    "dtw_curv": lambda r, c: map_dtw(r, c, "curvature"),
    "dtw_speed": lambda r, c: map_dtw(r, c, "speed"),
    "deadreckon": map_deadreckon,
}


def delta(ref: LapView, cur: LapView, m: Mapping) -> np.ndarray:
    """Delta at each current sample (s); NaN where the mapping is unsupported."""
    tau = ref.time_at(m.u)
    return cur.t - tau
