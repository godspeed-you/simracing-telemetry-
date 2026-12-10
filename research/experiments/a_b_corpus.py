"""Investigations A and B on the private corpus.

    python3 research/experiments/a_b_corpus.py

Needs the private dump (research/ld-dump). Writes detailed private JSON and
an aggregated public summary (docs/research/results/a_b_corpus.json).
"""

import collections
import time

import numpy as np

from common import private, public, write_json
from simref import corpus, events, laps, overlap


def r3(x, n=3):
    return None if x is None else round(float(x), n)


def main():
    t_start = time.perf_counter()
    recs = corpus.load_corpus(include_empty=True)
    nonempty = [r for r in recs if not r.empty]
    by_id = {r.id: r for r in nonempty}

    # --- B: relations and families ------------------------------------
    cache = {}
    rels = []
    for i, a in enumerate(nonempty):
        for b in nonempty[i + 1:]:
            rels.append(overlap.relate(a, b, cache))
    fams = overlap.families(nonempty, rels)
    kinds = collections.Counter(r.kind for r in rels)
    rep = {}
    for g in fams:
        longest = max(g, key=lambda i: by_id[i].duration_s)
        for i in g:
            rep[i] = longest
    total_s = sum(r.duration_s for r in nonempty)
    unique_s = sum(by_id[g_max].duration_s for g_max in set(rep.values()))

    # --- A: marker unit and offset ---------------------------------------
    # Truncated exports end at a crossing that their longer sibling lists as
    # an LDX marker: compare end-of-file time with the sibling marker.
    coincid = []
    for rel in rels:
        if rel.kind != "prefix":
            continue
        short, long_ = by_id[rel.a], by_id[rel.b]
        n = len(short.series("SPEED").x)
        t_end = n / 60.0
        cand = [m for m in long_.markers if abs(m.time_s() - t_end) < 1.0]
        if cand:
            m = cand[0]
            coincid.append({"short": short.id, "long": long_.id, "marker_raw": m.time_raw,
                            "end_n_over_rate_s": t_end, "diff_ms": (m.time_s() - t_end) * 1e3,
                            "marker_resolution_ms": m.resolution_s() * 1e3})
    raw = np.array([c["marker_raw"] for c in coincid])
    ends = np.array([c["end_n_over_rate_s"] for c in coincid])
    scale = float(np.polyfit(raw, ends, 1)[0]) if len(raw) > 1 else float("nan")

    v_lim = laps.limiter_speed(nonempty)
    marker_speeds = [float(r.series("SPEED").at(m.time_s())) for r in nonempty for m in r.markers]

    # --- A: intervals -----------------------------------------------------
    all_iv = []
    for r in nonempty:
        all_iv += laps.intervals(r, v_lim)
    med = laps.classify(all_iv, by_id)
    # unique driving: keep intervals of the family representative, plus the
    # truncated siblings' edge-crossing intervals for the cross-check
    uniq = [iv for iv in all_iv if rep[iv.rec] == iv.rec]

    # cross-check file-end crossing inference against sibling LDX markers
    edge_check = []
    for iv in all_iv:
        if iv.src1 == "file-end" and rep[iv.rec] != iv.rec:
            sib = [u for u in all_iv if u.rec == rep[iv.rec] and abs(u.t0 - iv.t0) < 1e-6 and u.src1 == "ldx"]
            if sib:
                edge_check.append({"rec": iv.rec, "t1_edge": iv.t1, "t1_marker": sib[0].t1,
                                   "diff_ms": (iv.t1 - sib[0].t1) * 1e3,
                                   "cls_edge": iv.cls, "cls_marker": sib[0].cls})

    resets = {r.id: [vars(x) for x in events.resets(r)] for r in nonempty}
    n_resets_unique = sum(len(resets[g]) for g in set(rep.values()))
    rz = [x for g in set(rep.values()) for x in resets[g]]

    write_json(private("a_b_corpus_private.json"), {
        "relations": [vars(r) for r in rels if r.kind != "distinct"],
        "families": fams, "intervals": [iv.as_dict() for iv in all_iv],
        "resets": resets, "marker_end_coincidences": coincid, "edge_check": edge_check,
    })

    cls_unique = collections.Counter(iv.cls for iv in uniq)
    complete = [iv for iv in uniq if iv.cls == "consistent-complete"]
    summary = {
        "recordings": {"total": len(recs), "nonempty": len(nonempty),
                       "cars": dict(collections.Counter(r.car for r in nonempty)),
                       "layouts": dict(collections.Counter(r.layout for r in nonempty))},
        "lap_beacon": {"recordings_all_zero": sum(1 for r in nonempty if np.all(r.series("LAP_BEACON").x == 0)),
                       "nonempty": len(nonempty)},
        "ldx": {"with_markers": sum(1 for r in nonempty if r.markers),
                "marker_count": sum(len(r.markers) for r in nonempty),
                "marker_classes": dict(collections.Counter(
                    f"{m.cls}|flags={m.flags}|{m.name.split(',')[-1].strip()}" for r in nonempty for m in r.markers)),
                "unit_scale_fit_s_per_raw": scale,
                "end_coincidences": [{"short": c["short"], "long": c["long"], "diff_ms": r3(c["diff_ms"]),
                                      "resolution_ms": r3(c["marker_resolution_ms"])} for c in coincid],
                "speed_at_markers_kmh": {"min": r3(min(marker_speeds) * 3.6, 1), "median": r3(np.median(marker_speeds) * 3.6, 1),
                                         "max": r3(max(marker_speeds) * 3.6, 1), "n": len(marker_speeds)},
                "limiter_speed_ms": r3(v_lim)},
        "overlap": {"pair_relations": dict(kinds), "families": [g for g in fams if len(g) > 1],
                    "singletons": sum(1 for g in fams if len(g) == 1),
                    "unique_driving_recordings": len(fams),
                    "total_duration_s": r3(total_s, 1), "unique_duration_s": r3(unique_s, 1)},
        "resets": {"unique": n_resets_unique, "rpm_zero": sum(1 for x in rz if x["rpm_zero"]),
                   "stopped_before": sum(1 for x in rz if x["stopped_before"]),
                   "fuel_after_values": sorted(set(round(x["fuel_after"], 2) for x in rz))},
        "intervals_unique": {"count": len(uniq), "classes": dict(cls_unique),
                             "closed_candidate_median_distance_m": r3(med, 1)},
        "complete_laps": [{"rec": iv.rec, "boundaries": f"{iv.src0}->{iv.src1}", "duration_s": r3(iv.duration, 2),
                           "distance_m": r3(iv.distance_m, 1), "turns": r3(iv.turns), "closure_m": r3(iv.closure_m, 0),
                           "stops": iv.stops, "boundary_res_ms": [r3(iv.res0 * 1e3, 2), r3(iv.res1 * 1e3, 2)]}
                          for iv in complete],
        "interval_table": [{"rec": iv.rec, "src": f"{iv.src0}->{iv.src1}", "duration_s": r3(iv.duration, 1),
                            "distance_m": r3(iv.distance_m, 0), "turns": r3(iv.turns, 3), "resets": iv.resets,
                            "stops": iv.stops, "v0_kmh": r3(iv.v0 * 3.6, 1), "v1_kmh": r3(iv.v1 * 3.6, 1),
                            "cls": iv.cls} for iv in uniq],
        "edge_inference_check": [{"rec": e["rec"], "diff_ms": r3(e["diff_ms"]), "cls_edge": e["cls_edge"],
                                  "cls_marker": e["cls_marker"]} for e in edge_check],
        "runtime_s": r3(time.perf_counter() - t_start, 2),
    }
    write_json(public("a_b_corpus.json"), summary)
    print(f"unique intervals {len(uniq)}: {dict(cls_unique)}; complete {len(complete)}; families {len(fams)}; "
          f"unit scale {scale:.9g}; v_lim {v_lim:.3f}; runtime {summary['runtime_s']} s")


if __name__ == "__main__":
    main()
