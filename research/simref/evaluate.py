"""Ground-truth evaluation of alignment methods on synthetic laps."""

from __future__ import annotations

import time

import numpy as np

from . import align, metrics, synth


def view(lap: synth.Lap, t0: float | None = None, t1: float | None = None, end_valid: bool = True,
         bridge: bool = False) -> align.LapView:
    return align.lap_view(lap.channels, lap.t_line0 if t0 is None else t0,
                          lap.t_line1 if t1 is None else t1, end_valid, bridge=bridge)


def s_true(lap: synth.Lap, t_rec: np.ndarray) -> np.ndarray:
    return np.interp(t_rec, lap.truth_t, lap.truth_s, left=np.nan, right=np.nan)


def t_true(lap: synth.Lap, s: np.ndarray) -> np.ndarray:
    return np.interp(s, lap.truth_s, lap.truth_t, left=np.nan, right=np.nan)


def evaluate(ref_lap: synth.Lap, cur_lap: synth.Lap, ref: align.LapView, cur: align.LapView,
             method: str, t0r: float | None = None, t0c: float | None = None,
             event_corners: list[int] | None = None) -> dict:
    t0r = ref_lap.t_line0 if t0r is None else t0r
    t0c = cur_lap.t_line0 if t0c is None else t0c
    t_start = time.perf_counter()
    m = align.METHODS[method](ref, cur)
    runtime = time.perf_counter() - t_start
    tau = ref.time_at(m.u)                               # matched ref time (rel)
    sc = s_true(cur_lap, cur.t + t0c)                    # true centreline position of cur samples
    sr = s_true(ref_lap, tau + t0r)                      # true position of the matched ref instant
    e_pos = sr - sc
    tau_true = t_true(ref_lap, sc) - t0r
    e_dt = tau_true - tau                                # delta error (s)
    ok = np.isfinite(e_pos)
    out = {"method": method, "runtime_s": runtime, "coverage": float(np.mean(ok)), **{
        k: v for k, v in m.info.items() if k != "pairs"}}
    if np.any(ok):
        a = np.abs(e_pos[ok])
        out.update(pos_rms_m=float(np.sqrt(np.mean(e_pos[ok] ** 2))), pos_p95_m=float(np.percentile(a, 95)),
                   pos_max_m=float(a.max()),
                   delta_rms_s=float(np.sqrt(np.nanmean(e_dt[ok] ** 2))),
                   delta_max_s=float(np.nanmax(np.abs(e_dt[ok]))))
        last = np.flatnonzero(ok)[-1]
        out["delta_end_err_s"] = float(e_dt[last])
        out["delta_end_true_s"] = float(cur.t[last] - tau_true[last])
    # event preservation: measured vs true difference of event positions
    if event_corners is not None:
        evs = []
        for k in event_corners:
            er, ec = ref_lap.events[k], cur_lap.events[k]
            lo_r, hi_r = np.interp([er["lo"], er["hi"]], ref_lap.truth_s, ref_lap.truth_t)
            lo_c, hi_c = np.interp([ec["lo"], ec["hi"]], cur_lap.truth_s, cur_lap.truth_t)
            dr = metrics.corner_events(ref_lap.channels, lo_r, hi_r)
            dc = metrics.corner_events(cur_lap.channels, lo_c, hi_c)
            for name in ("brake_on", "brake_off", "throttle_on", "full_throttle", "min_speed"):
                key = "t_" + name
                if key in dr and key in dc:
                    tc_rel = dc[key] - t0c
                    tr_rel = dr[key] - t0r
                    if not (cur.t[0] <= tc_rel <= cur.t[-1]):
                        continue  # event outside the evaluated current interval
                    u_e = np.interp(np.interp(tc_rel, cur.t, cur.d), cur.d, m.u)
                    tau_e = ref.time_at(np.array([u_e]))[0]
                    if not np.isfinite(tau_e):
                        continue
                    meas = float(s_true(ref_lap, np.array([tau_e + t0r]))[0] - s_true(ref_lap, np.array([dr[key]]))[0])
                    true = float(s_true(cur_lap, np.array([dc[key]]))[0] - s_true(ref_lap, np.array([dr[key]]))[0])
                    evs.append({"corner": k, "event": name, "true_m": true, "measured_m": meas,
                                "error_m": meas - true, "true_dt_s": float(tc_rel - tr_rel)})
        out["events"] = evs
    return out
