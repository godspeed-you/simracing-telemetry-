"""Deterministic tests of the SPEC-003A research code (synthetic data only).

    cd research && python3 -m unittest discover -s tests -v
"""

import os
import sys
import tempfile
import unittest

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from simref import align, corpus, distance as D, evaluate as E, fixtures as F, laps, metrics as M, overlap, synth as S  # noqa: E402


class DumpCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dump = self.tmp.name

    def tearDown(self):
        self.tmp.cleanup()

    def load(self):
        return {r.id: r for r in corpus.load_corpus(self.dump)}


class Distance(unittest.TestCase):
    def test_trapezoid_exact_for_linear_speed(self):
        t = np.arange(0, 10, 1 / 60)
        v = 3.0 + 2.0 * t
        self.assertAlmostEqual(D.trapezoid(t, v)[-1], 3 * t[-1] + t[-1] ** 2, places=9)

    def test_gap_is_excluded_and_reported(self):
        t = np.concatenate([np.arange(0, 5, 0.1), np.arange(8, 10, 0.1)])
        v = np.full_like(t, 10.0)
        r = D.gap_aware(t, v, max_gap_s=0.2)
        self.assertEqual(len(r.gaps), 1)
        self.assertAlmostEqual(r.unknown_m, 10.0 * (8 - t[49]), places=6)
        self.assertAlmostEqual(r.d[-1], 10.0 * (t[-1] - 8 + t[49]), places=6)
        rb = D.gap_aware(t, v, max_gap_s=0.2, bridge=True)
        self.assertAlmostEqual(rb.d[-1], 10.0 * t[-1], places=6)
        self.assertAlmostEqual(rb.unknown_m, r.unknown_m)  # still reported as unknown

    def test_reverse_motion_overcounts_with_magnitude_speed(self):
        t = np.arange(0, 4, 1 / 60)
        signed = np.where(t < 2, 5.0, -5.0)
        self.assertAlmostEqual(D.trapezoid(t, np.abs(signed))[-1] - D.trapezoid(t, signed)[-1], 2 * 5.0 * (t[-1] - 2), delta=0.2)


class Overlap(DumpCase):
    def base(self, seed=0, dur=60.0):
        ch, _ = F.lap_signals(dur, seed=seed)
        return ch

    def test_identical_file(self):
        ch = self.base()
        F.write_recording(self.dump, "a", ch)
        F.write_recording(self.dump, "b", ch)
        r = self.load()
        self.assertEqual(overlap.relate(r["a"], r["b"]).kind, "identical-file")

    def test_identical_data_with_different_metadata(self):
        ch = self.base()
        F.write_recording(self.dump, "a", ch, header={"comment": "one"})
        F.write_recording(self.dump, "b", ch, header={"comment": "two"})
        r = self.load()
        self.assertEqual(overlap.relate(r["a"], r["b"]).kind, "identical-data")

    def test_prefix_successive_export(self):
        ch = self.base()
        short = {k: v[: len(v) * 2 // 3] for k, v in ch.items()}
        F.write_recording(self.dump, "long", ch)
        F.write_recording(self.dump, "short", short)
        r = self.load()
        rel = overlap.relate(r["long"], r["short"])
        self.assertEqual(rel.kind, "prefix")
        self.assertEqual((rel.a, rel.b), ("short", "long"))

    def test_identical_leading_samples_but_different_continuation_is_not_prefix(self):
        a = self.base(seed=1)
        b = {k: v.copy() for k, v in a.items()}
        b["SPEED"][len(b["SPEED"]) // 2:] += 0.25  # same start, different later driving
        F.write_recording(self.dump, "a", a)
        F.write_recording(self.dump, "b", b)
        r = self.load()
        rel = overlap.relate(r["a"], r["b"])
        self.assertEqual(rel.kind, "partial-overlap")  # shared dynamic first half, offset 0
        self.assertAlmostEqual(rel.offset_s, 0.0)

    def test_partial_overlap_at_offset(self):
        a = self.base(seed=2, dur=80.0)
        sp = a["SPEED"]
        seg = sp[600:600 + 20 * 60]  # 20 s of dynamic driving
        other = self.base(seed=3, dur=60.0)
        other["SPEED"] = np.concatenate([other["SPEED"][:300], seg, other["SPEED"][300 + len(seg):]])[: len(other["SPEED"])]
        F.write_recording(self.dump, "a", a)
        F.write_recording(self.dump, "b", other)
        r = self.load()
        rel = overlap.relate(r["a"], r["b"])
        self.assertEqual(rel.kind, "partial-overlap")
        self.assertAlmostEqual(rel.offset_s, (300 - 600) / 60.0)
        self.assertGreaterEqual(rel.overlap_s, 20.0 - 1e-9)

    def test_shared_standstill_is_not_overlap(self):
        a = self.base(seed=4)
        b = self.base(seed=5)
        a["SPEED"][:1800] = 0.0  # 30 s standstill in both: static, excluded
        b["SPEED"][:1800] = 0.0
        F.write_recording(self.dump, "a", a)
        F.write_recording(self.dump, "b", b)
        r = self.load()
        self.assertEqual(overlap.relate(r["a"], r["b"]).kind, "distinct")

    def test_hash_collision_is_rejected_by_verification(self):
        F.write_recording(self.dump, "a", self.base(seed=6))
        F.write_recording(self.dump, "b", self.base(seed=7))
        r = self.load()
        orig = overlap.window_hashes

        def colliding(bits, x):
            h, dyn = orig(bits, x)
            return np.zeros_like(h), dyn  # every window collides
        overlap.window_hashes = colliding
        try:
            self.assertEqual(overlap.relate(r["a"], r["b"], {}).kind, "distinct")
        finally:
            overlap.window_hashes = orig

    def test_known_false_negative_short_overlap(self):
        a = self.base(seed=8, dur=80.0)
        b = self.base(seed=9)
        b["SPEED"][300:300 + 5 * 60] = a["SPEED"][600:600 + 5 * 60]  # only 5 s shared
        F.write_recording(self.dump, "a", a)
        F.write_recording(self.dump, "b", b)
        r = self.load()
        self.assertEqual(overlap.relate(r["a"], r["b"]).kind, "distinct")  # below MIN_OVERLAP_S by design

    def test_known_false_negative_reencoded_values(self):
        a = self.base(seed=10)
        b = {k: v.copy() for k, v in a.items()}
        b["SPEED"] = np.nextafter(b["SPEED"].astype(np.float32), np.float32(np.inf))  # 1 ulp different
        F.write_recording(self.dump, "a", a)
        F.write_recording(self.dump, "b", b)
        r = self.load()
        self.assertEqual(overlap.relate(r["a"], r["b"]).kind, "distinct")  # exact matching only

    def test_families_union(self):
        ch = self.base()
        F.write_recording(self.dump, "a", {k: v[: len(v) // 2] for k, v in ch.items()})
        F.write_recording(self.dump, "b", ch)
        F.write_recording(self.dump, "c", self.base(seed=11))
        r = self.load()
        rs = list(r.values())
        rels = [overlap.relate(x, y) for i, x in enumerate(rs) for y in rs[i + 1:]]
        self.assertEqual(overlap.families(rs, rels), [["a", "b"], ["c"]])


class LapClassification(DumpCase):
    def classify(self, ch, markers_us):
        F.write_recording(self.dump, "r", ch, markers_us)
        rec = self.load()["r"]
        ivs = laps.intervals(rec, 16.4)
        laps.classify(ivs, {"r": rec})
        return ivs

    def test_complete_lap_between_markers(self):
        ch, (t0, t1) = F.lap_signals(200.0)
        ivs = self.classify(ch, [t0 * 1e6, t1 * 1e6])
        mid = [iv for iv in ivs if iv.src0 == "ldx" and iv.src1 == "ldx"]
        self.assertEqual(len(mid), 1)
        self.assertEqual(mid[0].cls, "consistent-complete")
        self.assertIn("no independent timing source (MoTeC i2 / in-game timing unavailable)", mid[0].reasons)

    def test_respawn_inside_plausible_lap_is_invalid(self):
        ch, (t0, t1) = F.lap_signals(200.0)
        ch = F.add_respawn(ch, 100.0)
        ivs = self.classify(ch, [t0 * 1e6, t1 * 1e6])
        mid = [iv for iv in ivs if iv.src0 == "ldx" and iv.src1 == "ldx"][0]
        self.assertEqual(mid.cls, "respawn-interrupted")

    def test_plausible_duration_without_closed_heading_is_inconsistent(self):
        ch, (t0, t1) = F.lap_signals(200.0, turns=0.0)
        ivs = self.classify(ch, [t0 * 1e6, t1 * 1e6])
        mid = [iv for iv in ivs if iv.src0 == "ldx" and iv.src1 == "ldx"][0]
        self.assertEqual(mid.cls, "inconsistent")

    def test_recording_edge_without_crossing_is_partial(self):
        ch, (t0, _) = F.lap_signals(200.0, standstill_s=10.0)
        ivs = self.classify(ch, [t0 * 1e6])
        self.assertEqual(ivs[0].src0, "edge")
        self.assertEqual(ivs[0].cls, "partial")

    def test_file_end_at_limiter_speed_is_inferred_crossing(self):
        ch, (t0, t1) = F.lap_signals(200.0)
        n = int(t1 * 60) + 1
        ch = {k: (v[: int(len(v) * n / len(ch["SPEED"]))]) for k, v in ch.items()}
        ivs = self.classify(ch, [t0 * 1e6])
        last = ivs[-1]
        self.assertEqual(last.src1, "file-end")
        self.assertTrue(any("inferred from a recording edge" in x for x in last.reasons))

    def test_marker_unit_and_resolution(self):
        m = corpus.Marker(float("123.457e6"), "", "13", "BCN", "Beacons")
        self.assertAlmostEqual(m.time_s(), 123.457)
        self.assertAlmostEqual(m.resolution_s(), 1e-3)


class Metrics(unittest.TestCase):
    def test_hysteresis_suppresses_noise_retrigger(self):
        t = np.arange(0, 6, 1 / 60)
        x = np.where((t > 1) & (t < 3), 60.0, 0.0)
        x[(t > 3.05) & (t < 3.1)] = 6.0  # short blip right after release
        on = M.rising(t, x, 5.0, 2.0, 0.2, 0, 6)
        self.assertEqual(len(on), 1)
        self.assertAlmostEqual(on[0], 1.0, delta=1 / 60)

    def test_crossing_interpolation(self):
        t = np.array([0.0, 1.0])
        x = np.array([0.0, 10.0])
        self.assertAlmostEqual(M._cross(t, x, 1, 5.0), 0.5)

    def test_min_speed_parabolic(self):
        t = np.arange(0, 2, 1 / 60)
        v = 20 + 30 * (t - 1.003) ** 2
        tm, vm = M.min_speed(t, v, 0, 2)
        self.assertAlmostEqual(tm, 1.003, places=6)
        self.assertAlmostEqual(vm, 20.0, places=6)

    def test_monotonic_segment_has_no_corner_events(self):
        t = np.arange(0, 5, 1 / 60)
        ch = {"SPEED": (t, 20 + 3 * t), "BRAKE": (t, np.zeros_like(t)), "THROTTLE": (t, np.full_like(t, 100.0))}
        self.assertEqual(M.corner_events(ch, 0.5, 4.5), {"min_at_edge": True})


class Alignment(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.track = S.make_track("closed", 2, 12, 300.0)
        cls.ref = S.simulate(cls.track)

    def test_identical_laps_give_zero_delta(self):
        rv = E.view(self.ref)
        # DTW works on the 2 m analysis grid; the others are exact
        for m, tol_m in (("time", 0.05), ("distance", 0.05), ("normalized", 0.05), ("anchored", 0.05),
                         ("dtw_curv", align.GRID)):
            r = E.evaluate(self.ref, self.ref, rv, rv, m)
            self.assertLess(r["pos_max_m"], tol_m, m)
            self.assertLess(r["delta_max_s"], tol_m / 10.0, m)

    def test_time_offset_is_recovered(self):
        cur = S.simulate(self.track, t_pre=9.3, phase=0.41)
        r = E.evaluate(self.ref, cur, E.view(self.ref), E.view(cur), "anchored")
        self.assertLess(r["pos_max_m"], 0.5)

    def test_anchored_preserves_braking_difference_dtw_speed_erases_it(self):
        pert = S.Perturbation(brake_earlier_m={3: 25.0})
        cur = S.simulate(self.track, pert=pert)
        rv, cv = E.view(self.ref), E.view(cur)
        a = E.evaluate(self.ref, cur, rv, cv, "anchored", event_corners=[3])
        d = E.evaluate(self.ref, cur, rv, cv, "dtw_speed", event_corners=[3])
        ea = next(e for e in a["events"] if e["event"] == "brake_on")
        ed = next(e for e in d["events"] if e["event"] == "brake_on")
        self.assertLess(abs(ea["error_m"]), 1.0)
        self.assertLess(abs(ea["true_m"]), 30.0)
        self.assertGreater(abs(ea["true_m"]), 15.0)
        self.assertGreater(abs(ed["error_m"]), 10.0)  # the anti-pattern absorbs the difference

    def test_normalized_and_dtw_refuse_unvalidated_end(self):
        cur = S.simulate(self.track)
        cv = E.view(cur, end_valid=False)
        rv = E.view(self.ref)
        self.assertIn("refused", align.map_normalized(rv, cv).info)
        self.assertIn("refused", align.map_dtw(rv, cv).info)

    def test_unbridged_gap_breaks_distance_methods_bridged_does_not(self):
        cur = S.simulate(self.track)
        tg = cur.t_line0 + 0.45 * (cur.t_line1 - cur.t_line0)
        cur = S.with_gap(cur, tuple(cur.channels), tg, tg + 3.0)
        rv = E.view(self.ref)
        bad = E.evaluate(self.ref, cur, rv, E.view(cur), "distance")
        good = E.evaluate(self.ref, cur, rv, E.view(cur, bridge=True), "distance")
        self.assertGreater(bad["pos_max_m"], 50.0)
        self.assertLess(good["pos_max_m"], 2.0)


if __name__ == "__main__":
    unittest.main()
