"""Access to the private corpus written by research/ld-dump.

The dump directory is private (it holds file names and header dates). Code
here only exposes channel arrays and LDX markers; callers must not copy
private metadata into committed output.
"""

from __future__ import annotations

import json
import os
from dataclasses import dataclass, field
from functools import cached_property

import numpy as np

DEFAULT_DUMP = os.environ.get(
    "SIMREF_DUMP", os.path.expanduser("~/git/.simracing-inputs/spec003a/dump")
)


@dataclass
class Series:
    """One channel at its native rate. t[i] = i / rate (LD has no per-channel
    start offset; every channel is assumed to start at t = 0, see
    docs/formats/MOTEC-LD.md ambiguity 4)."""

    name: str
    unit: str
    rate: float
    x: np.ndarray

    @property
    def t(self) -> np.ndarray:
        return np.arange(len(self.x), dtype=np.float64) / self.rate

    def at(self, t: np.ndarray | float) -> np.ndarray:
        """Linear interpolation inside the sampled span; NaN outside
        (no extrapolation)."""
        return np.interp(t, self.t, self.x, left=np.nan, right=np.nan)

    def hold(self, t: np.ndarray | float) -> np.ndarray:
        """Previous-sample hold (for discrete channels such as GEAR)."""
        i = np.floor(np.asarray(t) * self.rate).astype(np.int64)
        out = np.full(np.shape(i), np.nan)
        ok = (i >= 0) & (i < len(self.x))
        out[ok] = self.x[i[ok]]
        return out


@dataclass
class Marker:
    time_raw: float
    name: str
    flags: str
    cls: str
    group: str | None

    def time_s(self, unit: float = 1e-6) -> float:
        return self.time_raw * unit

    @property
    def significant_digits(self) -> int:
        return 6

    def resolution_s(self, unit: float = 1e-6) -> float:
        """Quantization step implied by 6 significant digits."""
        if self.time_raw <= 0:
            return unit
        exp = int(np.floor(np.log10(self.time_raw)))
        return 10.0 ** (exp - 5) * unit


@dataclass
class Recording:
    id: str
    meta: dict
    dump: str
    _cache: dict = field(default_factory=dict, repr=False)

    @cached_property
    def channels(self) -> dict:
        return {c["name"]: c for c in self.meta["channels"]}

    @property
    def car(self) -> str:
        return self.meta.get("folder_car") or "unknown"

    @property
    def layout(self) -> str:
        return self.meta.get("folder_layout") or "unknown"

    def has(self, name: str) -> bool:
        c = self.channels.get(name)
        return bool(c and "file" in c and c.get("available", 0) > 0)

    def series(self, name: str) -> Series:
        if name not in self._cache:
            c = self.channels[name]
            x = np.fromfile(os.path.join(self.dump, self.id, c["file"]), dtype="<f4")
            self._cache[name] = Series(name, c["unit"], float(c["rate_hz"]), x.astype(np.float64))
        return self._cache[name]

    def raw(self, name: str) -> np.ndarray:
        """Raw f32 bit patterns (for exact identity checks)."""
        c = self.channels[name]
        return np.fromfile(os.path.join(self.dump, self.id, c["file"]), dtype="<u4")

    @property
    def duration_s(self) -> float:
        s = self.series("SPEED")
        return len(s.x) / s.rate

    @property
    def empty(self) -> bool:
        return not self.has("SPEED")

    @cached_property
    def markers(self) -> list[Marker]:
        out = []
        for m in self.meta.get("ldx", {}).get("markers", []):
            a = m["attributes"]
            if "Time" not in a:
                continue
            out.append(Marker(float(a["Time"]), a.get("Name", ""), a.get("Flags", ""),
                              a.get("ClassName", ""), m.get("group")))
        return sorted(out, key=lambda m: m.time_raw)

    def channel_names(self) -> list[str]:
        return [n for n in self.channels if self.has(n)]


def load_corpus(dump: str = DEFAULT_DUMP, include_empty: bool = False) -> list[Recording]:
    with open(os.path.join(dump, "index.json")) as f:
        index = json.load(f)
    recs = []
    for e in sorted(index, key=lambda e: e["id"]):
        with open(os.path.join(dump, e["id"], "meta.json")) as f:
            meta = json.load(f)
        r = Recording(e["id"], meta, dump)
        if include_empty or not r.empty:
            recs.append(r)
    return recs
