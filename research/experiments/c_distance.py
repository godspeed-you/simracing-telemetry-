"""Investigation C: distance reconstruction.

    python3 research/experiments/c_distance.py [--no-real]

Synthetic part (ground truth = travelled path length of the 1 kHz model):
integration rule x rate x phase, noise, scale/slip, gaps, standstill creep,
reverse motion, driving line versus centreline.
Real part (no ground truth, consistency only): lap-distance repeatability,
SPEED versus wheel speeds, SPEED versus integrated G_LON, rate decimation,
standstill creep, reverse-gear distance.
"""

import sys
import time

import numpy as np

from common import PUBLIC_FIGURES, private, public, write_json
from simref import distance as D, synth as S

RATES = (20.0, 60.0, 100.0, 200.0)
RULES = {"rect_left": D.rect_left, "trapezoid": D.trapezoid, "simpson": D.simpson_uniform}


def _sigma_at(lap, t):
    return np.interp(t, lap.truth_t, lap.truth_sigma)


def integration_vs_rate(track):
    rows = []
    for rate in RATES:
        for phase in (0.0, 0.25, 0.5, 0.75):
            lap = S.simulate(track, rates=S.Rates(speed=rate), phase=phase)
            t, v = lap.channels["SPEED"]
            truth = _sigma_at(lap, t[-1]) - _sigma_at(lap, t[0])
            for name, f in RULES.items():
                d = f(t, v)
                # error profile along the lap (removes the common end effect)
                prof = d - (_sigma_at(lap, t) - _sigma_at(lap, t[0]))
                rows.append(dict(rate_hz=rate, phase=phase, rule=name, total_err_m=float(d[-1] - truth),
                                 max_abs_err_m=float(np.max(np.abs(prof))), length_m=float(truth)))
    return rows


def noise_scale_slip(track):
    rows = []
    for label, sensor in (("noise 0.05 m/s", S.Sensor(speed_noise=0.05, seed=3)),
                          ("noise 0.2 m/s", S.Sensor(speed_noise=0.2, seed=3)),
                          ("scale +0.5 %", S.Sensor(speed_scale=0.005)),
                          ("slip gain 0.02 s", S.Sensor(slip_gain=0.02))):
        lap = S.simulate(track, sensor=sensor)
        t, v = lap.channels["SPEED"]
        w = (t >= lap.t_line0) & (t <= lap.t_line1)
        d = D.trapezoid(t[w], v[w])
        truth = _sigma_at(lap, t[w][-1]) - _sigma_at(lap, t[w][0])
        prof = d - (_sigma_at(lap, t[w]) - _sigma_at(lap, t[w][0]))
        rows.append(dict(case=label, lap_err_m=float(d[-1] - truth), lap_err_rel=float((d[-1] - truth) / truth),
                         max_abs_err_m=float(np.max(np.abs(prof)))))
    return rows


def gaps(track):
    """Remove SPEED for 1 s / 3 s on a straight and in a braking zone."""
    lap = S.simulate(track)
    t, v = lap.channels["SPEED"]
    ev = lap.events[3]
    t_brake = float(np.interp(ev["s_brake_on"], lap.truth_s, lap.truth_t))
    # a straight: middle between corner 1 exit and corner 2 braking
    t_str = float(np.interp(0.5 * (lap.events[1]["s_full_throttle"] + lap.events[2]["s_brake_on"]),
                            lap.truth_s, lap.truth_t))
    rows = []
    for where, tg in (("straight", t_str), ("braking zone", t_brake)):
        for dur in (1.0, 3.0):
            keep = (t < tg) | (t > tg + dur)
            tt, vv = t[keep], v[keep]
            truth = _sigma_at(lap, tt[-1]) - _sigma_at(lap, tt[0])
            for bridge in (False, True):
                r = D.gap_aware(tt, vv, 0.1, bridge=bridge)
                rows.append(dict(where=where, gap_s=dur, bridged=bridge, err_m=float(r.d[-1] - truth),
                                 reported_unknown_m=float(r.unknown_m)))
            naive = D.trapezoid(tt, vv)  # integrates straight across the gap
            rows.append(dict(where=where, gap_s=dur, bridged="naive trapezoid", err_m=float(naive[-1] - truth),
                             reported_unknown_m=0.0))
    return rows


def standstill_and_reverse():
    """Analytic manoeuvre at 60 Hz: drive 50 m, stop 10 s (sensor noise
    clipped at 0 like a magnitude channel), reverse 10 m, drive 50 m."""
    rate = 60.0
    seg = []
    def ramp(v0, v1, dur):
        n = int(dur * rate)
        return np.linspace(v0, v1, n, endpoint=False)
    sgn = []
    for a, b, dur, s in ((0, 10, 5, 1), (10, 0, 5, 1), (0, 0, 10, 0), (0, 2, 5, -1), (2, 0, 5, -1), (0, 10, 5, 1), (10, 10, 2.5, 1)):
        x = ramp(a, b, dur)
        seg.append(x)
        sgn.append(np.full(len(x), s))
    v = np.concatenate(seg)
    s = np.concatenate(sgn)
    t = np.arange(len(v)) / rate
    signed = D.trapezoid(t, v * s)
    rows = []
    for noise in (0.0, 0.02, 0.1):
        rng = np.random.default_rng(5)
        vm = np.maximum(0.0, np.abs(v) + rng.normal(0, noise, len(v))) if noise else np.abs(v)
        d = D.trapezoid(t, vm)
        stop = s == 0
        creep = float(np.sum(0.5 * (vm[1:] + vm[:-1]) * np.diff(t) * stop[1:]))
        rev_m = float(np.sum(0.5 * (np.abs(v[1:]) + np.abs(v[:-1])) * np.diff(t) * (s[1:] < 0)))
        rows.append(dict(noise_ms=noise, magnitude_distance_m=float(d[-1]), net_progress_m=float(signed[-1]),
                         error_m=float(d[-1] - signed[-1]), reverse_distance_m=rev_m, standstill_creep_m=creep))
    return rows


def line_vs_centreline(track):
    rows = []
    for amp in (0.0, 1.5, 3.0, 6.0):
        lap = S.simulate(track, line=S.Line(amp, 11))
        rows.append(dict(line_amplitude_m=amp, path_m=lap.meta["path_length"],
                         centreline_m=track.length,
                         rel_diff=lap.meta["path_length"] / track.length - 1))
    return rows


# ------------------------------------------------------------------ real

def real():
    from common import RESEARCH  # noqa: F401
    import real_laps
    from simref import corpus
    recs, by_id, complete = real_laps.load()
    out = {}
    # lap-distance repeatability per rule and decimated rate
    rep = []
    for iv in complete:
        sp = by_id[iv.rec].series("SPEED")
        w = (sp.t >= iv.t0) & (sp.t <= iv.t1)
        t, v = sp.t[w], sp.x[w]
        r = dict(lap=real_laps.label(iv))
        for name, f in RULES.items():
            r[name] = float(f(t, v)[-1])
        for k, hz in ((3, 20.0),):
            r[f"trapezoid_{int(hz)}hz"] = float(D.trapezoid(t[::k], v[::k])[-1])
        # wheel speeds (200 Hz): mean of the four ground speeds and of WHEEL_SPEED
        for fam in ("WHEEL_SPEED", "WHEEL_GROUND_SPEED"):
            names = [f"{fam}_{c}" for c in ("LF", "RF", "LR", "RR")]
            if all(by_id[iv.rec].has(n) for n in names):
                ss = [by_id[iv.rec].series(n) for n in names]
                ww = (ss[0].t >= iv.t0) & (ss[0].t <= iv.t1)
                vals = [float(D.trapezoid(s.t[ww], s.x[ww])[-1]) for s in ss]
                r[fam.lower() + "_each"] = vals
                r[fam.lower() + "_mean"] = float(np.mean(vals))
        rep.append(r)
    out["lap_distance"] = rep
    # SPEED versus integrated G_LON over 2 s windows (moving, unit check of G_*)
    fits = []
    for iv in complete:
        rec = by_id[iv.rec]
        sp, gl = rec.series("SPEED"), rec.series("G_LON")
        tw = np.arange(iv.t0, iv.t1 - 2.0, 2.0)
        dv = sp.at(tw + 2.0) - sp.at(tw)
        gi = np.interp(np.concatenate([tw, tw + 2.0]), gl.t, D.trapezoid(gl.t, gl.x))
        ig = gi[len(tw):] - gi[: len(tw)]
        ok = np.isfinite(dv) & np.isfinite(ig) & (sp.at(tw) > 10)
        slope = float(np.sum(dv[ok] * ig[ok]) / np.sum(ig[ok] ** 2))
        fits.append(dict(lap=real_laps.label(iv), dv_per_int_glon=slope, corr=float(np.corrcoef(dv[ok], ig[ok])[0, 1]),
                         n=int(np.sum(ok))))
    out["speed_vs_glon"] = fits
    # standstill creep and reverse gear over the unique recordings
    creep, rev = [], []
    for r in recs:
        sp = r.series("SPEED")
        dt = 1 / sp.rate
        stopped = sp.x < 0.5
        creep.append(dict(rec=r.id[:8], stopped_s=float(np.sum(stopped) * dt),
                          creep_m=float(np.sum(sp.x[stopped]) * dt), min_speed=float(sp.x.min())))
        if r.has("GEAR"):
            g = r.series("GEAR")
            rg = g.hold(sp.t) == -1
            if np.any(rg):
                rev.append(dict(rec=r.id[:8], reverse_s=float(np.sum(rg) * dt),
                                reverse_distance_m=float(np.sum(sp.x[rg]) * dt),
                                max_speed_in_reverse=float(np.max(sp.x[rg]))))
    out["standstill"] = creep
    out["reverse_gear"] = rev
    return out


def figures(rate_rows, gap_rows):
    import os
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    os.makedirs(PUBLIC_FIGURES, exist_ok=True)
    fig, ax = plt.subplots(figsize=(8, 4.5))
    for rule in RULES:
        xs, ys = [], []
        for rate in RATES:
            e = [abs(r["total_err_m"]) for r in rate_rows if r["rule"] == rule and r["rate_hz"] == rate]
            xs.append(rate)
            ys.append(max(e))
        ax.loglog(xs, ys, "o-", label=rule)
    ax.set_xlabel("SPEED sample rate (Hz)")
    ax.set_ylabel("worst |lap distance error| over 4 phases (m)")
    ax.set_title("Synthetic 22.4 km lap: integration rule and rate (noise-free)")
    ax.grid(True, which="both", lw=0.3)
    ax.legend()
    fig.tight_layout()
    fig.savefig(os.path.join(PUBLIC_FIGURES, "c-integration-rate.png"), dpi=110)
    plt.close(fig)


def main():
    t_start = time.perf_counter()
    track = S.make_track("closed", 7, 40, 330.0)
    res = {"track_length_m": track.length}
    res["integration_vs_rate"] = integration_vs_rate(track)
    res["noise_scale_slip"] = noise_scale_slip(track)
    res["gaps"] = gaps(track)
    res["standstill_reverse"] = standstill_and_reverse()
    res["line_vs_centreline"] = line_vs_centreline(track)
    figures(res["integration_vs_rate"], res["gaps"])
    if "--no-real" not in sys.argv:
        rl = real()
        write_json(private("c_distance_real_private.json"), rl)
        L = np.array([[r["rect_left"], r["trapezoid"], r["simpson"], r["trapezoid_20hz"]] for r in rl["lap_distance"]])
        ws = [r for r in rl["lap_distance"] if "wheel_ground_speed_mean" in r]
        res["real"] = {
            "laps": len(rl["lap_distance"]),
            "trapezoid_m": {"min": float(L[:, 1].min()), "max": float(L[:, 1].max()),
                            "spread_rel": float((L[:, 1].max() - L[:, 1].min()) / np.median(L[:, 1]))},
            "rule_difference_m": {"rect_left_minus_trapezoid_max_abs": float(np.max(np.abs(L[:, 0] - L[:, 1]))),
                                  "simpson_minus_trapezoid_max_abs": float(np.max(np.abs(L[:, 2] - L[:, 1]))),
                                  "trapezoid_20hz_minus_60hz_max_abs": float(np.max(np.abs(L[:, 3] - L[:, 1])))},
            "wheel_ground_speed_mean_over_speed": [float(r["wheel_ground_speed_mean"] / r["trapezoid"]) for r in ws],
            "wheel_speed_mean_over_speed": [float(r["wheel_speed_mean"] / r["trapezoid"]) for r in ws if "wheel_speed_mean" in r],
            "wheel_ground_each_over_speed": [[float(x / r["trapezoid"]) for x in r["wheel_ground_speed_each"]] for r in ws],
            "speed_vs_integrated_glon_slope": [f["dv_per_int_glon"] for f in rl["speed_vs_glon"]],
            "speed_vs_integrated_glon_corr": [f["corr"] for f in rl["speed_vs_glon"]],
            "standstill": {"recordings": len(rl["standstill"]),
                           "total_stopped_s": float(sum(c["stopped_s"] for c in rl["standstill"])),
                           "total_creep_m": float(sum(c["creep_m"] for c in rl["standstill"])),
                           "min_speed_any": float(min(c["min_speed"] for c in rl["standstill"]))},
            "reverse_gear": {"recordings": len(rl["reverse_gear"]),
                             "total_s": float(sum(r["reverse_s"] for r in rl["reverse_gear"])),
                             "total_distance_m": float(sum(r["reverse_distance_m"] for r in rl["reverse_gear"])),
                             "max_speed_ms": float(max([r["max_speed_in_reverse"] for r in rl["reverse_gear"]] or [0]))},
        }
    res["runtime_s"] = time.perf_counter() - t_start
    write_json(public("c_distance.json"), res)
    print(f"done in {res['runtime_s']:.1f} s")


if __name__ == "__main__":
    main()
