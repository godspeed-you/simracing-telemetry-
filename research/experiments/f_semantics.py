"""Investigation F: channel semantics for SPEC-004 preparation.

    python3 research/experiments/f_semantics.py

Everything here is inferred from internal consistency of the recordings;
nothing is confirmed by AC EVO documentation or controlled tests. Uses the
unique-driving recordings (family representatives) and moving samples.
Writes a private detail file and an aggregated public summary.
"""

import collections
import hashlib
import time

import numpy as np

from common import private, public, write_json
from simref import corpus, distance as D, geometry, overlap

G0 = 9.80665
WHEELS = ("LF", "RF", "LR", "RR")


def unique_recordings():
    recs = corpus.load_corpus()
    by_id = {r.id: r for r in recs}
    cache = {}
    rels = [overlap.relate(a, b, cache) for i, a in enumerate(recs) for b in recs[i + 1:]]
    reps = []
    for g in overlap.families(recs, rels):
        reps.append(by_id[max(g, key=lambda i: by_id[i].duration_s)])
    return recs, reps


def at(rec, name, t):
    return rec.series(name).at(t)


def ols(x, y):
    """slope of y on x through the origin, and of x on y (inverted), plus r."""
    b_yx = float(np.sum(x * y) / np.sum(x * x))
    b_xy = float(np.sum(x * y) / np.sum(y * y))
    return {"slope_y_on_x": b_yx, "slope_inverse_x_on_y": 1 / b_xy, "corr": float(np.corrcoef(x, y)[0, 1]),
            "n": int(len(x))}


def main():
    t_start = time.perf_counter()
    recs, reps = unique_recordings()
    out = {"recordings_all": len(recs), "recordings_unique": len(reps)}

    # ---- zero / constant channels across all 42 recordings
    const = collections.Counter()
    for r in recs:
        for n in r.channel_names():
            x = r.series(n).x
            if np.all(x == 0):
                const[(n, "all zero")] += 1
            elif np.all(x == x[0]):
                const[(n, "constant")] += 1
    out["constant_channels"] = {f"{n} ({k})": v for (n, k), v in sorted(const.items())}

    # ---- G units and signs (20 Hz grid of G_*; moving > 10 m/s)
    lat, lon = [], []
    for r in reps:
        g = r.series("G_LAT")
        t = g.t
        v = at(r, "SPEED", t)
        w = at(r, "ROTY", t)
        mv = v > 10
        lat.append((g.x[mv], (v * w)[mv] / G0))
        # longitudinal: dv over 1 s windows against integrated G_LON
        gl = r.series("G_LON")
        tw = np.arange(1.0, r.duration_s - 2.0, 1.0)
        dv = at(r, "SPEED", tw + 1.0) - at(r, "SPEED", tw)
        cum = D.trapezoid(gl.t, gl.x)
        ig = np.interp(tw + 1.0, gl.t, cum) - np.interp(tw, gl.t, cum)
        ok = np.isfinite(dv) & (at(r, "SPEED", tw) > 10) & (at(r, "SPEED", tw + 1.0) > 10)
        lon.append((ig[ok] * G0, dv[ok]))
    gx = np.concatenate([a for a, _ in lat])
    vr = np.concatenate([b for _, b in lat])
    out["g_lat_vs_speed_times_yaw_over_g0"] = ols(vr, gx)
    out["g_lat_abs_p999"] = float(np.percentile(np.abs(gx), 99.9))
    ilon = np.concatenate([a for a, _ in lon])
    dv = np.concatenate([b for _, b in lon])
    out["speed_change_vs_integrated_g_lon_times_g0"] = ols(ilon, dv)

    # same fit restricted to the six consistent-complete laps (no respawns/spins)
    import real_laps
    _, by_id_c, complete_c = real_laps.load()
    cx, cy = [], []
    for iv in complete_c:
        r = by_id_c[iv.rec]
        g = r.series("G_LAT")
        w = (g.t >= iv.t0) & (g.t <= iv.t1)
        t = g.t[w]
        cx.append(at(r, "SPEED", t) * at(r, "ROTY", t) / G0)
        cy.append(g.x[w])
    out["g_lat_vs_speed_times_yaw_over_g0_complete_laps"] = ols(np.concatenate(cx), np.concatenate(cy))

    # ---- steering sign versus yaw
    st = []
    for r in reps:
        s = r.series("STEERANGLE")
        tt = r.series("ROTY").t
        v = at(r, "SPEED", tt)
        mv = v > 10
        st.append((r.series("ROTY").x[mv], s.at(tt)[mv], v[mv]))
    yaw = np.concatenate([a for a, _, _ in st])
    steer = np.concatenate([b for _, b, _ in st])
    vv = np.concatenate([c for _, _, c in st])
    kappa = yaw / vv
    out["steer_vs_yaw_corr"] = float(np.corrcoef(yaw, steer)[0, 1])
    out["steer_vs_curvature_corr"] = float(np.corrcoef(kappa, steer)[0, 1])
    low = vv < 25
    k_fit = ols(kappa[low & (np.abs(kappa) < 0.05)], steer[low & (np.abs(kappa) < 0.05)])
    out["steer_deg_per_curvature_low_speed"] = k_fit
    out["steer_range_deg"] = [float(steer.min()), float(steer.max())]

    # ---- heading over the six complete laps, wheel ordering and track width
    import real_laps
    _, by_id, complete = real_laps.load()
    laps = []
    for iv in complete:
        r = by_id[iv.rec]
        row = {"turns": iv.turns}
        if all(r.has(f"WHEEL_GROUND_SPEED_{c}") for c in WHEELS):
            d = {}
            for c in WHEELS:
                s = r.series(f"WHEEL_GROUND_SPEED_{c}")
                w = (s.t >= iv.t0) & (s.t <= iv.t1)
                d[c] = float(D.trapezoid(s.t[w], s.x[w])[-1])
            row["left_minus_right_front_m"] = d["LF"] - d["RF"]
            row["left_minus_right_rear_m"] = d["LR"] - d["RR"]
            # distance difference = track width x heading change (rad); heading change = 2 pi turns
            row["implied_track_width_front_m"] = -(d["LF"] - d["RF"]) / (2 * np.pi * iv.turns)
            row["implied_track_width_rear_m"] = -(d["LR"] - d["RR"]) / (2 * np.pi * iv.turns)
        laps.append(row)
    out["complete_laps"] = laps

    # ---- wheel speeds: outer wheel faster in turns; radius; slip ratio; SPEED nature
    wr = collections.defaultdict(list)
    for r in reps:
        if not all(r.has(f"WHEEL_GROUND_SPEED_{c}") for c in WHEELS):
            continue
        t = r.series("WHEEL_GROUND_SPEED_LF").t
        v = at(r, "SPEED", t)
        yawr = at(r, "ROTY", t)
        mv = v > 15
        gs = {c: r.series(f"WHEEL_GROUND_SPEED_{c}").x for c in WHEELS}
        ws = {c: r.series(f"WHEEL_SPEED_{c}").x for c in WHEELS} if all(r.has(f"WHEEL_SPEED_{c}") for c in WHEELS) else None
        om = {c: r.series(f"WHEEL_ANG_SPEED_{c}").x for c in WHEELS} if all(r.has(f"WHEEL_ANG_SPEED_{c}") for c in WHEELS) else None
        sr = {c: r.series(f"WHEEL_SR_{c}").x for c in WHEELS} if all(r.has(f"WHEEL_SR_{c}") for c in WHEELS) else None
        mv = mv & np.isfinite(yawr) & np.isfinite(v)
        wr["lr_front"].append(((gs["LF"] - gs["RF"])[mv], yawr[mv]))
        wr["lr_rear"].append(((gs["LR"] - gs["RR"])[mv], yawr[mv]))
        wr["speed_vs_mean_ground"].append((v[mv], np.mean([gs[c][mv] for c in WHEELS], axis=0)))
        if ws is not None and om is not None:
            for c in WHEELS:
                ok = mv & (np.abs(om[c]) > 1)
                wr["radius_" + c].append(ws[c][ok] / om[c][ok])
        if ws is not None and sr is not None:
            for c in WHEELS:
                ok = mv & (gs[c] > 15)
                wr["sr_" + c].append(((ws[c][ok] - gs[c][ok]) / gs[c][ok], sr[c][ok]))
        if ws is not None:
            # lock-up: mean front wheel speed < 70 % of SPEED while braking hard
            gl = at(r, "G_LON", t)
            lock = mv & ((ws["LF"] + ws["RF"]) / 2 < 0.7 * v) & (gl < -0.5)
            wr["lockup_samples"].append(np.array([np.sum(lock)]))
            wr["lockup_speed_over_ground"].append(v[lock] / np.mean([gs[c][lock] for c in WHEELS], axis=0))
            fw = (ws["LF"][lock] + ws["RF"][lock]) / 2
            wr["lockup_speed_over_wheel"].append(v[lock][fw > 0.5] / fw[fw > 0.5])
    if wr:
        def cat(k, i=None):
            return np.concatenate([x if i is None else x[i] for x in wr[k]])
        out["wheels"] = {
            "corr_LF_minus_RF_ground_speed_vs_yaw": float(np.corrcoef(cat("lr_front", 0), cat("lr_front", 1))[0, 1]),
            "corr_LR_minus_RR_ground_speed_vs_yaw": float(np.corrcoef(cat("lr_rear", 0), cat("lr_rear", 1))[0, 1]),
            "speed_over_mean_ground_speed_median": float(np.median(cat("speed_vs_mean_ground", 0) / cat("speed_vs_mean_ground", 1))),
            "speed_vs_mean_ground_speed_corr": float(np.corrcoef(cat("speed_vs_mean_ground", 0), cat("speed_vs_mean_ground", 1))[0, 1]),
            "radius_m_median": {c: float(np.median(cat("radius_" + c))) for c in WHEELS if wr.get("radius_" + c)},
            "slip_ratio_fit": {c: ols(cat("sr_" + c, 0), cat("sr_" + c, 1)) for c in WHEELS if wr.get("sr_" + c)},
            "lockup_samples": int(sum(x[0] for x in wr["lockup_samples"])),
            "lockup_speed_over_mean_ground_speed_median": float(np.median(cat("lockup_speed_over_ground"))) if sum(x[0] for x in wr["lockup_samples"]) else None,
            "lockup_speed_over_front_wheel_speed_median": float(np.median(cat("lockup_speed_over_wheel"))) if sum(x[0] for x in wr["lockup_samples"]) else None,
            "recordings_with_wheel_channels": len(wr["lr_front"]),
        }

    # ---- suspension travel orientation
    sus = collections.defaultdict(list)
    for r in reps:
        if not all(r.has(f"SUS_TRAVEL_{c}") for c in WHEELS):
            continue
        tt = r.series("G_LAT").t
        v = at(r, "SPEED", tt)
        mv = v > 15
        s = {c: r.series(f"SUS_TRAVEL_{c}").at(tt) for c in WHEELS}
        sus["lr"].append(((s["LF"] + s["LR"] - s["RF"] - s["RR"])[mv] / 2, r.series("G_LAT").x[mv]))
        sus["fr"].append(((s["LF"] + s["RF"] - s["LR"] - s["RR"])[mv] / 2, r.series("G_LON").x[mv]))
        sus["mean_vs_speed"].append((np.mean([s[c] for c in WHEELS], axis=0)[mv], v[mv]))
    if sus:
        def c2(k, i):
            return np.concatenate([x[i] for x in sus[k]])
        out["suspension"] = {
            "corr_left_minus_right_travel_vs_g_lat": float(np.corrcoef(c2("lr", 0), c2("lr", 1))[0, 1]),
            "corr_front_minus_rear_travel_vs_g_lon": float(np.corrcoef(c2("fr", 0), c2("fr", 1))[0, 1]),
            "corr_mean_travel_vs_speed": float(np.corrcoef(c2("mean_vs_speed", 0), c2("mean_vs_speed", 1))[0, 1]),
            "recordings": len(sus["lr"]),
        }

    # ---- ABS / TC value sets
    aux = {}
    for n in ("ABS", "TC", "CLUTCH", "GEAR", "LSD_PRELOAD", "AERO_BALANCE", "AIR_TEMP", "ROAD_TEMP"):
        vals = collections.Counter()
        nz = []
        for r in reps:
            if not r.has(n):
                continue
            x = r.series(n).x
            nz.append(float(np.mean(x != 0)))
            for u in np.unique(x)[:50]:
                vals[float(u)] += 1
        aux[n] = {"recordings": len(nz), "median_frac_nonzero": float(np.median(nz)) if nz else None,
                  "distinct_values_total": len(vals),
                  "integer_valued": all(float(u).is_integer() for u in vals)}
    out["aux_channels"] = aux
    # ABS activity versus braking
    ab = []
    for r in reps:
        a = r.series("ABS")
        if np.all(a.x == 0):
            continue
        b = r.series("BRAKE").at(a.t)
        ab.append((np.mean(b[a.x > 0] > 5) if np.any(a.x > 0) else np.nan))
    out["abs_active_while_brake_gt5pct_frac_median"] = float(np.nanmedian(ab)) if ab else None

    # ---- metadata availability (field names and population, no values)
    pop = collections.Counter()
    venue_h, layout_by_venue = collections.defaultdict(set), collections.defaultdict(set)
    for r in corpus.load_corpus(include_empty=True):
        m = r.meta
        for k, v in m.get("header", {}).items():
            pop["header." + k + (" (populated)" if str(v).strip() not in ("", "0") else " (empty)")] += 1
        for k, v in m.get("event", {}).items():
            if isinstance(v, dict):
                for kk, vv in v.items():
                    pop["event.venue." + kk + (" (populated)" if str(vv).strip() else " (empty)")] += 1
            else:
                pop["event." + k + (" (populated)" if str(v).strip() else " (empty)")] += 1
        hv = hashlib.sha256(str(m.get("header", {}).get("venue")).encode()).hexdigest()
        layout_by_venue[hv].add(r.layout)
        venue_h[r.layout].add(hv)
    out["metadata_fields"] = dict(sorted(pop.items()))
    weights = collections.defaultdict(set)
    for r in corpus.load_corpus(include_empty=True):
        veh = (r.meta.get("event") or {}).get("venue", {}).get("vehicle") or {}
        weights[r.car].add(veh.get("weight"))
    out["vehicle_weight_distinct_values_per_car_max"] = max(len(v) for v in weights.values())
    out["distinct_venue_values"] = len(layout_by_venue)
    out["layouts_per_venue_value"] = max(len(v) for v in layout_by_venue.values())
    out["runtime_s"] = time.perf_counter() - t_start
    write_json(private("f_semantics_private.json"), out)
    write_json(public("f_semantics.json"), out)
    print(f"done in {out['runtime_s']:.1f} s")


if __name__ == "__main__":
    main()
