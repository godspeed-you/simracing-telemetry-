"""Investigation D on the real corpus: consistency of reference alignment
between the six consistent-complete laps (no ground truth exists).

    python3 research/experiments/d_align_real.py

Checks (none of them is a position-accuracy measurement):
  * anchor matching: counts and shape correlation
  * leave-one-anchor-out (LOAO): remove an interior anchor, predict it from
    its neighbours (interpolation error at doubled anchor spacing)
  * method disagreement against the anchored mapping
  * cycle consistency: A<-B<-C composed versus A<-C directly
  * corner-event differences per method (erasure check: DTW on SPEED should
    shrink real driving differences)
  * auxiliary: STEERANGLE correlation on the aligned distance grid (steering
    is not used by any method, but it is not independent of the geometry)
Detailed per-pair output and figures are private; the committed summary is
aggregated.
"""

import itertools
import time

import numpy as np

from common import private, public, write_json  # noqa: I001 (sets sys.path)
import real_laps
from simref import align, metrics

METHODS = ["distance", "normalized", "anchored", "dtw_curv", "dtw_speed", "deadreckon"]


def views(by_id, complete):
    out = []
    for iv in complete:
        ch = real_laps.channels(by_id[iv.rec])
        out.append((iv, ch, align.lap_view(ch, iv.t0, iv.t1, True)))
    return out


def u_fn(cur, m):
    """cur distance -> ref distance for a mapping (monotone, NaN-free part)."""
    ok = np.isfinite(m.u)
    return lambda d: np.interp(d, cur.d[ok], m.u[ok], left=np.nan, right=np.nan)


def loao(ref, cur, pairs):
    errs = []
    for i in range(1, len(pairs) - 1):
        rest = pairs[:i] + pairs[i + 1:]
        m = align.map_anchored(ref, cur, rest)
        f = u_fn(cur, m)
        errs.append(float(f(pairs[i][0]) - pairs[i][1]))
    return np.array(errs)


def corner_segments(ref, pairs):
    """Segments between midpoints of consecutive matched anchors, in ref and cur distance."""
    xr = np.array([p[1] for p in pairs])
    xc = np.array([p[0] for p in pairs])
    mr = np.concatenate([[0.0], 0.5 * (xr[1:] + xr[:-1]), [ref.length]])
    mc = np.concatenate([[0.0], 0.5 * (xc[1:] + xc[:-1]), [np.inf]])
    return [(mr[k], mr[k + 1], mc[k], mc[k + 1]) for k in range(len(pairs))]


def events_rel(view, lo_d, hi_d):
    lo_t, hi_t = np.interp([lo_d, min(hi_d, view.length)], view.d, view.t)
    return metrics.corner_events(view.channels, lo_t, hi_t)


def main():
    t_start = time.perf_counter()
    recs, by_id, complete = real_laps.load()
    vs = views(by_id, complete)
    n = len(vs)
    maps = {}
    rows = []
    runtimes = {m: [] for m in METHODS}
    for i, j in itertools.combinations(range(n), 2):
        (ivr, _, ref), (ivc, _, cur) = vs[i], vs[j]
        row = {"ref": real_laps.label(ivr), "cur": real_laps.label(ivc)}
        ms = {}
        for m in METHODS:
            t0 = time.perf_counter()
            ms[m] = align.METHODS[m](ref, cur)
            runtimes[m].append(time.perf_counter() - t0)
        maps[(i, j)] = ms
        pairs = ms["anchored"].info["pairs"]
        gr, kr = ref.kappa_grid()
        gc, kc = cur.kappa_grid()
        row.update(anchors_ref=len(align.find_anchors(gr, kr)), anchors_cur=len(align.find_anchors(gc, kc)),
                   anchors_matched=len(pairs), anchor_corr_min=float(min(p[2] for p in pairs)),
                   anchor_spacing_median_m=float(np.median(np.diff([p[1] for p in pairs]))),
                   anchor_spacing_max_m=float(np.max(np.diff([0.0] + [p[1] for p in pairs] + [ref.length]))))
        e = loao(ref, cur, pairs)
        row.update(loao_rms_m=float(np.sqrt(np.mean(e ** 2))), loao_p95_m=float(np.percentile(np.abs(e), 95)),
                   loao_max_m=float(np.max(np.abs(e))))
        ua = ms["anchored"].u
        dis = {}
        for m in METHODS:
            if m == "anchored":
                continue
            dd = ms[m].u - ua
            ok = np.isfinite(dd)
            dis[m] = {"rms_m": float(np.sqrt(np.mean(dd[ok] ** 2))), "max_m": float(np.max(np.abs(dd[ok]))),
                      "coverage": float(np.mean(ok))}
        row["disagreement_vs_anchored"] = dis
        # residual of every method at the matched anchors (anchored: 0 by construction)
        xc_a = np.array([p[0] for p in pairs])
        xr_a = np.array([p[1] for p in pairs])
        row["anchor_residual_rms_m"] = {m: float(np.sqrt(np.nanmean((u_fn(cur, ms[m])(xc_a) - xr_a) ** 2)))
                                        for m in METHODS if m != "anchored"}
        # disagreement on straights (|kappa| < 1/1000 on the ref grid) versus corners
        kap = np.interp(ua, gr, np.abs(np.nan_to_num(kr)))
        straight = kap < 1 / 1000.0
        row["dtw_curv_disagreement_rms_m"] = {
            "straight": float(np.sqrt(np.nanmean((ms["dtw_curv"].u - ua)[straight] ** 2))),
            "corner": float(np.sqrt(np.nanmean((ms["dtw_curv"].u - ua)[~straight] ** 2)))}
        row["length_ratio"] = cur.length / ref.length
        # steering correlation on the aligned grid (auxiliary)
        sr_t, sr = ref.channels["STEERANGLE"]
        sc_t, sc = cur.channels["STEERANGLE"]
        grid = np.arange(0, ref.length, 2.0)
        steer_ref = np.interp(np.interp(grid, ref.d, ref.t), sr_t, sr)
        st = {}
        for m in ("distance", "normalized", "anchored", "dtw_curv"):
            ok = np.isfinite(ms[m].u)
            dcur = np.interp(grid, ms[m].u[ok], cur.d[ok], left=np.nan, right=np.nan)
            g = np.isfinite(dcur)
            steer_cur = np.interp(np.interp(dcur[g], cur.d, cur.t), sc_t, sc)
            st[m] = float(np.corrcoef(steer_ref[g], steer_cur)[0, 1])
        row["steer_corr_aligned"] = st
        # corner events
        evs = []
        for lo_r, hi_r, lo_c, hi_c in corner_segments(ref, pairs):
            er = events_rel(ref, lo_r, hi_r)
            ec = events_rel(cur, lo_c, hi_c)
            for name in ("brake_on", "brake_off", "throttle_on", "full_throttle", "min_speed"):
                k = "t_" + name
                if k not in er or k not in ec:
                    continue
                dr = float(np.interp(er[k], ref.t, ref.d))
                dc = float(np.interp(ec[k], cur.t, cur.d))
                rec = {"event": name, "ref_m": dr}
                for m in METHODS:
                    rec[m] = float(u_fn(cur, ms[m])(dc) - dr)
                evs.append(rec)
        row["events"] = evs
        rows.append(row)
        print(f"{row['ref']} <- {row['cur']}: anchors {len(pairs)} loao rms {row['loao_rms_m']:.1f} "
              f"max {row['loao_max_m']:.1f}; dis norm {dis['normalized']['rms_m']:.1f} dtw_c {dis['dtw_curv']['rms_m']:.1f} "
              f"dtw_s {dis['dtw_speed']['rms_m']:.1f} dr {dis['deadreckon']['rms_m']:.1f}", flush=True)

    # cycle consistency: a <- b <- c versus a <- c
    cyc = []
    for a, b, c in itertools.combinations(range(n), 3):
        rec = {}
        for m in METHODS:
            f_ab = u_fn(vs[b][2], maps[(a, b)][m])
            f_bc = u_fn(vs[c][2], maps[(b, c)][m])
            f_ac = u_fn(vs[c][2], maps[(a, c)][m])
            dcur = vs[c][2].d
            e = f_ab(f_bc(dcur)) - f_ac(dcur)
            e = e[np.isfinite(e)]
            rec[m] = {"rms_m": float(np.sqrt(np.mean(e ** 2))), "max_m": float(np.max(np.abs(e)))}
        cyc.append(rec)

    # erasure: median |event difference| per method
    allev = [e for r in rows for e in r["events"]]
    erasure = {}
    for m in METHODS:
        x = np.array([e[m] for e in allev if e["event"] in ("brake_on", "throttle_on", "full_throttle")])
        x = x[np.isfinite(x)]
        erasure[m] = {"n": int(len(x)), "median_abs_m": float(np.median(np.abs(x))),
                      "p90_abs_m": float(np.percentile(np.abs(x), 90))}

    write_json(private("d_align_real_private.json"), {"rows": rows, "cycle": cyc})

    def agg(key, sub=None):
        vals = [r[key] if sub is None else r[key][sub] for r in rows]
        return {"median": float(np.median(vals)), "max": float(np.max(vals)), "min": float(np.min(vals))}

    summary = {
        "laps": len(vs), "pairs": len(rows), "triples": len(cyc),
        "lap_length_m": {"min": float(min(v[2].length for v in vs)), "max": float(max(v[2].length for v in vs))},
        "anchors_matched": agg("anchors_matched"), "anchor_corr_min": agg("anchor_corr_min"),
        "anchor_spacing_median_m": agg("anchor_spacing_median_m"), "anchor_spacing_max_m": agg("anchor_spacing_max_m"),
        "loao_rms_m": agg("loao_rms_m"), "loao_p95_m": agg("loao_p95_m"), "loao_max_m": agg("loao_max_m"),
        "disagreement_vs_anchored_rms_m": {m: {k: float(f(np.array([r["disagreement_vs_anchored"][m]["rms_m"] for r in rows])))
                                               for k, f in (("median", np.median), ("max", np.max))}
                                           for m in METHODS if m != "anchored"},
        "disagreement_vs_anchored_max_m": {m: float(max(r["disagreement_vs_anchored"][m]["max_m"] for r in rows))
                                           for m in METHODS if m != "anchored"},
        "steer_corr_aligned_median": {m: float(np.median([r["steer_corr_aligned"][m] for r in rows]))
                                      for m in ("distance", "normalized", "anchored", "dtw_curv")},
        "cycle_consistency": {m: {"rms_median_m": float(np.median([c[m]["rms_m"] for c in cyc])),
                                  "rms_max_m": float(np.max([c[m]["rms_m"] for c in cyc])),
                                  "max_m": float(np.max([c[m]["max_m"] for c in cyc]))} for m in METHODS},
        "anchor_residual_rms_m_median": {m: float(np.median([r["anchor_residual_rms_m"][m] for r in rows]))
                                         for m in METHODS if m != "anchored"},
        "dtw_curv_disagreement_rms_m_median": {k: float(np.median([r["dtw_curv_disagreement_rms_m"][k] for r in rows]))
                                               for k in ("straight", "corner")},
        "event_difference_by_method": erasure,
        "runtime_per_pair_s": {m: {"median": float(np.median(v)), "max": float(np.max(v))} for m, v in runtimes.items()},
        "runtime_total_s": time.perf_counter() - t_start,
    }
    write_json(public("d_align_real.json"), summary)
    figures(vs, maps)
    print(f"done in {summary['runtime_total_s']:.1f} s")


def figures(vs, maps):
    """Private figures (real data, outside Git)."""
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    (ivr, _, ref), (ivc, _, cur) = vs[0], vs[1]
    ms = maps[(0, 1)]
    fig, ax = plt.subplots(2, 1, figsize=(12, 7), sharex=True)
    for m in METHODS:
        if not np.any(np.isfinite(ms[m].u)):
            continue
        ax[0].plot(cur.d / 1000, ms[m].u - ms["anchored"].u, lw=1, label=m)
        ax[1].plot(cur.d / 1000, align.delta(ref, cur, ms[m]), lw=1, label=m)
    ax[0].set_ylim(-60, 60)
    ax[0].set_ylabel("u - u_anchored (m)")
    ax[1].set_ylabel("delta (s)")
    ax[1].set_xlabel("current lap distance (km)")
    ax[0].legend(ncol=3, fontsize=8)
    fig.tight_layout()
    fig.savefig(private("d_align_real_pair0.png"), dpi=100)
    plt.close(fig)


if __name__ == "__main__":
    main()
