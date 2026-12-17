"""Lap-interval construction and confidence classification (Investigation A).

Intervals run between consecutive boundary candidates of one recording
(LDX markers, crossing-like recording edges, or plain recording edges).
The classification never uses duration plausibility. It uses boundary
provenance, respawn (reset) events, heading closure from the yaw rate and
distance consistency, and records which checks were not possible.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field

import numpy as np

from . import distance, events, geometry
from .corpus import Recording

HEADING_TOL_TURNS = 0.05     # |turns| must be within 1 +- 0.05 for a closed lap
DISTANCE_TOL_REL = 0.005     # +-0.5 % around the median of closed candidates

CLASSES = (
    "verified",              # boundaries from an independent timing source (none available)
    "consistent-complete",   # crossing to crossing, no respawn, closure and distance checks pass
    "inconsistent",          # crossing to crossing, no respawn, but a check fails
    "respawn-interrupted",   # contains a respawn/reset
    "partial",               # at least one end is a plain recording edge (out/in/truncated)
)


@dataclass
class Interval:
    rec: str
    t0: float
    t1: float
    src0: str
    src1: str
    res0: float
    res1: float
    v0: float
    v1: float
    duration: float
    distance_m: float
    turns: float
    resets: int
    stops: int
    stopped_s: float
    min_speed: float
    closure_m: float | None = None
    cls: str = "partial"
    reasons: list = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


def limiter_speed(recs: list[Recording]) -> float:
    """Median SPEED at LDX marker times over the corpus (a derived quantity)."""
    vals = []
    for r in recs:
        sp = r.series("SPEED")
        vals += [float(sp.at(m.time_s())) for m in r.markers]
    return float(np.median(vals)) if vals else float("nan")


def intervals(rec: Recording, v_lim: float) -> list[Interval]:
    sp = rec.series("SPEED")
    yr = rec.series("ROTY")
    d = distance.trapezoid(sp.t, sp.x)
    psi = geometry.heading(yr.t, yr.x)
    cross = events.crossings(rec, v_lim)
    rs = events.resets(rec)
    st = events.stops(rec)
    end = (len(sp.x) - 1) / sp.rate
    b = [(0.0, "edge", 1 / sp.rate)] if not cross or cross[0].t > 0.5 / sp.rate else []
    b += [(c.t, c.source, c.resolution_s) for c in cross]
    if not cross or cross[-1].t < end - 0.5:
        b.append((end, "edge", 1 / sp.rate))
    out = []
    for (t0, s0, r0), (t1, s1, r1) in zip(b[:-1], b[1:]):
        w = (sp.t >= t0) & (sp.t <= t1)
        dist = float(np.interp(t1, sp.t, d) - np.interp(t0, sp.t, d))
        turns = float((np.interp(t1, yr.t, psi) - np.interp(t0, yr.t, psi)) / (2 * np.pi))
        n_res = sum(1 for x in rs if t0 < x.t < t1)
        inside = [(a, c) for a, c in st if c > t0 and a < t1]
        stopped = sum(min(c, t1) - max(a, t0) for a, c in inside)
        iv = Interval(rec.id, t0, t1, s0, s1, r0, r1, float(sp.at(t0)), float(sp.at(t1)),
                      t1 - t0, dist, turns, n_res, len(inside), stopped,
                      float(np.min(sp.x[w])) if np.any(w) else float("nan"))
        out.append(iv)
    return out


def closure(rec: Recording, t0: float, t1: float) -> float:
    """Dead-reckoning position closure (m) between t0 and t1 (yaw-rate and
    speed integration; a consistency measure, not a position accuracy)."""
    sp = rec.series("SPEED")
    yr = rec.series("ROTY")
    w = (sp.t >= t0) & (sp.t <= t1)
    x, y, _ = geometry.dead_reckon(sp.t[w], sp.x[w], yr.t, yr.x)
    return float(np.hypot(x[-1], y[-1]))


def classify(ivs: list[Interval], recs_by_id: dict | None = None) -> float:
    """Classify in place; returns the median distance of closed candidates."""
    closed = [iv for iv in ivs if iv.src0 != "edge" and iv.src1 != "edge" and iv.resets == 0
              and abs(abs(iv.turns) - 1.0) <= HEADING_TOL_TURNS]
    med = float(np.median([iv.distance_m for iv in closed])) if closed else float("nan")
    for iv in ivs:
        iv.reasons = []
        if iv.src0 == "edge" or iv.src1 == "edge":
            iv.cls = "partial"
            iv.reasons.append("recording edge without crossing evidence")
            if iv.resets:
                iv.reasons.append(f"{iv.resets} respawn(s) inside")
            continue
        if iv.resets:
            iv.cls = "respawn-interrupted"
            iv.reasons.append(f"{iv.resets} respawn(s) inside")
            continue
        ok = True
        if abs(abs(iv.turns) - 1.0) > HEADING_TOL_TURNS:
            ok = False
            iv.reasons.append(f"heading change {iv.turns:+.3f} turns (closed lap needs |1|+-{HEADING_TOL_TURNS})")
        if not np.isfinite(med) or abs(iv.distance_m / med - 1.0) > DISTANCE_TOL_REL:
            ok = False
            iv.reasons.append(f"distance {iv.distance_m:.0f} m outside +-{DISTANCE_TOL_REL:.1%} of {med:.0f} m")
        if recs_by_id is not None:
            iv.closure_m = closure(recs_by_id[iv.rec], iv.t0, iv.t1)
        if iv.src0 != "ldx" or iv.src1 != "ldx":
            iv.reasons.append("boundary inferred from a recording edge at limiter speed (no LDX marker)")
        iv.reasons.append("no independent timing source (MoTeC i2 / in-game timing unavailable)")
        iv.cls = "consistent-complete" if ok else "inconsistent"
    return med
