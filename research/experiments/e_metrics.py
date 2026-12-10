"""Investigation E: comparison metrics, sample rate, thresholds, hysteresis.

    python3 research/experiments/e_metrics.py [--no-real]

Synthetic: event detection error against the 1 kHz truth at 20/60/100/200 Hz,
with pedal noise; spurious onsets with and without hysteresis; threshold
sensitivity. Real: pedal value statistics and 60 Hz versus decimated 20 Hz
event consistency on the complete laps (no ground truth).
"""

import sys
import time

import numpy as np

from common import PUBLIC_FIGURES, private, public, write_json
from simref import metrics as M, synth as S

RATES = (20.0, 60.0, 100.0, 200.0)
EVENTS = ("brake_on", "brake_off", "throttle_on", "full_throttle", "min_speed")
PERT = S.Perturbation(brake_earlier_m={3: 25.0}, brake_decel_scale={5: 1.4},
                      corner_speed_scale={7: 0.9}, throttle_later_m={9: 30.0})


def s_at(lap, t):
    return float(np.interp(t, lap.truth_t, lap.truth_s))


def detect(lap, th=M.Thresholds()):
    out = []
    for ev in lap.events:
        lo, hi = np.interp([ev["lo"], ev["hi"]], lap.truth_s, lap.truth_t)
        out.append(M.corner_events(lap.channels, lo, hi, th))
    return out


def rate_study(track):
    rows = []
    for rate in RATES:
        for noise in (0.0, 0.005, 0.02):
            for phase in (0.0, 0.25, 0.5, 0.75):
                lap = S.simulate(track, pert=PERT, phase=phase,
                                 rates=S.Rates(speed=rate, yaw=rate, pedals=rate, steer=rate, g=rate),
                                 sensor=S.Sensor(pedal_noise=noise, seed=int(rate * 10 + phase * 4)))
                det = detect(lap)
                for ev, dd in zip(lap.events, det):
                    for name in EVENTS:
                        if "s_" + name in ev and "t_" + name in dd:
                            rows.append(dict(rate_hz=rate, pedal_noise=noise, phase=phase, corner=ev["corner"],
                                             event=name, pos_err_m=s_at(lap, dd["t_" + name]) - ev["s_" + name]))
                        elif "s_" + name in ev:
                            rows.append(dict(rate_hz=rate, pedal_noise=noise, phase=phase, corner=ev["corner"],
                                             event=name, pos_err_m=None))
                    if "min_speed" in ev and "min_speed" in dd:
                        rows.append(dict(rate_hz=rate, pedal_noise=noise, phase=phase, corner=ev["corner"],
                                         event="min_speed_value", value_err_ms=dd["min_speed"] - ev["min_speed"]))
    return rows


def summarize_rates(rows):
    out = []
    for rate in RATES:
        for noise in (0.0, 0.005, 0.02):
            for name in EVENTS:
                e = [r["pos_err_m"] for r in rows if r["rate_hz"] == rate and r["pedal_noise"] == noise
                     and r["event"] == name]
                ok = np.array([x for x in e if x is not None])
                out.append(dict(rate_hz=rate, pedal_noise=noise, event=name, n=len(e), missed=len(e) - len(ok),
                                rms_m=float(np.sqrt(np.mean(ok ** 2))) if len(ok) else None,
                                p95_abs_m=float(np.percentile(np.abs(ok), 95)) if len(ok) else None,
                                max_abs_m=float(np.max(np.abs(ok))) if len(ok) else None))
            v = np.array([r["value_err_ms"] for r in rows if r["rate_hz"] == rate and r["pedal_noise"] == noise
                          and r["event"] == "min_speed_value"])
            out.append(dict(rate_hz=rate, pedal_noise=noise, event="min_speed_value", n=len(v),
                            rms_ms=float(np.sqrt(np.mean(v ** 2))), max_abs_ms=float(np.max(np.abs(v)))))
    return out


def hysteresis(track):
    """Spurious brake onsets over a full lap with pedal noise."""
    rows = []
    for noise in (0.01, 0.02, 0.03):
        lap = S.simulate(track, sensor=S.Sensor(pedal_noise=noise, seed=9))
        t, b = lap.channels["BRAKE"]
        true_on = int(np.sum((lap.truth_brake[1:] >= S.BRAKE_ON) & (lap.truth_brake[:-1] < S.BRAKE_ON)))
        for label, on, off, min_off in (("no hysteresis", 5.0, 5.0, 0.0), ("release 2 %", 5.0, 2.0, 0.0),
                                        ("release 2 % + 0.2 s", 5.0, 2.0, 0.2), ("onset 10 %, release 2 % + 0.2 s", 10.0, 2.0, 0.2)):
            n = len(M.rising(t, b, on, off, min_off, t[0], t[-1]))
            rows.append(dict(pedal_noise_pct=noise * 100, detector=label, onsets=n, true_onsets=true_on))
    return rows


def thresholds(track):
    """Event position shift versus threshold on the baseline and the
    perturbed lap; the shift largely cancels in lap-to-lap differences."""
    base = S.simulate(track)
    cur = S.simulate(track, pert=PERT)
    rows = []
    for on in (2.0, 5.0, 10.0, 20.0):
        th = M.Thresholds(brake_on=on, brake_off=min(2.0, on / 2))
        db, dc = detect(base, th), detect(cur, th)
        for k in (3, 5):
            if "t_brake_on" in db[k] and "t_brake_on" in dc[k]:
                rows.append(dict(threshold_pct=on, corner=k,
                                 base_brake_on_m=s_at(base, db[k]["t_brake_on"]),
                                 diff_m=s_at(cur, dc[k]["t_brake_on"]) - s_at(base, db[k]["t_brake_on"])))
    for thr in (10.0, 30.0, 50.0, 90.0, 98.0):
        th = M.Thresholds(throttle_on=thr)
        db, dc = detect(base, th), detect(cur, th)
        k = 9
        if "t_throttle_on" in db[k] and "t_throttle_on" in dc[k]:
            rows.append(dict(throttle_threshold_pct=thr, corner=k,
                             base_throttle_on_m=s_at(base, db[k]["t_throttle_on"]),
                             diff_m=s_at(cur, dc[k]["t_throttle_on"]) - s_at(base, db[k]["t_throttle_on"])))
    return rows


def real():
    import real_laps
    from simref import align
    recs, by_id, complete = real_laps.load()
    stats = []
    for r in recs:
        for name in ("BRAKE", "THROTTLE", "STEERANGLE"):
            x = r.series(name).x
            u = np.unique(x)
            stats.append(dict(rec=r.id[:8], ch=name, min=float(x.min()), max=float(x.max()),
                              frac_zero=float(np.mean(x == 0)), frac_max=float(np.mean(x == x.max())),
                              min_step=float(np.min(np.diff(u))) if len(u) > 1 else None, distinct=int(len(u))))
    # 60 Hz versus every third sample (20 Hz) on the complete laps, per corner segment
    diffs = []
    for iv in complete:
        ch = real_laps.channels(by_id[iv.rec])
        view = align.lap_view(ch, iv.t0, iv.t1)
        gr, kr = view.kappa_grid()
        anchors = [a for a, _ in align.find_anchors(gr, kr)]
        mids = np.concatenate([[0.0], 0.5 * (np.array(anchors[1:]) + np.array(anchors[:-1])), [view.length]])
        ch20 = {k: (t[::3], x[::3]) if k in ("SPEED", "BRAKE", "THROTTLE") else (t, x) for k, (t, x) in ch.items()}
        for lo_d, hi_d in zip(mids[:-1], mids[1:]):
            lo, hi = np.interp([lo_d, hi_d], view.d, view.t) + iv.t0
            e60 = M.corner_events(ch, lo, hi)
            e20 = M.corner_events(ch20, lo, hi)
            for name in EVENTS:
                k = "t_" + name
                if k in e60 and k in e20:
                    v = float(ch["SPEED"][1][int(e60[k] * 60)])
                    diffs.append(dict(event=name, dt_s=e20[k] - e60[k], dpos_m=(e20[k] - e60[k]) * v))
                elif k in e60 or k in e20:
                    diffs.append(dict(event=name, dt_s=None, dpos_m=None))
            if "min_speed" in e60 and "min_speed" in e20:
                diffs.append(dict(event="min_speed_value", dv_ms=e20["min_speed"] - e60["min_speed"]))
    return stats, diffs


def figure(summary):
    import os
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    os.makedirs(PUBLIC_FIGURES, exist_ok=True)
    fig, axs = plt.subplots(1, 2, figsize=(11, 4.2))
    for ax, noise in zip(axs, (0.0, 0.02)):
        for name in EVENTS:
            ys = [next(r["p95_abs_m"] for r in summary if r["rate_hz"] == rate and r["pedal_noise"] == noise
                       and r["event"] == name) for rate in RATES]
            ax.loglog(RATES, ys, "o-", label=name)
        ax.set_title(f"pedal noise {noise * 100:.0f} %", fontsize=10)
        ax.set_xlabel("sample rate (Hz)")
        ax.grid(True, which="both", lw=0.3)
    axs[0].set_ylabel("p95 |event position error| (m)")
    axs[0].legend(fontsize=8)
    fig.suptitle("Synthetic 22.4 km lap: event detection error versus sample rate (40 corners x 4 phases)")
    fig.tight_layout()
    fig.savefig(os.path.join(PUBLIC_FIGURES, "e-event-error-rate.png"), dpi=110)
    plt.close(fig)


def main():
    t0 = time.perf_counter()
    track = S.make_track("closed", 7, 40, 330.0)
    rows = rate_study(track)
    summary = summarize_rates(rows)
    res = {"rate_summary": summary, "hysteresis": hysteresis(track), "thresholds": thresholds(track)}
    figure(summary)
    if "--no-real" not in sys.argv:
        stats, diffs = real()
        write_json(private("e_metrics_real_private.json"), {"pedal_stats": stats, "rate_diffs": diffs})
        agg = {}
        for name in EVENTS:
            x = [d["dpos_m"] for d in diffs if d["event"] == name]
            ok = np.array([v for v in x if v is not None])
            agg[name] = {"n": len(x), "only_one_rate": len(x) - len(ok),
                         "median_abs_m": float(np.median(np.abs(ok))), "p95_abs_m": float(np.percentile(np.abs(ok), 95))}
        dv = np.array([d["dv_ms"] for d in diffs if d["event"] == "min_speed_value"])
        agg["min_speed_value"] = {"n": len(dv), "median_ms": float(np.median(dv)), "p95_abs_ms": float(np.percentile(np.abs(dv), 95))}
        pedal = {}
        for name in ("BRAKE", "THROTTLE", "STEERANGLE"):
            s = [x for x in stats if x["ch"] == name]
            steps = [x["min_step"] for x in s if x["min_step"] is not None]
            pedal[name] = {"min": min(x["min"] for x in s), "max": max(x["max"] for x in s),
                           "median_frac_zero": float(np.median([x["frac_zero"] for x in s])),
                           "min_step_min": float(min(steps)), "min_step_median": float(np.median(steps)),
                           "distinct_median": float(np.median([x["distinct"] for x in s]))}
        res["real"] = {"rate_60_vs_20hz": agg, "channel_values": pedal}
    res["runtime_s"] = time.perf_counter() - t0
    write_json(public("e_metrics.json"), res)
    print(f"done in {res['runtime_s']:.1f} s")


if __name__ == "__main__":
    main()
