"""Path geometry from speed and yaw rate (curvature, heading, dead reckoning).

Assumes ROTY is a yaw rate in rad/s with positive = counter-clockwise seen
from above. That semantics is experimentally inferred, not verified
(docs/research/TELEMETRY-SEMANTICS.md).
"""

from __future__ import annotations

import numpy as np


def heading(t: np.ndarray, r: np.ndarray) -> np.ndarray:
    """Cumulative heading change (rad) from yaw-rate samples (trapezoid)."""
    dt = np.diff(t)
    return np.concatenate([[0.0], np.cumsum(0.5 * (r[1:] + r[:-1]) * dt)])


def curvature_samples(t_r: np.ndarray, r: np.ndarray, t_v: np.ndarray, v: np.ndarray,
                      v_min: float = 5.0) -> tuple[np.ndarray, np.ndarray]:
    """kappa = r / v at the yaw-rate timestamps (speed interpolated linearly
    to those timestamps). Samples below v_min are NaN (curvature undefined
    at standstill)."""
    vv = np.interp(t_r, t_v, v, left=np.nan, right=np.nan)
    k = np.where(vv > v_min, r / np.where(vv > v_min, vv, 1.0), np.nan)
    return t_r, k


def on_distance_grid(d_at: np.ndarray, x: np.ndarray, step: float, length: float | None = None,
                     smooth_m: float = 0.0) -> tuple[np.ndarray, np.ndarray]:
    """Analysis-time view of a derived signal on a distance grid (the stored
    data is not modified). d_at must be non-decreasing. NaNs are filled by
    linear interpolation of the finite neighbours inside the span only."""
    ok = np.isfinite(x) & np.isfinite(d_at)
    dd, xx = d_at[ok], x[ok]
    # collapse repeated distances (standstill) to their mean
    u, inv = np.unique(dd, return_inverse=True)
    xs = np.bincount(inv, weights=xx) / np.bincount(inv)
    end = u[-1] if length is None else length
    g = np.arange(0.0, end + 1e-9, step)
    y = np.interp(g, u, xs, left=np.nan, right=np.nan)
    if smooth_m > 0:
        w = max(1, int(round(smooth_m / step)))
        if w > 1:
            ker = np.ones(w) / w
            fin = np.isfinite(y)
            yz = np.where(fin, y, 0.0)
            num = np.convolve(yz, ker, mode="same")
            den = np.convolve(fin.astype(float), ker, mode="same")
            y = np.where(den > 0.5, num / np.maximum(den, 1e-12), np.nan)
    return g, y


def dead_reckon(t: np.ndarray, v: np.ndarray, t_r: np.ndarray, r: np.ndarray,
                psi0: float = 0.0) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Planar dead reckoning at the speed timestamps. Returns x, y, psi."""
    rr = np.interp(t, t_r, r)
    psi = psi0 + heading(t, rr)
    dt = np.diff(t)
    vx = v * np.cos(psi)
    vy = v * np.sin(psi)
    x = np.concatenate([[0.0], np.cumsum(0.5 * (vx[1:] + vx[:-1]) * dt)])
    y = np.concatenate([[0.0], np.cumsum(0.5 * (vy[1:] + vy[:-1]) * dt)])
    return x, y, psi
