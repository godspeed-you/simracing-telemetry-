"""A06: runtime and memory of the research algorithms on this machine.

    python3 research/experiments/g_performance.py [--synthetic-only]

Python/numpy timings are upper bounds for a native implementation; they
show orders of magnitude and scaling, not product performance.
"""

import os
import platform
import sys
import time
import tracemalloc

import numpy as np

from common import public, write_json
from simref import align, synth as S


def machine():
    info = {"python": platform.python_version(), "numpy": np.__version__, "machine": platform.machine(),
            "logical_cpus": os.cpu_count()}
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    info["cpu"] = line.split(":", 1)[1].strip()
                    break
        with open("/proc/meminfo") as f:
            info["mem_total_gib"] = round(int(f.readline().split()[1]) / 2 ** 20, 1)
    except OSError:
        pass
    return info


def timeit(fn, n=5):
    ts = []
    for _ in range(n):
        t0 = time.perf_counter()
        r = fn()
        ts.append(time.perf_counter() - t0)
    return float(np.median(ts)), r


def bench(ref_ch, ref_t0, ref_t1, cur_ch, cur_t0, cur_t1):
    out = {}
    out["lap_view_s"], ref = timeit(lambda: align.lap_view(ref_ch, ref_t0, ref_t1))
    cur = align.lap_view(cur_ch, cur_t0, cur_t1)
    out["kappa_grid_s"], (g, k) = timeit(ref.kappa_grid)
    out["find_anchors_s"], _ = timeit(lambda: align.find_anchors(g, k))
    out["match_anchors_s"], pairs = timeit(lambda: align.match_anchors(ref, cur))
    out["map_anchored_given_pairs_s"], _ = timeit(lambda: align.map_anchored(ref, cur, pairs))
    out["map_normalized_s"], _ = timeit(lambda: align.map_normalized(ref, cur))
    out["map_dtw_curv_s"], _ = timeit(lambda: align.map_dtw(ref, cur, "curvature"), n=3)
    # live lookup: one current sample -> anchored ref distance -> ref time
    xs = np.array([0.0] + [p[0] for p in pairs] + [cur.length])
    ys = np.array([0.0] + [p[1] for p in pairs] + [ref.length])
    dd, idx = np.unique(ref.d, return_index=True)
    tt = ref.t[idx]
    q = np.random.default_rng(1).uniform(0, cur.length, 20000)

    def scalar_loop():
        for d in q:
            i = np.searchsorted(xs, d)
            i = min(max(i, 1), len(xs) - 1)
            u = ys[i - 1] + (d - xs[i - 1]) * (ys[i] - ys[i - 1]) / (xs[i] - xs[i - 1])
            j = np.searchsorted(dd, u)
            j = min(max(j, 1), len(dd) - 1)
            _ = tt[j - 1] + (u - dd[j - 1]) * (tt[j] - tt[j - 1]) / (dd[j] - dd[j - 1])
    t, _ = timeit(scalar_loop, n=3)
    out["live_lookup_per_sample_us_python"] = t / len(q) * 1e6
    out["anchors"] = len(pairs)
    out["ref_samples_speed"] = int(len(ref.t))
    out["ref_length_m"] = ref.length
    # memory: a stored reference = native SPEED/ROTY/pedals/steer plus a 2 m curvature grid and the anchors
    tracemalloc.start()
    r2 = align.lap_view(ref_ch, ref_t0, ref_t1)
    g2, k2 = r2.kappa_grid()
    a2 = align.find_anchors(g2, k2)
    _, peak = tracemalloc.get_traced_memory()
    tracemalloc.stop()
    out["build_reference_peak_mib"] = peak / 2 ** 20
    stored = sum(np.asarray(x).nbytes for k_, (t_, x) in r2.channels.items()) + r2.t.nbytes + r2.d.nbytes + g2.nbytes + k2.nbytes
    out["reference_arrays_mib_float64"] = stored / 2 ** 20
    out["reference_arrays_mib_float32_estimate"] = stored / 2 / 2 ** 20
    out["anchor_count_ref"] = len(a2)
    return out


def main():
    res = {"machine": machine()}
    track = S.make_track("closed", 7, 40, 330.0)
    ref = S.simulate(track, line=S.Line(3.0, 11), sensor=S.Sensor(seed=1, speed_noise=0.05, yaw_noise=0.005))
    cur = S.simulate(track, line=S.Line(3.0, 12), sensor=S.Sensor(seed=2, speed_noise=0.05, yaw_noise=0.005))
    res["synthetic_22km"] = bench(ref.channels, ref.t_line0, ref.t_line1, cur.channels, cur.t_line0, cur.t_line1)
    if "--synthetic-only" not in sys.argv:
        import real_laps
        _, by_id, complete = real_laps.load()
        a, b = complete[0], complete[1]
        res["real_20_7km"] = bench(real_laps.channels(by_id[a.rec]), a.t0, a.t1,
                                   real_laps.channels(by_id[b.rec]), b.t0, b.t1)
    write_json(public("g_performance.json"), res)
    for k, v in res.items():
        print(k, v)


if __name__ == "__main__":
    main()
