"""Synthetic recordings in the research dump layout (meta.json + f32 files),
for deterministic tests of the corpus, lap and overlap code. No real data.

A recording is described by channel arrays at native rates; markers are LDX
marker times in microseconds (the inferred unit, see LAP-BOUNDARIES.md).
"""

from __future__ import annotations

import hashlib
import json
import os

import numpy as np

RATES = {"SPEED": 60.0, "ROTY": 20.0, "FUEL": 20.0, "RPMS": 60.0, "GEAR": 20.0,
         "BRAKE": 60.0, "THROTTLE": 60.0, "LAP_BEACON": 100.0}
UNITS = {"SPEED": "m/s", "ROTY": "rad/s", "FUEL": "L", "RPMS": "1/min", "GEAR": "no",
         "BRAKE": "%", "THROTTLE": "%", "LAP_BEACON": ".."}


def lap_signals(duration_s: float, v_lim: float = 16.4, v_max: float = 50.0, turns: float = -1.0,
                t_in: float = 5.0, standstill_s: float = 0.0, seed: int = 0) -> dict:
    """A run: optional standstill, a lap at varying speed that starts and
    ends at the limiter speed, total heading change `turns`. Returns arrays
    per channel at native rates and the two crossing times."""
    rng = np.random.default_rng(seed)
    t60 = np.arange(0, duration_s, 1 / 60.0)
    lap_t0 = standstill_s + t_in
    lap_t1 = duration_s - t_in
    v = np.full_like(t60, v_lim)
    v[t60 < standstill_s] = 0.0
    ramp = (t60 >= standstill_s) & (t60 < lap_t0)
    v[ramp] = v_lim * (t60[ramp] - standstill_s) / t_in
    inlap = (t60 >= lap_t0) & (t60 <= lap_t1)
    ph = (t60[inlap] - lap_t0) / (lap_t1 - lap_t0)
    v[inlap] = v_lim + (v_max - v_lim) * np.sin(np.pi * ph) ** 2 * (0.8 + 0.2 * np.cos(17 * np.pi * ph + rng.uniform(0, 6)))
    t20 = np.arange(0, duration_s, 1 / 20.0)
    yaw = np.zeros_like(t20)
    w = (t20 >= lap_t0) & (t20 <= lap_t1)
    yaw[w] = 2 * np.pi * turns / (lap_t1 - lap_t0)
    n20 = len(t20)
    return {"SPEED": v, "ROTY": yaw, "FUEL": np.full(n20, 40.0), "RPMS": np.full(len(t60), 5000.0),
            "GEAR": np.full(n20, 3.0), "BRAKE": np.zeros(len(t60)), "THROTTLE": np.full(len(t60), 50.0),
            "LAP_BEACON": np.zeros(int(duration_s * 100))}, (lap_t0, lap_t1)


def add_respawn(ch: dict, t: float, fuel_after: float = 39.75) -> dict:
    ch = {k: v.copy() for k, v in ch.items()}
    i20 = int(t * 20)
    ch["FUEL"][:i20] = fuel_after - 5.0
    ch["FUEL"][i20:] = fuel_after
    i60 = int(t * 60)
    ch["RPMS"][i60 - 10: i60 + 10] = 0.0
    return ch


def write_recording(dump: str, rid: str, ch: dict, markers_us: list[float] = (), header: dict | None = None,
                    car: str = "SynthCar", layout: str = "SynthLayout") -> None:
    d = os.path.join(dump, rid)
    os.makedirs(d, exist_ok=True)
    chans = []
    blob = hashlib.sha256()
    for i, (name, x) in enumerate(ch.items()):
        f = f"{i:03d}.f32"
        arr = np.asarray(x, dtype="<f4")
        arr.tofile(os.path.join(d, f))
        blob.update(arr.tobytes())
        chans.append({"index": i, "name": name, "unit": UNITS.get(name, ".."), "rate_hz": RATES.get(name, 60.0),
                      "available": int(len(arr)), "declared": int(len(arr)), "datatype": "f32",
                      "identity_conversion": True, "file": f})
    hdr = header or {}
    blob.update(json.dumps(hdr, sort_keys=True).encode())
    meta = {"sha256": blob.hexdigest(), "bytes": 0, "path": "synthetic", "folder_car": car, "folder_layout": layout,
            "header": hdr, "event": {}, "warnings": [], "channels": chans,
            "ldx": {"present": bool(markers_us), "markers": [
                {"group": "Beacons", "attributes": {"Time": f"{m:.6g}", "Name": "Manual Marker", "Flags": "13",
                                                    "ClassName": "BCN"}} for m in markers_us]}}
    with open(os.path.join(d, "meta.json"), "w") as f:
        json.dump(meta, f)
    idx_path = os.path.join(dump, "index.json")
    index = []
    if os.path.exists(idx_path):
        with open(idx_path) as f:
            index = json.load(f)
    index = [e for e in index if e["id"] != rid] + [{"id": rid, "sha256": meta["sha256"], "channels": len(chans)}]
    with open(idx_path, "w") as f:
        json.dump(index, f)
