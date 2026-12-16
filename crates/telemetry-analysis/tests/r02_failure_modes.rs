//! R02 failure modes on synthetic laps. Each test states what must not
//! happen (silent extrapolation, a wrong anchor association, a delta
//! across a discontinuity). Timing-domain and layout mismatch are
//! catalog-level refusals, tested in `telemetry-storage` and the server.
mod common;
use common::*;
use std::sync::Arc;
use telemetry_analysis::align::{
    Comparator, Emit, MatchOutcome, PairKind, Params, Streams, drive, final_pairs, fold,
};
use telemetry_analysis::anchors::AnchorParams;
use telemetry_analysis::metrics::{CurrentInputs, Thresholds, analyse};
use telemetry_analysis::series::Series;
use telemetry_analysis::synth::{
    Lap, Perturbation, Rates, Seg, Sim, Track, make_track, research_tracks, simulate,
};
use telemetry_analysis::{Quality, Reason};

fn accepted(ev: &[Emit]) -> usize {
    ev.iter()
        .filter(|e| {
            matches!(
                e,
                Emit::Match {
                    outcome: MatchOutcome::Accepted { .. },
                    ..
                }
            )
        })
        .count()
}

fn rejected(ev: &[Emit]) -> usize {
    ev.iter()
        .filter(|e| matches!(e, Emit::Match { outcome, .. } if outcome.is_rejection()))
        .count()
}

/// Live (unfolded) points of slot 0.
fn live(ev: &[Emit]) -> Vec<telemetry_analysis::align::CmpPoint> {
    ev.iter()
        .filter_map(|e| match e {
            Emit::Point { slot: 0, point, .. } => Some(*point),
            _ => None,
        })
        .collect()
}

fn run_with(
    cur: &Lap,
    r: Arc<telemetry_analysis::reference::ReferenceLap>,
    p: &Params,
    gear: Option<&Series>,
    fuel: Option<&Series>,
    end: bool,
) -> Vec<Emit> {
    let mut b = vec![cur.t_line0_ns];
    if end {
        b.push(cur.t_line1_ns);
    }
    let mut c = Comparator::new(p.clone(), vec![r], b, None);
    let mut ev = Vec::new();
    drive(
        &mut c,
        Streams {
            speed: cur.ch("SPEED"),
            yaw: Some(cur.ch("ROTY")),
            gear,
            fuel,
        },
        0,
        i64::MAX,
        &mut ev,
    );
    c.finish(false, &mut ev);
    ev
}

#[test]
fn variable_and_different_rates() {
    let p = Params::default();
    let (rs, mut cs) = s07();
    cs.rates = Rates {
        speed: 50.0,
        yaw: 10.0,
        pedals: 30.0,
        steer: 25.0,
        g: 10.0,
    };
    for track in research_tracks() {
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (pts, ev) = run(&cl, r.clone(), &p, None, true);
        let s = score(
            &rl,
            &r,
            &cl,
            &pts,
            &[Quality::Anchored],
            cl.t_line0_ns,
            cl.t_line1_ns,
        );
        println!(
            "{}: 50/10 Hz current vs 60/20 Hz reference: rms {:.3} max {:.3} cov {:.3} anchors {}/{}",
            track.name,
            s.rms,
            s.max,
            s.coverage,
            accepted(&ev),
            r.anchors.len()
        );
        assert!(s.rms < 1.0 && s.coverage > 0.99);
    }
}

#[test]
fn missing_yaw_never_anchors_and_stops_at_the_horizon() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let l = simulate(track, &Sim::default());
    let r = build_ref(&l, &p);
    let mut c = Comparator::new(p.clone(), vec![r], vec![l.t_line0_ns, l.t_line1_ns], None);
    let mut ev = Vec::new();
    drive(
        &mut c,
        Streams {
            speed: l.ch("SPEED"),
            yaw: None,
            gear: None,
            fuel: None,
        },
        0,
        i64::MAX,
        &mut ev,
    );
    c.finish(false, &mut ev);
    let pts = fold(&ev, 1).remove(0);
    let in_lap: Vec<_> = pts
        .iter()
        .filter(|q| q.t_ns > l.t_line0_ns && q.t_ns < l.t_line1_ns)
        .collect();
    assert_eq!(accepted(&ev), 0);
    // the end pair is the only anchor of the lap: it may correct the
    // final segment, but everything farther than the horizon from both
    // the start and the end is unavailable (no silent extrapolation)
    let len = in_lap.last().unwrap().d_m;
    for q in &in_lap {
        if q.d_m > p.horizon_m && q.d_m < len - 1.0 && q.quality != Quality::Anchored {
            assert_eq!(q.quality, Quality::Unavailable, "d {}", q.d_m);
        }
    }
    for q in live(&ev).iter().filter(|q| q.t_ns < l.t_line1_ns) {
        if q.quality == Quality::Provisional {
            assert!(q.d_m <= p.horizon_m + 1e-9);
        }
    }
}

#[test]
fn repeated_timestamps_are_rejected_without_changing_results() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let (rs, cs) = s07();
    let rl = simulate(track, &rs);
    let cl = simulate(track, &cs);
    let r = build_ref(&rl, &p);
    let (base, _) = run(&cl, r.clone(), &p, None, true);
    let mut dup = cl.clone();
    for (name, s) in &mut dup.channels {
        if *name == "SPEED" {
            let mut t = Vec::new();
            let mut v = Vec::new();
            for i in 0..s.len() {
                t.push(s.t_ns[i]);
                v.push(s.v[i]);
                if i % 97 == 50 {
                    t.push(s.t_ns[i]);
                    v.push(s.v[i] + 1.0); // conflicting repeated sample
                }
            }
            *s = Series::new(t, v);
        }
    }
    let mut c = Comparator::new(
        p.clone(),
        vec![r],
        vec![dup.t_line0_ns, dup.t_line1_ns],
        None,
    );
    let mut ev = Vec::new();
    drive(
        &mut c,
        Streams {
            speed: dup.ch("SPEED"),
            yaw: Some(dup.ch("ROTY")),
            gear: None,
            fuel: None,
        },
        0,
        i64::MAX,
        &mut ev,
    );
    c.finish(false, &mut ev);
    assert!(
        c.rejected_samples() > 50,
        "repeated samples must be rejected and counted"
    );
    let pts = fold(&ev, 1).remove(0);
    assert_eq!(pts.len(), base.len());
    for (a, b) in pts.iter().zip(&base) {
        assert_eq!(a, b);
    }
}

#[test]
fn reverse_and_reset_break_the_run_and_nothing_is_extrapolated() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let l = simulate(track, &Sim::default());
    let r = build_ref(&l, &p);
    let t_mid = l.t_line0_ns as f64 * 1e-9 + 0.5 * l.lap_time;
    let speed = l.ch("SPEED");
    let gear = step_series(speed, 4.0, t_mid, t_mid + 0.5, -1.0);
    let fuel = step_series(speed, 40.0, t_mid, f64::INFINITY, 45.0);
    for (name, g, f, why) in [
        ("reverse", Some(&gear), None, Reason::Reverse),
        ("reset", None, Some(&fuel), Reason::Reset),
    ] {
        let ev = run_with(&l, r.clone(), &p, g, f, true);
        let ends: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                Emit::RunEnd { reason, t_ns, .. } => Some((*reason, *t_ns)),
                _ => None,
            })
            .collect();
        println!("{name}: run ends {ends:?}");
        assert_eq!(ends[0].0, why);
        let pts = fold(&ev, 1).remove(0);
        let t_break = ends[0].1;
        // after the break and before the next comparable boundary there is
        // no start: everything is unavailable (the lap end boundary is
        // never treated as a start of a comparable run here)
        for q in pts
            .iter()
            .filter(|q| q.t_ns > t_break && q.t_ns < l.t_line1_ns)
        {
            assert_eq!(q.quality, Quality::Unavailable);
            assert!(q.delta_s.is_none());
        }
        assert!(
            final_pairs(&ev)[0].1[0]
                .iter()
                .all(|p| p.kind != PairKind::End)
        );
    }
}

#[test]
fn stationary_current_and_stationary_reference() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let rl = simulate(track, &Sim::default());
    let t_stop = rl.t_line0_ns as f64 * 1e-9 + 0.4 * rl.lap_time;
    let cl = with_stop(
        simulate(
            track,
            &Sim {
                t_pre: 3.3,
                ..Sim::default()
            },
        ),
        3.3 + 0.4 * rl.lap_time,
        15.0,
    );
    let r = build_ref(&rl, &p);
    let (pts, _) = run(&cl, r.clone(), &p, None, true);
    let s = score(
        &rl,
        &r,
        &cl,
        &pts,
        &[Quality::Anchored],
        cl.t_line0_ns,
        cl.t_line1_ns,
    );
    let end = pts.iter().rfind(|q| q.t_ns <= cl.t_line1_ns).unwrap();
    println!(
        "current stop 15 s: rms {:.3} max {:.3}, final delta {:.3}",
        s.rms,
        s.max,
        end.delta_s.unwrap()
    );
    // the synthetic stop is an instantaneous speed step (not physical);
    // the R01 bound still applies
    assert!(s.rms < 1.0);
    assert!((end.delta_s.unwrap() - 15.0).abs() < 0.05);
    // stationary reference: the comparison must not pick an arbitrary
    // time inside the plateau
    let rl2 = with_stop(simulate(track, &Sim::default()), t_stop, 10.0);
    let r2 = build_ref(&rl2, &p);
    let cl2 = simulate(track, &Sim::default());
    let u_stop = r2
        .d_at_time(((t_stop - rl2.t_line0_ns as f64 * 1e-9 + 5.0) * 1e9) as i64)
        .unwrap();
    assert_eq!(r2.time_at(u_stop), Err(Reason::ReferenceStationary));
    let (pts2, _) = run(&cl2, r2, &p, None, true);
    let flagged = pts2
        .iter()
        .filter(|q| q.reason == Reason::ReferenceStationary)
        .count();
    assert!(
        pts2.iter()
            .filter(|q| q.reason == Reason::ReferenceStationary)
            .all(|q| q.delta_s.is_none())
    );
    // the current lap passes the reference's stop: its delta drops by the
    // stop duration there (the reference spent 10 s at that point)
    let lap2: Vec<_> = pts2.iter().filter(|q| q.t_ns <= cl2.t_line1_ns).collect();
    let before = lap2
        .iter()
        .rfind(|q| q.u_m.is_some_and(|u| u < u_stop - 5.0))
        .unwrap()
        .delta_s
        .unwrap();
    let after = lap2
        .iter()
        .find(|q| q.u_m.is_some_and(|u| u > u_stop + 5.0))
        .unwrap()
        .delta_s
        .unwrap();
    println!("reference stop: flagged {flagged}, delta {before:.3} -> {after:.3}");
    assert!((before - after - 10.0).abs() < 0.1);
}

#[test]
fn gaps_break_unless_bridged_and_bridged_spans_are_flagged() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let rl = simulate(track, &Sim::default());
    let r = build_ref(&rl, &p);
    let base = simulate(
        track,
        &Sim {
            pert: Perturbation::research(),
            ..Sim::default()
        },
    );
    let t_gap = base.t_line0_ns as f64 * 1e-9 + 0.45 * base.lap_time;
    // S09: 3 s gap, never bridged
    let cl = base.clone().with_gap(t_gap, t_gap + 3.0);
    let (pts, ev) = run(&cl, r.clone(), &p, None, true);
    let ends: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            Emit::RunEnd { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect();
    assert_eq!(ends[0], Reason::Gap);
    let after: Vec<_> = pts
        .iter()
        .filter(|q| q.t_ns > (t_gap * 1e9) as i64 && q.t_ns < cl.t_line1_ns)
        .collect();
    assert!(after.iter().all(|q| q.quality == Quality::Unavailable));
    // S09b: 0.8 s gap bridged as an estimate
    let cl = base.clone().with_gap(t_gap, t_gap + 0.8);
    let (pts, ev) = run(&cl, r.clone(), &p, None, true);
    let s = score(
        &rl,
        &r,
        &cl,
        &pts,
        &[Quality::Anchored],
        cl.t_line0_ns,
        cl.t_line1_ns,
    );
    let flagged = pts
        .iter()
        .filter(|q| q.reason == Reason::BridgedGap)
        .count();
    println!(
        "bridged 0.8 s gap: rms {:.3} max {:.3} cov {:.3}, flagged {flagged}, anchors {}",
        s.rms,
        s.max,
        s.coverage,
        accepted(&ev)
    );
    assert!(flagged > 0);
    assert!(s.rms < 1.0);
}

/// Open track with one 2.4 km straight between corner groups.
fn sparse_track() -> Track {
    let mut segs = vec![Seg::S(200.0)];
    for (a, r) in [(-1.2, 60.0), (0.8, 90.0), (-1.5, 50.0)] {
        segs.push(Seg::C(a, r));
        segs.push(Seg::S(180.0));
    }
    segs.push(Seg::S(2400.0));
    for (a, r) in [(-0.9, 70.0), (1.4, 55.0), (-1.1, 80.0)] {
        segs.push(Seg::C(a, r));
        segs.push(Seg::S(200.0));
    }
    Track::from_segments("sparse", &segs)
}

#[test]
fn sparse_anchors_respect_the_horizon_and_revise_later() {
    let p = Params::default();
    let track = sparse_track();
    let (rs, cs) = s07();
    let rl = simulate(
        &track,
        &Sim {
            pert: Perturbation::default(),
            ..rs
        },
    );
    let cl = simulate(
        &track,
        &Sim {
            pert: Perturbation::default(),
            ..cs
        },
    );
    let r = build_ref(&rl, &p);
    let (pts, ev) = run(&cl, r.clone(), &p, None, true);
    let lv = live(&ev);
    let horizon_unavail = lv.iter().filter(|q| q.reason == Reason::Horizon).count();
    let max_prov = lv
        .iter()
        .filter(|q| q.quality == Quality::Provisional)
        .map(|q| q.h_m.unwrap())
        .fold(0.0, f64::max);
    let corr: Vec<usize> = ev
        .iter()
        .filter_map(|e| match e {
            Emit::Correction { correction, .. } => Some(correction.points.len()),
            _ => None,
        })
        .collect();
    let s = score(
        &rl,
        &r,
        &cl,
        &pts,
        &[Quality::Anchored],
        cl.t_line0_ns,
        cl.t_line1_ns,
    );
    println!(
        "sparse: live horizon-unavailable {horizon_unavail}, max provisional h {max_prov:.1} m, corrections {corr:?}, final rms {:.3} max {:.3} cov {:.3}",
        s.rms, s.max, s.coverage
    );
    assert!(
        horizon_unavail > 1000,
        "the long straight must exceed the horizon live"
    );
    assert!(max_prov <= 3.0 + 0.03 * p.horizon_m + 1e-9);
    assert!(corr.iter().all(|&n| n <= p.max_correction_points));
    assert!(s.rms < 1.0);
}

/// Repeated identical corner groups: the shape alone is ambiguous.
fn repeated_track() -> Track {
    let mut segs = vec![Seg::S(150.0)];
    for _ in 0..10 {
        segs.push(Seg::C(-1.3, 60.0));
        segs.push(Seg::S(140.0));
    }
    Track::from_segments("repeated", &segs)
}

#[test]
fn repeated_anchors_never_produce_a_wrong_association() {
    let p = Params::default();
    let track = repeated_track();
    let (rs, cs) = s07();
    let rl = simulate(
        &track,
        &Sim {
            pert: Perturbation::default(),
            ..rs
        },
    );
    // the current starts 25 m "late" against its boundary (offset start)
    let cl = simulate(
        &track,
        &Sim {
            pert: Perturbation::default(),
            ..cs
        },
    );
    let r = build_ref(&rl, &p);
    let (pts, ev) = run(&cl, r.clone(), &p, None, true);
    let s = score(
        &rl,
        &r,
        &cl,
        &pts,
        &[Quality::Anchored],
        cl.t_line0_ns,
        cl.t_line1_ns,
    );
    println!(
        "repeated: anchors {} accepted {} rejected {}; rms {:.3} max {:.3} cov {:.3}",
        r.anchors.len(),
        accepted(&ev),
        rejected(&ev),
        s.rms,
        s.max,
        s.coverage
    );
    assert!(s.max < 3.0, "no wrong association: max {}", s.max);
}

#[test]
fn detour_off_track_or_pit_lane_is_rejected_not_absorbed() {
    // the current drives 60 m more (pit-lane-like detour) in the middle
    let p = Params::default();
    let mut a = vec![Seg::S(200.0)];
    let corners = [
        (-1.2, 60.0),
        (0.8, 90.0),
        (-1.5, 50.0),
        (1.0, 70.0),
        (-0.9, 70.0),
        (1.4, 55.0),
        (-1.1, 80.0),
        (0.7, 120.0),
    ];
    let mut b = a.clone();
    for (k, (ang, rad)) in corners.iter().enumerate() {
        for v in [&mut a, &mut b] {
            v.push(Seg::C(*ang, *rad));
        }
        a.push(Seg::S(200.0));
        b.push(Seg::S(if k == 3 { 260.0 } else { 200.0 }));
    }
    let ta = Track::from_segments("ref", &a);
    let tb = Track::from_segments("detour", &b);
    let rl = simulate(&ta, &Sim::default());
    let cl = simulate(&tb, &Sim::default());
    let r = build_ref(&rl, &p);
    let (pts, ev) = run(&cl, r.clone(), &p, None, true);
    // truth: position on the current track maps to the reference track
    // as s (before the detour) or s - 60 (after it)
    let x0 = tb.corners[3].0 + 60.0;
    let mut worst: f64 = 0.0;
    for q in pts
        .iter()
        .filter(|q| q.quality == Quality::Anchored && q.t_ns <= cl.t_line1_ns)
    {
        let sc = cl.s_at(q.t_ns as f64 * 1e-9).unwrap();
        let truth = if sc < x0 {
            sc
        } else if sc > x0 + 60.0 {
            sc - 60.0
        } else {
            continue;
        };
        let tau = r.time_at(q.u_m.unwrap()).unwrap();
        let sr = rl.s_at(tau + rl.t_line0_ns as f64 * 1e-9).unwrap();
        worst = worst.max((sr - truth).abs());
    }
    println!(
        "detour: accepted {} rejected {}, worst anchored error {worst:.2} m",
        accepted(&ev),
        rejected(&ev)
    );
    assert!(rejected(&ev) >= 1);
    assert!(
        worst < 35.0,
        "a detour may only distort the segment containing it: {worst}"
    );
}

#[test]
fn partial_recording_and_invalid_end_never_close_the_lap() {
    let p = Params::default();
    let track = &research_tracks()[0];
    let rl = simulate(track, &Sim::default());
    let cl = simulate(
        track,
        &Sim {
            pert: Perturbation::research(),
            ..Sim::default()
        },
    );
    let r = build_ref(&rl, &p);
    let t_cut = cl.t_line0_ns + (0.6 * cl.lap_time * 1e9) as i64;
    // S12: recording ends at 60 % (no end boundary)
    let mut c = Comparator::new(p.clone(), vec![r.clone()], vec![cl.t_line0_ns], None);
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
        t_cut,
        &mut ev,
    );
    c.finish(false, &mut ev);
    let pairs = &final_pairs(&ev)[0].1[0];
    assert!(pairs.iter().all(|p| p.kind != PairKind::End));
    let pts = fold(&ev, 1).remove(0);
    let last_pair = pairs.last().unwrap().cur_m;
    for q in &pts {
        if q.d_m > last_pair + p.horizon_m {
            assert_eq!(q.quality, Quality::Unavailable);
        }
    }
    // S11: end boundary 60 m early, declared invalid -> no end pair
    let t_early = cl.t_at(track.length() - 60.0).unwrap();
    let mut c = Comparator::new(p.clone(), vec![r], vec![cl.t_line0_ns], None);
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
        (t_early * 1e9) as i64,
        &mut ev,
    );
    c.finish(false, &mut ev);
    assert!(
        final_pairs(&ev)[0].1[0]
            .iter()
            .all(|p| p.kind != PairKind::End)
    );
}

#[test]
fn s03_event_differences_preserved_within_2m() {
    let p = Params::default();
    for track in research_tracks() {
        let rl = simulate(&track, &Sim::default());
        let cl = simulate(
            &track,
            &Sim {
                pert: Perturbation::research(),
                ..Sim::default()
            },
        );
        let r = build_ref(&rl, &p);
        let (pts, ev) = run(&cl, r.clone(), &p, None, true);
        let pairs = &final_pairs(&ev)[0].1[0];
        let cur = CurrentInputs {
            speed: cl.ch("SPEED"),
            brake: Some(cl.ch("BRAKE")),
            throttle: Some(cl.ch("THROTTLE")),
            t0_ns: cl.t_line0_ns,
        };
        let lap_pts: Vec<_> = pts
            .iter()
            .copied()
            .filter(|q| q.t_ns <= cl.t_line1_ns)
            .collect();
        let a = analyse(&r, &cur, &lap_pts, pairs, &Thresholds::default());
        let mut worst: f64 = 0.0;
        let mut n = 0;
        let mut big = 0;
        for e in a.events.iter().filter(|e| e.diff_m.is_some()) {
            // truth: true positions of the two events on the centreline
            let (Some(rm), Some(cm)) = (e.ref_m, e.cur_m) else {
                continue;
            };
            let sr_ref = rl
                .s_at(r.time_at(rm).unwrap() + rl.t_line0_ns as f64 * 1e-9)
                .unwrap();
            let sr_cur = rl
                .s_at(r.time_at(cm).unwrap() + rl.t_line0_ns as f64 * 1e-9)
                .unwrap();
            let meas = sr_cur - sr_ref;
            // the current event's true position: invert u -> current time
            let tc = event_time(&lap_pts, cm);
            let true_diff = cl.s_at(tc).unwrap() - sr_ref;
            let err = meas - true_diff;
            worst = worst.max(err.abs());
            n += 1;
            if true_diff.abs() > 10.0 {
                big += 1;
                assert!(
                    e.directional,
                    "{} {} true {true_diff:.1} m must be directional",
                    e.window, e.event
                );
            }
        }
        println!(
            "{}: S03 events compared {n}, perturbed (>10 m) {big}, worst error {worst:.3} m",
            track.name
        );
        assert!(n > 20 && big >= 3);
        // segment times add up to the lap delta and are all available
        let total: f64 = a
            .segments
            .iter()
            .map(|g| g.diff_s.expect("segment available"))
            .sum();
        let lap_delta = cl.lap_time - rl.lap_time;
        println!(
            "{}: {} segments, sum of differences {total:.4} s vs lap delta {lap_delta:.4} s",
            track.name,
            a.segments.len()
        );
        assert!((total - lap_delta).abs() < 0.002);
        assert!(worst < 2.0, "event difference error {worst}");
    }
}

fn event_time(pts: &[telemetry_analysis::align::CmpPoint], u: f64) -> f64 {
    let i = pts.partition_point(|q| q.u_m.is_none_or(|x| x < u));
    let (a, b) = (&pts[i - 1], &pts[i]);
    let f = (u - a.u_m.unwrap()) / (b.u_m.unwrap() - a.u_m.unwrap());
    (a.t_ns as f64 + f * (b.t_ns - a.t_ns) as f64) * 1e-9
}

#[test]
fn wrong_80m_association_negative_control() {
    // The superseded locator with a low correlation threshold and no
    // spacing/ambiguity guards (research negative control) versus the
    // accepted parameters, on S07 of every research and held-out track.
    let (rs, cs) = s07();
    let weak = Params {
        anchors: AnchorParams {
            plateau_locator: true,
            min_corr: 0.8,
            spacing_guard: false,
            ambiguity_guard: false,
            loc_guard: false,
            ..AnchorParams::default()
        },
        ..Params::default()
    };
    let good = Params::default();
    let mut tracks = research_tracks().to_vec();
    tracks.extend(held_out());
    let mut weak_worst: f64 = 0.0;
    for track in &tracks {
        let rl = simulate(track, &rs);
        let cl = simulate(track, &cs);
        for (name, p) in [("weak", &weak), ("accepted", &good)] {
            let r = build_ref(&rl, p);
            let (pts, _) = run(&cl, r.clone(), p, None, true);
            let s = score(
                &rl,
                &r,
                &cl,
                &pts,
                &[Quality::Anchored],
                cl.t_line0_ns,
                cl.t_line1_ns,
            );
            println!("{} {name}: rms {:.2} max {:.2}", track.name, s.rms, s.max);
            if name == "weak" {
                weak_worst = weak_worst.max(s.max);
            } else {
                assert!(s.max < 5.0, "accepted parameters must not mis-associate");
            }
        }
    }
    println!("research/held-out weak-parameter worst {weak_worst:.1} m");
    // Deterministic large mis-association: generated tracks 66 and 152
    // (found by a seed search over 1..200, `tests/search_negative.rs`)
    // reproduce the research failure (plateau locator, correlation 0.8,
    // no guards): ~80-90 m wrong associations. The accepted parameters
    // refuse them.
    for seed in [66u64, 152] {
        let track = make_track(true, seed, 12, 300.0);
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let mut worst = [0.0f64; 2];
        for (k, p) in [&weak, &good].into_iter().enumerate() {
            let r = build_ref(&rl, p);
            let (pts, ev) = run(&cl, r.clone(), p, None, true);
            let s = score(
                &rl,
                &r,
                &cl,
                &pts,
                &[Quality::Anchored],
                cl.t_line0_ns,
                cl.t_line1_ns,
            );
            println!(
                "seed {seed} {}: accepted {} rejected {}; rms {:.2} max {:.2}",
                ["weak", "accepted"][k],
                accepted(&ev),
                rejected(&ev),
                s.rms,
                s.max
            );
            worst[k] = s.max;
        }
        assert!(
            worst[0] > 60.0,
            "negative control must reproduce the wrong association: {}",
            worst[0]
        );
        assert!(
            worst[1] < 5.0,
            "accepted guards must refuse it: {}",
            worst[1]
        );
    }
}

fn held_out() -> Vec<Track> {
    // never used for tuning: different seeds, densities and an open track
    vec![
        make_track(true, 21, 18, 280.0),
        make_track(true, 34, 25, 220.0),
        make_track(false, 55, 15, 350.0),
    ]
}

#[test]
fn held_out_sweep_of_generated_tracks() {
    // Regression guard over 30 generated closed tracks never used for
    // tuning. Bounds are regression limits, not accuracy claims; the full
    // 200-track distribution is recorded in the SPEC-003B evidence.
    let p = Params::default();
    let (rs, cs) = s07();
    let mut worst = (0.0f64, 0.0f64);
    for seed in 200..230u64 {
        let track = make_track(true, seed, 12, 300.0);
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (pts, _) = run(&cl, r.clone(), &p, None, true);
        let s = score(
            &rl,
            &r,
            &cl,
            &pts,
            &[Quality::Anchored],
            cl.t_line0_ns,
            cl.t_line1_ns,
        );
        worst = (worst.0.max(s.rms), worst.1.max(s.max));
        assert!(s.max < 5.0, "seed {seed}: max {}", s.max);
        assert!(s.rms < 1.5, "seed {seed}: rms {}", s.rms);
    }
    println!(
        "held-out sweep 200..230: worst rms {:.3} worst max {:.3}",
        worst.0, worst.1
    );
}

#[test]
fn held_out_tracks() {
    let p = Params::default();
    let (rs, cs) = s07();
    for track in held_out() {
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (pts, ev) = run(&cl, r.clone(), &p, None, true);
        let s = score(
            &rl,
            &r,
            &cl,
            &pts,
            &[Quality::Anchored],
            cl.t_line0_ns,
            cl.t_line1_ns,
        );
        println!(
            "held-out {} ({:.0} m): S07 rms {:.3} max {:.3} cov {:.3} anchors {}/{} rejected {}",
            track.name,
            track.length(),
            s.rms,
            s.max,
            s.coverage,
            accepted(&ev),
            r.anchors.len(),
            rejected(&ev)
        );
        assert!(s.rms < 1.0, "held-out rms {}", s.rms);
    }
}
