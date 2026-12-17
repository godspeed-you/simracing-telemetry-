"""Comparison-metric event detection on native samples (Investigation E).

All detectors work on one channel at its own timestamps. Threshold
crossings are located by linear interpolation between the two samples that
bracket the threshold; this is the only interpolation used. Hysteresis:
an onset needs the signal to have been below the release threshold for at
least `min_off_s` before. No channel is resampled.
"""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np


@dataclass(frozen=True)
class Thresholds:
    brake_on: float = 5.0        # % pedal
    brake_off: float = 2.0       # % pedal (hysteresis)
    throttle_on: float = 30.0    # % (above a typical maintenance throttle)
    throttle_full: float = 98.0  # %
    min_off_s: float = 0.2
    min_brake_s: float = 0.15


def _cross(t: np.ndarray, x: np.ndarray, i: int, thr: float) -> float:
    """Interpolated time where x crosses thr between samples i-1 and i."""
    x0, x1 = x[i - 1], x[i]
    if x1 == x0:
        return float(t[i])
    return float(t[i - 1] + (thr - x0) / (x1 - x0) * (t[i] - t[i - 1]))


def rising(t, x, on, off, min_off_s, lo, hi) -> list[float]:
    """Onsets (x rising through `on`) inside [lo, hi]. An onset counts only
    if x stayed below `off` for at least min_off_s right before it rose
    above `off` (hysteresis; samples before lo are used for that check)."""
    out = []
    w = np.flatnonzero((t >= lo - min_off_s - 1e-9) & (t <= hi))
    if len(w) < 2:
        return out
    below_since = t[w[0]] if x[w[0]] < off else None
    armed = False
    for i in w[1:]:
        if x[i - 1] < off:
            if below_since is None:
                below_since = t[i - 1]
            if t[i - 1] - below_since >= min_off_s - 1e-9:
                armed = True
        else:
            below_since = None
        if armed and x[i] >= on > x[i - 1] and t[i] >= lo:
            out.append(_cross(t, x, i, on))
            armed = False
            below_since = None
    return out


def falling(t, x, thr, lo, hi) -> list[float]:
    out = []
    w = np.flatnonzero((t >= lo) & (t <= hi))
    for i in w[1:]:
        if x[i] < thr <= x[i - 1]:
            out.append(_cross(t, x, i, thr))
    return out


def min_speed(t: np.ndarray, v: np.ndarray, lo: float, hi: float) -> tuple[float, float]:
    """Minimum inside [lo, hi] with a parabolic refinement through the
    minimum sample and its neighbours (uniform spacing assumed)."""
    w = np.flatnonzero((t >= lo) & (t <= hi))
    if len(w) == 0:
        return float("nan"), float("nan")
    i = w[np.argmin(v[w])]
    if 0 < i < len(v) - 1:
        a, b, c = v[i - 1], v[i], v[i + 1]
        den = a - 2 * b + c
        if den > 0:
            p = 0.5 * (a - c) / den
            h = t[i + 1] - t[i]
            return float(t[i] + p * h), float(b - 0.25 * (a - c) * p)
    return float(t[i]), float(v[i])


def corner_events(ch: dict, lo: float, hi: float, th: Thresholds = Thresholds()) -> dict:
    """Event times of one corner segment [lo, hi] (recording time, s).
    Definitions match synth._true_events:
      min_speed     minimum SPEED in the segment
      brake_on      last brake onset before the minimum
      brake_off     first release below brake_off after that onset
      throttle_on   first rise through throttle_on after the minimum
      full_throttle first rise through throttle_full after the minimum
    Missing events stay absent (never extrapolated)."""
    out = {}
    tv, v = ch["SPEED"]
    t_min, v_min = min_speed(tv, v, lo, hi)
    if not np.isfinite(t_min):
        return out
    dt = float(np.median(np.diff(tv)))
    if t_min - lo < 1.5 * dt or hi - t_min < 1.5 * dt:
        # monotonic segment: the minimum is the segment edge, not a corner
        # minimum; no event is defined relative to it
        return {"min_at_edge": True}
    out["t_min_speed"], out["min_speed"] = t_min, v_min
    if "BRAKE" in ch:
        tb, b = ch["BRAKE"]
        ons = rising(tb, b, th.brake_on, th.brake_off, th.min_off_s, lo, t_min)
        if ons:
            out["t_brake_on"] = ons[-1]
            offs = [x for x in falling(tb, b, th.brake_off, ons[-1], hi) if x - ons[-1] >= th.min_brake_s]
            if offs:
                out["t_brake_off"] = offs[0]
    if "THROTTLE" in ch:
        tt, x = ch["THROTTLE"]
        w = np.flatnonzero((tt >= t_min) & (tt <= hi))
        for name, thr in (("t_throttle_on", th.throttle_on), ("t_full_throttle", th.throttle_full)):
            for i in w[1:]:
                if x[i] >= thr > x[i - 1]:
                    out[name] = _cross(tt, x, i, thr)
                    break
    return out
