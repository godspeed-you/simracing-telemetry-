"""The consistent-complete laps of the private corpus (shared by the
real-data experiments). Uses the same classification as a_b_corpus.py and
keeps only family representatives (no duplicated driving)."""

from simref import corpus, laps, overlap

CHANNELS = ("SPEED", "ROTY", "BRAKE", "THROTTLE", "STEERANGLE", "G_LAT", "G_LON", "GEAR")


def load():
    recs = corpus.load_corpus()
    by_id = {r.id: r for r in recs}
    cache = {}
    rels = [overlap.relate(a, b, cache) for i, a in enumerate(recs) for b in recs[i + 1:]]
    rep = {}
    for g in overlap.families(recs, rels):
        longest = max(g, key=lambda i: by_id[i].duration_s)
        for i in g:
            rep[i] = longest
    v_lim = laps.limiter_speed(recs)
    ivs = [iv for r in recs for iv in laps.intervals(r, v_lim)]
    laps.classify(ivs, by_id)
    complete = [iv for iv in ivs if iv.cls == "consistent-complete" and rep[iv.rec] == iv.rec]
    return recs, by_id, complete


def channels(rec):
    out = {}
    for n in CHANNELS:
        if rec.has(n):
            s = rec.series(n)
            out[n] = (s.t, s.x)
    return out


def label(iv):
    return f"{iv.rec[:8]}@{iv.src0}->{iv.src1}#{int(iv.t0)}"
