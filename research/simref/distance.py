"""Cumulative travelled distance from a speed channel (Investigation C).

All functions take native timestamps t (s) and speed v (m/s) and return the
cumulative distance d(t) at the same timestamps (d[0] = 0). They never
resample the input. Travelled distance is an odometer along the driven path;
it is NOT track progress (see docs/research/REFERENCE-ALIGNMENT.md).
"""

from __future__ import annotations

from dataclasses import dataclass, field

import numpy as np


def rect_left(t: np.ndarray, v: np.ndarray) -> np.ndarray:
    dt = np.diff(t)
    return np.concatenate([[0.0], np.cumsum(v[:-1] * dt)])


def rect_right(t: np.ndarray, v: np.ndarray) -> np.ndarray:
    dt = np.diff(t)
    return np.concatenate([[0.0], np.cumsum(v[1:] * dt)])


def trapezoid(t: np.ndarray, v: np.ndarray) -> np.ndarray:
    dt = np.diff(t)
    return np.concatenate([[0.0], np.cumsum(0.5 * (v[1:] + v[:-1]) * dt)])


def simpson_uniform(t: np.ndarray, v: np.ndarray) -> np.ndarray:
    """Cumulative composite Simpson on a uniform grid: exact Simpson at even
    indices, plus one trapezoid step for odd indices. Shown to demonstrate
    that the integration order is not the dominant error at 60 Hz."""
    v = np.asarray(v, dtype=np.float64)
    n = len(v)
    if n < 3:
        return trapezoid(t, v)
    h = (t[-1] - t[0]) / (n - 1)
    out = np.zeros(n)
    pairs = h / 3.0 * (v[0:n - 2:2] + 4.0 * v[1:n - 1:2] + v[2:n:2])
    s_even = np.concatenate([[0.0], np.cumsum(pairs)])  # at indices 0,2,4,...
    out[0::2] = s_even[: len(out[0::2])]
    odd = np.arange(1, n, 2)
    out[odd] = s_even[(odd - 1) // 2] + 0.5 * h * (v[odd - 1] + v[odd])
    return out


@dataclass
class GapAwareResult:
    d: np.ndarray
    """Cumulative distance; contributions across gaps are excluded."""
    gaps: list = field(default_factory=list)
    """(t_start, t_end, bridged_estimate_m) for every unbridged interval."""
    unknown_m: float = 0.0
    """Sum of the linear estimates of the excluded intervals (uncertainty)."""


def gap_aware(t: np.ndarray, v: np.ndarray, max_gap_s: float, valid: np.ndarray | None = None,
              bridge: bool = False) -> GapAwareResult:
    """Trapezoid that refuses to integrate across invalid samples or
    timestamp gaps larger than max_gap_s. With bridge=False the excluded
    intervals contribute 0 m and are reported; with bridge=True they are
    bridged linearly but still reported as unknown distance."""
    v = np.asarray(v, dtype=np.float64)
    ok = np.isfinite(v) if valid is None else (valid & np.isfinite(v))
    dt = np.diff(t)
    seg_ok = ok[1:] & ok[:-1] & (dt <= max_gap_s)
    inc = np.where(seg_ok, 0.5 * (np.nan_to_num(v[1:]) + np.nan_to_num(v[:-1])) * dt, 0.0)
    gaps = []
    unknown = 0.0
    bad = np.flatnonzero(~seg_ok)
    if len(bad):
        # group consecutive bad steps
        starts = bad[np.concatenate([[True], np.diff(bad) > 1])]
        ends = bad[np.concatenate([np.diff(bad) > 1, [True]])]
        for a, b in zip(starts, ends):
            i0, i1 = a, b + 1  # sample indices bounding the excluded span
            # last valid before, first valid after
            lo = i0
            while lo > 0 and not ok[lo]:
                lo -= 1
            hi = i1
            while hi < len(v) - 1 and not ok[hi]:
                hi += 1
            vb = v[lo] if ok[lo] else np.nan
            va = v[hi] if ok[hi] else np.nan
            est = 0.5 * (np.nan_to_num(vb) + np.nan_to_num(va)) * (t[i1] - t[i0])
            gaps.append((float(t[i0]), float(t[i1]), float(est)))
            unknown += est
            if bridge:
                inc[a:b + 1] = est / (b + 1 - a)
    return GapAwareResult(np.concatenate([[0.0], np.cumsum(inc)]), gaps, unknown)


def normalized(d: np.ndarray) -> np.ndarray:
    """d / d_end. Only meaningful between two validated boundaries."""
    end = d[-1]
    if not np.isfinite(end) or end <= 0:
        return np.full_like(d, np.nan)
    return d / end


METHODS = {
    "rect_left": rect_left,
    "rect_right": rect_right,
    "trapezoid": trapezoid,
    "simpson": simpson_uniform,
}
