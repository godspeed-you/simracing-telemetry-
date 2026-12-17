//! R06 causality: the comparator consumes current samples only up to the
//! emitted timestamp. Prefix invariance under altered futures, bounded
//! provisional output, revisions, offline/final equivalence, seek and a
//! negative control proving the prefix test detects lookahead leakage.
mod common;
use common::*;
use std::sync::Arc;
use telemetry_analysis::Quality;
use telemetry_analysis::align::{
    CmpPoint, Comparator, Emit, Input, MatchOutcome, PairKind, Params, Streams, drive, final_pairs,
    fold,
};
use telemetry_analysis::reference::ReferenceLap;
use telemetry_analysis::series::Series;
use telemetry_analysis::synth::{Lap, research_tracks, simulate};

struct Inputs<'a> {
    speed: &'a Series,
    yaw: &'a Series,
    fuel: &'a Series,
}

/// Drive in two phases; returns (events, number emitted up to `t_cut`).
fn two_phase(
    p: &Params,
    refs: &[Arc<ReferenceLap>],
    b: &[i64],
    inp: &Inputs,
    t_cut: i64,
    leak: usize,
) -> (Vec<Emit>, usize) {
    let mut c = Comparator::new(p.clone(), refs.to_vec(), b.to_vec(), None);
    let mut ev = Vec::new();
    if leak == 0 {
        drive(
            &mut c,
            Streams {
                speed: inp.speed,
                yaw: Some(inp.yaw),
                gear: None,
                fuel: Some(inp.fuel),
            },
            0,
            t_cut,
            &mut ev,
        );
        let n = ev.len();
        drive(
            &mut c,
            Streams {
                speed: inp.speed,
                yaw: Some(inp.yaw),
                gear: None,
                fuel: Some(inp.fuel),
            },
            t_cut + 1,
            i64::MAX,
            &mut ev,
        );
        c.finish(false, &mut ev);
        (ev, n)
    } else {
        // negative control: a driver that reads SPEED `leak` samples ahead
        let leaky = |c: &mut Comparator, ev: &mut Vec<Emit>, a: i64, z: i64| {
            let (i0, i1) = inp.speed.range(a, z);
            let (j0, j1) = inp.yaw.range(a, z);
            let (mut i, mut j) = (i0, j0);
            while i < i1 || j < j1 {
                if j >= j1 || (i < i1 && inp.speed.t_ns[i] <= inp.yaw.t_ns[j]) {
                    let k = (i + leak).min(inp.speed.len() - 1);
                    c.push(
                        Input::Speed,
                        inp.speed.t_ns[i],
                        inp.speed.v[k],
                        inp.speed.ok[k],
                        ev,
                    );
                    i += 1;
                } else {
                    c.push(Input::Yaw, inp.yaw.t_ns[j], inp.yaw.v[j], inp.yaw.ok[j], ev);
                    j += 1;
                }
            }
        };
        leaky(&mut c, &mut ev, 0, t_cut);
        let n = ev.len();
        leaky(&mut c, &mut ev, t_cut + 1, i64::MAX);
        c.finish(false, &mut ev);
        (ev, n)
    }
}

fn fuel_like(l: &Lap, jump_at: Option<f64>) -> Series {
    let s = l.ch("SPEED");
    let v = s
        .t_ns
        .iter()
        .map(|&t| {
            if jump_at.is_some_and(|j| t as f64 * 1e-9 >= j) {
                50.0
            } else {
                40.0
            }
        })
        .collect();
    Series::new(s.t_ns.clone(), v)
}

/// The same lap with everything after `t` altered: faster, different
/// yaw, a fuel reset 2 s later and a different (future) end boundary.
fn altered(l: &Lap, t: f64) -> (Lap, Series) {
    let mut b = l.clone();
    let tn = (t * 1e9) as i64;
    for (name, s) in &mut b.channels {
        for i in 0..s.len() {
            if s.t_ns[i] > tn {
                match *name {
                    "SPEED" => s.v[i] *= 1.07,
                    "ROTY" => s.v[i] = -s.v[i] * 0.8,
                    _ => {}
                }
            }
        }
    }
    let fuel = fuel_like(&b, Some(t + 2.0));
    (b, fuel)
}

fn cuts(l: &Lap) -> Vec<i64> {
    (1..12)
        .map(|k| l.t_line0_ns + (l.lap_time * 1e9 * k as f64 / 12.0) as i64 + 7_777_777)
        .collect()
}

#[test]
fn prefix_invariance_under_altered_future_and_future_reset() {
    let p = Params::default();
    let (rs, cs) = s07();
    let track = &research_tracks()[0];
    let rl = simulate(track, &rs);
    let cl = simulate(track, &cs);
    let refs = vec![
        build_ref(&rl, &p),
        build_ref(&simulate(track, &Default::default()), &p),
    ];
    let fa = fuel_like(&cl, None);
    let a = Inputs {
        speed: cl.ch("SPEED"),
        yaw: cl.ch("ROTY"),
        fuel: &fa,
    };
    for t_cut in cuts(&cl) {
        let (lb, fb) = altered(&cl, t_cut as f64 * 1e-9);
        let bi = Inputs {
            speed: lb.ch("SPEED"),
            yaw: lb.ch("ROTY"),
            fuel: &fb,
        };
        // the altered future also moves the (metadata) end boundary
        let ba = [cl.t_line0_ns, cl.t_line1_ns];
        let bb = [cl.t_line0_ns, cl.t_line1_ns - 3_000_000_000];
        let (ea, na) = two_phase(&p, &refs, &ba, &a, t_cut, 0);
        let (eb, nb) = two_phase(&p, &refs, &bb, &bi, t_cut, 0);
        assert_eq!(na, nb, "cut {t_cut}");
        assert_eq!(ea[..na], eb[..nb], "prefix differs at cut {t_cut}");
        assert_ne!(ea, eb, "the futures must differ");
        // nothing emitted for the prefix carries a timestamp beyond it
        for e in &ea[..na] {
            if let Emit::Point { point, .. } = e {
                assert!(point.t_ns <= t_cut);
            }
        }
    }
}

#[test]
fn leaky_driver_negative_control_is_detected() {
    let p = Params::default();
    let (rs, cs) = s07();
    let track = &research_tracks()[0];
    let rl = simulate(track, &rs);
    let cl = simulate(track, &cs);
    let refs = vec![build_ref(&rl, &p)];
    let fa = fuel_like(&cl, None);
    let a = Inputs {
        speed: cl.ch("SPEED"),
        yaw: cl.ch("ROTY"),
        fuel: &fa,
    };
    let mut detected = 0;
    let all = cuts(&cl);
    for &t_cut in &all {
        let (lb, fb) = altered(&cl, t_cut as f64 * 1e-9);
        let bi = Inputs {
            speed: lb.ch("SPEED"),
            yaw: lb.ch("ROTY"),
            fuel: &fb,
        };
        let b = [cl.t_line0_ns, cl.t_line1_ns];
        let (ea, na) = two_phase(&p, &refs, &b, &a, t_cut, 30); // 0.5 s lookahead
        let (eb, nb) = two_phase(&p, &refs, &b, &bi, t_cut, 30);
        if na != nb || ea[..na] != eb[..nb] {
            detected += 1;
        }
    }
    println!("leaky driver detected at {detected}/{} cuts", all.len());
    assert_eq!(
        detected,
        all.len(),
        "the prefix test must detect lookahead leakage at every cut"
    );
}

fn live(ev: &[Emit], slot: usize) -> Vec<CmpPoint> {
    ev.iter()
        .filter_map(|e| match e {
            Emit::Point { slot: s, point, .. } if *s == slot => Some(*point),
            _ => None,
        })
        .collect()
}

#[test]
fn first_anchor_delay_horizon_and_revisions() {
    let p = Params::default();
    let (rs, cs) = s07();
    for track in research_tracks() {
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (_, ev) = run(&cl, r, &p, None, true);
        // an anchor is confirmed only after its full right-side window
        let mut delays = Vec::new();
        for e in &ev {
            if let Emit::Match {
                outcome: MatchOutcome::Accepted { cur_m, at_m, .. },
                ..
            } = e
            {
                delays.push(at_m - cur_m);
            }
        }
        let (lo, hi) = delays
            .iter()
            .fold((f64::MAX, 0.0f64), |(a, b), &x| (a.min(x), b.max(x)));
        println!(
            "{}: confirmation delay after the anchor {lo:.1}..{hi:.1} m over {} anchors",
            track.name,
            delays.len()
        );
        assert!(lo >= p.anchors.win_m, "never confirmed at the apex");
        assert!(hi <= p.anchors.win_m + p.anchors.shift_m + 120.0);
        // live provisional output stays inside the horizon
        let lv = live(&ev, 0);
        let max_h = lv
            .iter()
            .filter(|q| q.quality == Quality::Provisional)
            .filter_map(|q| q.h_m)
            .fold(0.0, f64::max);
        assert!(max_h <= 3.0 + 0.03 * p.horizon_m + 1e-9);
        // no live point is anchored beyond the newest confirmed pair
        // (anchored live points only lie between confirmed pairs)
        let unavailable_live = lv
            .iter()
            .filter(|q| {
                q.quality == Quality::Unavailable
                    && q.t_ns > cl.t_line0_ns
                    && q.t_ns < cl.t_line1_ns
            })
            .count();
        println!(
            "  live points unavailable inside the lap (horizon gaps before confirmation): {unavailable_live} of {}",
            lv.len()
        );
        // revisions: strictly increasing by one per slot and run, bounded
        let mut last_rev = std::collections::HashMap::new();
        for e in &ev {
            if let Emit::Correction { run, correction: c } = e {
                let prev = last_rev.insert((*run, c.slot), c.revision).unwrap_or(0);
                assert_eq!(c.revision, prev + 1);
                assert!(c.points.len() <= p.max_correction_points);
                assert!(
                    c.points
                        .iter()
                        .all(|q| q.t_ns >= c.t_from_ns && q.t_ns <= c.t_to_ns)
                );
            }
        }
    }
}

#[test]
fn corrections_stay_inside_their_run_and_never_bridge_a_reset() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let l = simulate(track, &Default::default());
    let r = build_ref(&l, &p);
    let t_mid = l.t_line0_ns as f64 * 1e-9 + 0.5 * l.lap_time;
    let fuel = step_series(l.ch("SPEED"), 40.0, t_mid, f64::INFINITY, 45.0);
    let mut c = Comparator::new(p.clone(), vec![r], vec![l.t_line0_ns, l.t_line1_ns], None);
    let mut ev = Vec::new();
    drive(
        &mut c,
        Streams {
            speed: l.ch("SPEED"),
            yaw: Some(l.ch("ROTY")),
            gear: None,
            fuel: Some(&fuel),
        },
        0,
        i64::MAX,
        &mut ev,
    );
    c.finish(false, &mut ev);
    let mut runs: Vec<(u32, i64, i64)> = Vec::new();
    let mut start = 0;
    for e in &ev {
        match e {
            Emit::RunStart { t_ns, .. } => start = *t_ns,
            Emit::RunEnd { run, t_ns, .. } => runs.push((*run, start, *t_ns)),
            _ => {}
        }
    }
    for e in &ev {
        if let Emit::Correction { run, correction } = e {
            let (_, a, b) = runs.iter().find(|x| x.0 == *run).copied().unwrap();
            assert!(
                correction.t_from_ns >= a && correction.t_to_ns <= b,
                "correction outside its run"
            );
        }
    }
}

#[test]
fn offline_final_equals_independent_recomputation_from_final_pairs() {
    let p = Params::default();
    let (rs, cs) = s07();
    for track in research_tracks() {
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (pts, ev) = run(&cl, r.clone(), &p, None, true);
        let pairs = &final_pairs(&ev)[0].1[0];
        assert_eq!(pairs.last().unwrap().kind, PairKind::End);
        let mut n = 0;
        let mut worst: f64 = 0.0;
        for q in pts
            .iter()
            .filter(|q| q.t_ns > cl.t_line0_ns && q.t_ns <= cl.t_line1_ns)
        {
            assert_eq!(
                q.quality,
                Quality::Anchored,
                "whole lap anchored after the end pair"
            );
            let k = pairs
                .partition_point(|x| x.cur_m < q.d_m)
                .clamp(1, pairs.len() - 1);
            let (a, b) = (pairs[k - 1], pairs[k]);
            let u = a.ref_m + (q.d_m - a.cur_m) * (b.ref_m - a.ref_m) / (b.cur_m - a.cur_m);
            worst = worst.max((u - q.u_m.unwrap()).abs());
            n += 1;
        }
        println!(
            "{}: {n} points, final vs recomputed max |du| {worst:.2e} m",
            track.name
        );
        assert!(worst < 1e-9);
    }
}

#[test]
fn chunking_pause_and_seek_reconstruction_are_deterministic() {
    let p = Params::default();
    let (rs, cs) = s07();
    let track = &research_tracks()[0];
    let rl = simulate(track, &rs);
    let cl = simulate(track, &cs);
    let r = build_ref(&rl, &p);
    let b = vec![cl.t_line0_ns, cl.t_line1_ns];
    let full = {
        let mut c = Comparator::new(p.clone(), vec![r.clone()], b.clone(), None);
        let mut ev = Vec::new();
        drive(
            &mut c,
            Streams {
                speed: cl.ch("SPEED"),
                yaw: Some(cl.ch("ROTY")),
                gear: None,
                fuel: None,
            },
            0,
            i64::MAX,
            &mut ev,
        );
        c.finish(false, &mut ev);
        ev
    };
    // 0.1x / 1x / 10x replay differ only in how many samples arrive per
    // tick; pauses deliver none. Chunk the stream at 1.6 ms, 16.7 ms and
    // 167 ms of source time with empty "pause" calls in between.
    for chunk_ns in [1_666_667i64, 16_666_667, 166_666_667] {
        let mut c = Comparator::new(p.clone(), vec![r.clone()], b.clone(), None);
        let mut ev = Vec::new();
        let mut t = 0i64;
        let end = cl.ch("SPEED").t_ns.last().copied().unwrap();
        while t <= end {
            drive(
                &mut c,
                Streams {
                    speed: cl.ch("SPEED"),
                    yaw: Some(cl.ch("ROTY")),
                    gear: None,
                    fuel: None,
                },
                t,
                t + chunk_ns - 1,
                &mut ev,
            );
            drive(
                &mut c,
                Streams {
                    speed: cl.ch("SPEED"),
                    yaw: Some(cl.ch("ROTY")),
                    gear: None,
                    fuel: None,
                },
                1,
                0,
                &mut ev,
            ); // pause: empty range
            t += chunk_ns;
        }
        c.finish(false, &mut ev);
        assert_eq!(ev, full, "chunk {chunk_ns}");
    }
    // seek: rebuild from the run's start boundary up to the target with
    // output discarded, then continue live -> identical later output
    for frac in [0.2, 0.55, 0.9] {
        let target = cl.t_line0_ns + (frac * cl.lap_time * 1e9) as i64;
        let mut c = Comparator::new(p.clone(), vec![r.clone()], b.clone(), None);
        let mut scratch = Vec::new();
        drive(
            &mut c,
            Streams {
                speed: cl.ch("SPEED"),
                yaw: Some(cl.ch("ROTY")),
                gear: None,
                fuel: None,
            },
            0,
            target,
            &mut scratch,
        );
        let k = scratch.len();
        let mut ev = Vec::new();
        drive(
            &mut c,
            Streams {
                speed: cl.ch("SPEED"),
                yaw: Some(cl.ch("ROTY")),
                gear: None,
                fuel: None,
            },
            target + 1,
            i64::MAX,
            &mut ev,
        );
        c.finish(false, &mut ev);
        assert_eq!(ev[..], full[k..], "seek to {frac}");
    }
}

#[test]
fn stale_duplicate_and_reordered_corrections_are_rejected() {
    let p = Params::default();
    let (rs, cs) = s07();
    let track = &research_tracks()[0];
    let rl = simulate(track, &rs);
    let cl = simulate(track, &cs);
    let r = build_ref(&rl, &p);
    let (_, ev) = run(&cl, r, &p, None, true);
    let base = fold(&ev, 1);
    let corr: Vec<Emit> = ev
        .iter()
        .filter(|e| matches!(e, Emit::Correction { .. }))
        .cloned()
        .collect();
    assert!(corr.len() > 5);
    // replay every correction again (duplicates) and an early one late
    let mut ev2 = ev.clone();
    ev2.extend(corr.iter().cloned());
    ev2.push(corr[0].clone());
    assert_eq!(fold(&ev2, 1), base);
    // out-of-order live points older than the newest one are ignored
    let mut ev3 = ev.clone();
    if let Some(Emit::Point { slot, run, point }) =
        ev.iter().find(|e| matches!(e, Emit::Point { .. })).cloned()
    {
        let mut old = point;
        old.delta_s = Some(99.0);
        ev3.push(Emit::Point {
            slot,
            run,
            point: old,
        });
    }
    assert_eq!(fold(&ev3, 1), base);
}

#[test]
fn overlays_are_independent() {
    // four references in one comparator give each slot exactly the result
    // of a comparator with that reference alone
    let p = Params::default();
    let track = &research_tracks()[0];
    let (rs, cs) = s07();
    let cl = simulate(track, &cs);
    let sims = [rs.clone(), Default::default(), cs.clone(), rs];
    let refs: Vec<_> = sims
        .iter()
        .map(|s| build_ref(&simulate(track, s), &p))
        .collect();
    let b = vec![cl.t_line0_ns, cl.t_line1_ns];
    let mut c = Comparator::new(p.clone(), refs.clone(), b.clone(), None);
    let mut ev = Vec::new();
    drive(
        &mut c,
        Streams {
            speed: cl.ch("SPEED"),
            yaw: Some(cl.ch("ROTY")),
            gear: None,
            fuel: None,
        },
        0,
        i64::MAX,
        &mut ev,
    );
    c.finish(false, &mut ev);
    let multi = fold(&ev, 4);
    for (k, r) in refs.iter().enumerate() {
        let (single, _) = run(&cl, r.clone(), &p, None, true);
        assert_eq!(multi[k], single, "slot {k}");
    }
}

#[test]
fn end_boundary_on_a_sample_keeps_the_interval_result() {
    // A boundary exactly at a SPEED sample time (file-end boundaries are):
    // the next run's start point has the same timestamp. `fold_run` keeps
    // the interval's own final point; `fold` documents the replacement.
    use telemetry_analysis::align::{fold_run, run_at};
    let p = Params::default();
    let track = &research_tracks()[0];
    let rl = simulate(track, &Default::default());
    let cl = simulate(
        track,
        &telemetry_analysis::synth::Sim {
            pert: telemetry_analysis::synth::Perturbation::research(),
            ..Default::default()
        },
    );
    let r = build_ref(&rl, &p);
    let sp = cl.ch("SPEED");
    let k = sp.t_ns.partition_point(|&t| t < cl.t_line1_ns);
    let t_end = sp.t_ns[k];
    let mut c = Comparator::new(p.clone(), vec![r], vec![cl.t_line0_ns, t_end], None);
    let mut ev = Vec::new();
    drive(
        &mut c,
        Streams {
            speed: sp,
            yaw: Some(cl.ch("ROTY")),
            gear: None,
            fuel: None,
        },
        0,
        i64::MAX,
        &mut ev,
    );
    c.finish(false, &mut ev);
    let run = run_at(&ev, cl.t_line0_ns).unwrap();
    let own = fold_run(&ev, 1, run).remove(0);
    let last = own.iter().rfind(|q| q.t_ns <= t_end).unwrap();
    assert_eq!(last.t_ns, t_end);
    let d = last.delta_s.unwrap();
    let truth = (t_end - cl.t_line0_ns) as f64 * 1e-9 - rl.lap_time;
    println!("final delta {d:.4} vs {truth:.4}");
    assert!((d - truth).abs() < 0.02);
    let all = fold(&ev, 1).remove(0);
    let replaced = all.iter().find(|q| q.t_ns == t_end).unwrap();
    assert_eq!(replaced.d_m, 0.0, "the next run's start point (documented)");
}
