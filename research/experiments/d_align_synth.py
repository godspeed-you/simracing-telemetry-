"""Investigation D on synthetic ground truth.

    python3 research/experiments/d_align_synth.py [--quick]

Writes docs/research/results/d_align_synth.json and figures in
docs/research/figures/. Deterministic (fixed seeds).
"""

import sys
import time

import numpy as np

from common import PUBLIC_FIGURES, public, write_json
from simref import align, evaluate as E, synth as S

TRACKS = {"closed-6.7km": ("closed", 2, 12, 300.0), "closed-22.4km": ("closed", 7, 40, 330.0)}
METHODS = ["time", "distance", "normalized", "anchored", "dtw_curv", "dtw_speed", "deadreckon"]
PERT = S.Perturbation(brake_earlier_m={3: 25.0}, brake_decel_scale={5: 1.4},
                      corner_speed_scale={7: 0.9}, throttle_later_m={9: 30.0})
EVENT_CORNERS = [3, 5, 7, 9]
NOISY = dict(speed_noise=0.05, yaw_noise=0.005, yaw_bias=0.002, pedal_noise=0.005)


def scenarios(track):
    """name -> (ref kwargs, cur kwargs, cur boundary override)"""
    L = track.length
    base_ref = dict(line=S.Line(3.0, 11), sensor=S.Sensor(seed=1))
    out = {
        "S01 identical": (dict(), dict(), None),
        "S02 time offset": (dict(), dict(t_pre=9.3, phase=0.41), None),
        "S03 driver perturbations": (dict(), dict(pert=PERT), None),
        "S04 line difference 3 m": (base_ref, dict(line=S.Line(3.0, 12), sensor=S.Sensor(seed=2)), None),
        "S05 speed scale +0.5%": (dict(), dict(sensor=S.Sensor(speed_scale=0.005)), None),
        "S06 slip bias": (dict(), dict(sensor=S.Sensor(slip_gain=0.02)), None),
        "S07 combined realistic": (dict(line=S.Line(3.0, 11), sensor=S.Sensor(seed=1, **NOISY)),
                                   dict(pert=PERT, line=S.Line(3.0, 12), t_pre=6.1, phase=0.3,
                                        sensor=S.Sensor(speed_scale=0.003, slip_gain=0.01, seed=2, **NOISY)), None),
        "S08 line difference 6 m": (dict(line=S.Line(6.0, 11)), dict(line=S.Line(6.0, 12)), None),
        "S09 missing data 3 s, not bridged": (dict(), dict(pert=PERT), ("gap", 0.45, 3.0, False)),
        "S09b missing data 3 s, bridged": (dict(), dict(pert=PERT), ("gap", 0.45, 3.0, True)),
        "S13 drift: speed scale +1.5 % and line 3 m": (dict(line=S.Line(3.0, 11)),
                                                      dict(pert=PERT, line=S.Line(3.0, 12),
                                                           sensor=S.Sensor(speed_scale=0.015)), None),
        "S10 end boundary 60 m early, declared valid": (dict(), dict(pert=PERT), ("end_early", 60.0, True)),
        "S11 end boundary 60 m early, declared invalid": (dict(), dict(pert=PERT), ("end_early", 60.0, False)),
        "S12 partial recording (60 %)": (dict(), dict(pert=PERT), ("partial", 0.6)),
    }
    return out


def build(track, name, spec):
    rk, ck, ov = spec
    ref = S.simulate(track, **rk)
    cur = S.simulate(track, **ck)
    t1c, end_valid, bridge = cur.t_line1, True, False
    if ov is not None:
        if ov[0] == "gap":
            tg = cur.t_line0 + ov[1] * (cur.t_line1 - cur.t_line0)
            cur = S.with_gap(cur, tuple(cur.channels), tg, tg + ov[2])
            bridge = ov[3]
        elif ov[0] == "end_early":
            t1c = float(np.interp(track.length - ov[1], cur.truth_s, cur.truth_t))
            end_valid = ov[2]
        elif ov[0] == "partial":
            t1c = float(np.interp(ov[1] * track.length, cur.truth_s, cur.truth_t))
            end_valid = False
    rv = E.view(ref)
    cv = E.view(cur, t1=t1c, end_valid=end_valid, bridge=bridge)
    return ref, cur, rv, cv


def run_matrix():
    rows = []
    for tname, targs in TRACKS.items():
        track = S.make_track(*targs)
        for sname, spec in scenarios(track).items():
            ref, cur, rv, cv = build(track, sname, spec)
            for m in METHODS:
                r = E.evaluate(ref, cur, rv, cv, m, event_corners=EVENT_CORNERS)
                r.update(track=tname, scenario=sname)
                rows.append(r)
            print(f"{tname} {sname}: " + ", ".join(
                f"{r['method']}={r.get('pos_rms_m', float('nan')):.1f}" for r in rows[-len(METHODS):]), flush=True)
    return rows


def sensitivity():
    """Anchored and DTW parameter sweeps on S07 of the long track."""
    track = S.make_track(*TRACKS["closed-22.4km"])
    ref, cur, rv, cv = build(track, "S07", scenarios(track)["S07 combined realistic"])
    out = []
    for smooth in (0.0, 10.0, 30.0):
        for kmin in (1 / 300, 1 / 500, 1 / 1000):
            align.SMOOTH = smooth
            pairs = None
            orig = align.find_anchors

            def fa(g, k, k_min=kmin, sep_m=80.0):
                return orig(g, k, k_min, sep_m)
            align.find_anchors = fa
            try:
                t0 = time.perf_counter()
                m = align.map_anchored(rv, cv)
                rt = time.perf_counter() - t0
            finally:
                align.find_anchors = orig
            r = _score(ref, cur, rv, cv, m)
            out.append(dict(method="anchored", smooth_m=smooth, k_min=kmin, anchors=m.info["anchors"], runtime_s=rt, **r))
    align.SMOOTH = 10.0
    for tname in TRACKS:
        track = S.make_track(*TRACKS[tname])
        ref, cur, rv, cv = build(track, "S07", scenarios(track)["S07 combined realistic"])
        for centre in ("plateau", "centroid"):
            align.ANCHOR_CENTRE = centre
            for mc, sp in ((0.8, False), (0.9, True)):
                keep = align.SPACING_TOL_M
                align.SPACING_TOL_M = keep if sp else 1e9
                pairs = align.match_anchors(rv, cv, 250.0, mc)
                align.SPACING_TOL_M = keep
                m = align.map_anchored(rv, cv, pairs)
                out.append(dict(method="anchored", track=tname, anchor_centre=centre, min_corr=mc,
                                spacing_check=sp, anchors=len(pairs), **_score(ref, cur, rv, cv, m)))
        align.ANCHOR_CENTRE = "centroid"
        for min_corr in (0.7, 0.8, 0.9, 0.95):
            for tol in (100.0, 250.0, 500.0):
                for spacing in (True, False):
                    keep = align.SPACING_TOL_M
                    if not spacing:
                        align.SPACING_TOL_M = 1e9
                    try:
                        t0 = time.perf_counter()
                        pairs = align.match_anchors(rv, cv, tol, min_corr)
                        m = align.map_anchored(rv, cv, pairs)
                        rt = time.perf_counter() - t0
                    finally:
                        align.SPACING_TOL_M = keep
                    out.append(dict(method="anchored", track=tname, min_corr=min_corr, tol_m=tol,
                                    spacing_check=spacing, anchors=len(pairs), runtime_s=rt,
                                    **_score(ref, cur, rv, cv, m)))
    for band in (50.0, 150.0, 300.0, 600.0):
        for pen in (0.0, 0.01, 0.1):
            t0 = time.perf_counter()
            m = align.map_dtw(rv, cv, "curvature", band, pen)
            rt = time.perf_counter() - t0
            out.append(dict(method="dtw_curv", band_m=band, penalty=pen, runtime_s=rt, **_score(ref, cur, rv, cv, m)))
    return out


def _score(ref, cur, rv, cv, m):
    tau = rv.time_at(m.u)
    e = E.s_true(ref, tau + ref.t_line0) - E.s_true(cur, cv.t + cur.t_line0)
    ok = np.isfinite(e)
    return dict(pos_rms_m=float(np.sqrt(np.mean(e[ok] ** 2))), pos_max_m=float(np.max(np.abs(e[ok]))))


def figures(rows):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import os
    os.makedirs(PUBLIC_FIGURES, exist_ok=True)
    track = S.make_track(*TRACKS["closed-22.4km"])
    ref, cur, rv, cv = build(track, "S07", scenarios(track)["S07 combined realistic"])
    sc = E.s_true(cur, cv.t + cur.t_line0)
    fig, ax = plt.subplots(2, 1, figsize=(10, 7), sharex=True)
    tau_true = E.t_true(ref, sc) - ref.t_line0
    ax[1].plot(sc / 1000, cv.t - tau_true, "k", lw=2.5, label="true delta")
    for m in ["distance", "normalized", "anchored", "dtw_curv", "dtw_speed", "deadreckon"]:
        mp = align.METHODS[m](rv, cv)
        tau = rv.time_at(mp.u)
        e = E.s_true(ref, tau + ref.t_line0) - sc
        ax[0].plot(sc / 1000, e, lw=1, label=m)
        ax[1].plot(sc / 1000, cv.t - tau, lw=1, label=m)
    ax[0].set_ylabel("position error (m)")
    ax[0].set_ylim(-80, 80)
    ax[0].axhline(0, color="k", lw=0.5)
    ax[0].legend(ncol=3, fontsize=8)
    ax[0].set_title("Synthetic 22.4 km lap, scenario S07 (line, scale +0.3 %, slip, noise, driver changes)")
    ax[1].set_ylabel("delta (s), negative = current faster")
    ax[1].set_xlabel("true centreline progress (km)")
    ax[1].set_ylim(-2, 2)
    fig.tight_layout()
    fig.savefig(os.path.join(PUBLIC_FIGURES, "d-alignment-error-S07.png"), dpi=110)
    plt.close(fig)
    # event preservation: clean (S03) and realistic (S07), short track
    fig, axs = plt.subplots(2, 1, figsize=(10, 8))
    for ax, scen in zip(axs, ["S03 driver perturbations", "S07 combined realistic"]):
        sel = [r for r in rows if r["track"] == "closed-6.7km" and r["scenario"] == scen]
        keys = [(e["corner"], e["event"]) for e in sel[0]["events"] if abs(e["true_m"]) > 5]
        x = np.arange(len(keys))
        w = 0.11
        ax.bar(x - 3.5 * w, [next(e["true_m"] for e in sel[0]["events"] if (e["corner"], e["event"]) == k)
                             for k in keys], w, color="k", label="true")
        for i, r in enumerate(sel):
            ev = {(e["corner"], e["event"]): e["measured_m"] for e in r.get("events", [])}
            ax.bar(x + (i - 2.5) * w, [ev.get(k, np.nan) for k in keys], w, label=r["method"])
        ax.set_xticks(x, [f"c{c} {n}" for c, n in keys], rotation=20, fontsize=8)
        ax.set_ylabel("event position difference (m)")
        ax.set_title(f"Synthetic 6.7 km lap, {scen}: are deliberate driving differences preserved?", fontsize=10)
        ax.axhline(0, color="k", lw=0.5)
    axs[0].legend(ncol=4, fontsize=8)
    fig.tight_layout()
    fig.savefig(os.path.join(PUBLIC_FIGURES, "d-event-preservation.png"), dpi=110)
    plt.close(fig)


def main():
    t0 = time.perf_counter()
    rows = run_matrix()
    sens = [] if "--quick" in sys.argv else sensitivity()
    figures(rows)
    for r in rows:
        r.pop("pairs", None)
    write_json(public("d_align_synth.json"), {"rows": rows, "sensitivity": sens,
                                              "runtime_s": time.perf_counter() - t0,
                                              "methods": METHODS, "event_corners": EVENT_CORNERS})
    print(f"done in {time.perf_counter() - t0:.1f} s")


if __name__ == "__main__":
    main()
