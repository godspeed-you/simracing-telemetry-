"""Session events derived from the recording itself (Investigation A).

Nothing here is a native lap or reset flag: every event is inferred from
channel behaviour and carries its evidence.
"""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

from .corpus import Recording

# Thresholds (documented in docs/research/LAP-BOUNDARIES.md)
FUEL_JUMP_L = 0.3        # fuel increase between consecutive 20 Hz samples
STOP_SPEED = 0.5         # m/s
STOP_MIN_S = 1.0
CROSSING_TOL = 1.5       # m/s around the corpus limiter speed for file-edge crossings
MOVING_MIN = 10.0        # m/s; a recording "starts moving" above this


@dataclass
class Reset:
    t: float
    fuel_before: float
    fuel_after: float
    rpm_zero: bool
    stopped_before: bool


@dataclass
class Crossing:
    t: float
    source: str          # "ldx" | "file-start" | "file-end"
    resolution_s: float  # time quantization of the boundary
    speed: float         # SPEED at the boundary, m/s


def resets(rec: Recording) -> list[Reset]:
    """Respawn/restart events: an instantaneous FUEL increase together with
    RPM dropping to 0 within 1 s. A refuel by the driver cannot happen
    within one 50 ms sample."""
    fu = rec.series("FUEL")
    rpm = rec.series("RPMS")
    sp = rec.series("SPEED")
    out = []
    for i in np.flatnonzero(np.diff(fu.x) > FUEL_JUMP_L):
        t = (i + 1) / fu.rate
        w = (rpm.t >= t - 1.0) & (rpm.t <= t + 1.0)
        rpm_zero = bool(np.any(rpm.x[w] <= 1.0))
        wb = (sp.t >= t - 3.0) & (sp.t <= t - 0.3)
        stopped = bool(np.any(wb)) and bool(np.max(sp.x[wb]) < STOP_SPEED)
        out.append(Reset(t, float(fu.x[i]), float(fu.x[i + 1]), rpm_zero, stopped))
    return out


def stops(rec: Recording, v_thr: float = STOP_SPEED, min_s: float = STOP_MIN_S) -> list[tuple[float, float]]:
    sp = rec.series("SPEED")
    low = sp.x < v_thr
    out = []
    if not np.any(low):
        return out
    idx = np.flatnonzero(np.diff(np.concatenate([[0], low.astype(int), [0]])))
    for a, b in zip(idx[0::2], idx[1::2]):
        if (b - a) / sp.rate >= min_s:
            out.append((a / sp.rate, b / sp.rate))
    return out


def crossings(rec: Recording, limiter_speed: float, unit: float = 1e-6) -> list[Crossing]:
    """Boundary candidates: LDX markers (time unit hypothesis `unit`) plus
    recording edges that look like a crossing (moving at the limiter speed).
    Edge crossings are an inference, not a marker."""
    sp = rec.series("SPEED")
    out = [Crossing(m.time_s(unit), "ldx", m.resolution_s(unit), float(sp.at(m.time_s(unit))))
           for m in rec.markers]
    dt = 1.0 / sp.rate
    if sp.x[0] > MOVING_MIN and abs(sp.x[0] - limiter_speed) < CROSSING_TOL:
        out.append(Crossing(0.0, "file-start", dt, float(sp.x[0])))
    end = (len(sp.x) - 1) / sp.rate
    if abs(sp.x[-1] - limiter_speed) < CROSSING_TOL and not any(abs(c.t - end) < 0.5 for c in out):
        out.append(Crossing(end, "file-end", dt, float(sp.x[-1])))
    return sorted(out, key=lambda c: c.t)
