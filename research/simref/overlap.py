"""Duplicate and overlap classification of recordings (Investigation B).

Deterministic rules, strongest first:
  identical-file   same SHA-256 of the LD bytes
  identical-data   every channel bit-identical (same names, units, rates), file differs
  prefix           every channel of A is a bit-identical prefix of B (successive export)
  partial-overlap  a dynamic sample sequence of at least MIN_OVERLAP_S appears in both
                   at some offset (verified sample by sample, not by hash alone)
  distinct         none of the above
Static sequences (standstill, constant values) are excluded from overlap
evidence because unrelated sessions can share them.
"""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

from .corpus import Recording

WINDOW = 60              # samples of the 60 Hz key channel (1 s)
MIN_OVERLAP_S = 10.0     # minimum verified overlap to report partial-overlap
DYNAMIC_PTP = 0.5        # m/s; a window must vary at least this much in SPEED
KEY = "SPEED"
_RNG = np.random.default_rng(20261211)
_MULT = _RNG.integers(1, 2**63 - 1, size=WINDOW, dtype=np.uint64) | np.uint64(1)


def channel_set(rec: Recording) -> tuple:
    return tuple(sorted((n, rec.channels[n]["unit"], rec.channels[n]["rate_hz"])
                        for n in rec.channel_names()))


def window_hashes(x_bits: np.ndarray, x: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """64-bit linear hashes of every window of WINDOW samples (wrapping
    arithmetic), and a dynamic-content mask. Hash equality is only a
    candidate; matches are verified on the raw samples."""
    if len(x_bits) < WINDOW:
        return np.zeros(0, np.uint64), np.zeros(0, bool)
    v = np.lib.stride_tricks.sliding_window_view(x_bits.astype(np.uint64), WINDOW)
    with np.errstate(over="ignore"):
        h = (v * _MULT).sum(axis=1, dtype=np.uint64)
    xv = np.lib.stride_tricks.sliding_window_view(x, WINDOW)
    dyn = np.ptp(xv, axis=1) >= DYNAMIC_PTP
    return h, dyn


@dataclass
class Relation:
    a: str
    b: str
    kind: str
    overlap_s: float = 0.0
    offset_s: float = 0.0
    detail: str = ""


def _all_equal_prefix(a: Recording, b: Recording) -> bool:
    for n in a.channel_names():
        xa, xb = a.raw(n), b.raw(n)
        if len(xa) > len(xb) or not np.array_equal(xa, xb[: len(xa)]):
            return False
    return True


def _longest_verified_run(xa: np.ndarray, xb: np.ndarray, ia: int, ib: int) -> tuple[int, int, int]:
    """Extend an exact match at (ia, ib) in both directions; return
    (start_a, start_b, length)."""
    s = 0
    while ia - s - 1 >= 0 and ib - s - 1 >= 0 and xa[ia - s - 1] == xb[ib - s - 1]:
        s += 1
    e = 0
    while ia + e < len(xa) and ib + e < len(xb) and xa[ia + e] == xb[ib + e]:
        e += 1
    return ia - s, ib - s, s + e


def relate(a: Recording, b: Recording, cache: dict | None = None) -> Relation:
    if a.meta["sha256"] == b.meta["sha256"]:
        return Relation(a.id, b.id, "identical-file")
    same_set = channel_set(a) == channel_set(b)
    if same_set:
        la, lb = len(a.raw(KEY)), len(b.raw(KEY))
        if la == lb and _all_equal_prefix(a, b):
            return Relation(a.id, b.id, "identical-data", la / 60.0)
        if la < lb and _all_equal_prefix(a, b):
            return Relation(a.id, b.id, "prefix", la / 60.0, 0.0, f"{a.id} is a prefix of {b.id}")
        if lb < la and _all_equal_prefix(b, a):
            return Relation(b.id, a.id, "prefix", lb / 60.0, 0.0, f"{b.id} is a prefix of {a.id}")
    # partial overlap on the key channel at any offset
    cache = {} if cache is None else cache
    for r in (a, b):
        if r.id not in cache:
            bits = r.raw(KEY)
            cache[r.id] = (bits, *window_hashes(bits, r.series(KEY).x))
    xa, ha, da = cache[a.id]
    xb, hb, db = cache[b.id]
    if len(ha) == 0 or len(hb) == 0:
        return Relation(a.id, b.id, "distinct")
    common, ia, ib = np.intersect1d(ha[da], hb[db], return_indices=True)
    if len(common) == 0:
        return Relation(a.id, b.id, "distinct")
    pa = np.flatnonzero(da)[ia]
    pb = np.flatnonzero(db)[ib]
    best = (0, 0, 0)
    seen = set()
    for i, j in zip(pa, pb):
        if not np.array_equal(xa[i:i + WINDOW], xb[j:j + WINDOW]):
            continue  # hash collision
        off = int(j) - int(i)
        if off in seen:
            continue
        seen.add(off)
        run = _longest_verified_run(xa, xb, int(i), int(j))
        if run[2] > best[2]:
            best = run
    if best[2] / 60.0 >= MIN_OVERLAP_S:
        return Relation(a.id, b.id, "partial-overlap", best[2] / 60.0, (best[1] - best[0]) / 60.0,
                        f"{best[2]} samples verified, a[{best[0]}] = b[{best[1]}]")
    return Relation(a.id, b.id, "distinct", best[2] / 60.0, 0.0, "only short or static matches")


def families(recs: list[Recording], rels: list[Relation]) -> list[list[str]]:
    parent = {r.id: r.id for r in recs}

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x
    for rel in rels:
        if rel.kind != "distinct":
            parent[find(rel.a)] = find(rel.b)
    groups = {}
    for r in recs:
        groups.setdefault(find(r.id), []).append(r.id)
    return sorted((sorted(g) for g in groups.values()), key=lambda g: g[0])
