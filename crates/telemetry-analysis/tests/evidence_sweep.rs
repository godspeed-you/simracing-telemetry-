//! Evidence sweep (ignored; run with `--ignored --nocapture`, release):
//! S07 on 199 generated closed tracks with the accepted parameters and
//! with the research negative-control parameters. Used to find the
//! deterministic negative-control seeds and to record the held-out
//! distribution in the SPEC-003B evidence.
mod common;
use common::*;
use telemetry_analysis::Quality;
use telemetry_analysis::align::Params;
use telemetry_analysis::anchors::AnchorParams;
use telemetry_analysis::synth::{make_track, simulate};

#[test]
#[ignore]
fn generated_track_sweep() {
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
    let mut worst_rms: f64 = 0.0;
    let mut cov: f64 = 1.0;
    for seed in 1..200u64 {
        let track = make_track(true, seed, 12, 300.0);
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let mut m = [0.0; 2];
        let mut rms = 0.0;
        for (k, p) in [&weak, &good].into_iter().enumerate() {
            let r = build_ref(&rl, p);
            let (pts, _) = run(&cl, r.clone(), p, None, true);
            let sc = score(
                &rl,
                &r,
                &cl,
                &pts,
                &[Quality::Anchored],
                cl.t_line0_ns,
                cl.t_line1_ns,
            );
            m[k] = sc.max;
            if k == 1 && (sc.rms > 1.0 || sc.coverage < 0.95) {
                println!(
                    "  seed {seed}: rms {:.3} max {:.2} cov {:.3}",
                    sc.rms, sc.max, sc.coverage
                );
            }
            if k == 1 {
                rms = sc.rms;
                worst_rms = f64::max(worst_rms, sc.rms);
                cov = f64::min(cov, sc.coverage);
            }
        }
        if m[0] > 50.0 || m[1] > 2.5 {
            println!(
                "seed {seed} len {:.0}: weak max {:.1} accepted max {:.1} rms {rms:.2}",
                track.length(),
                m[0],
                m[1]
            );
        }
    }
    println!("worst accepted rms {worst_rms:.3}, min coverage {cov:.3}");
}

#[test]
#[ignore]
fn provisional_error_and_live_availability() {
    // Provisional (unit-slope) error as a function of distance since the
    // last pair, and the share of live points that are available, on S07.
    use telemetry_analysis::align::Emit;
    use telemetry_analysis::synth::research_tracks;
    let p = Params {
        horizon_m: 2000.0,
        horizon_tight_m: 2000.0,
        ..Params::default()
    };
    let (rs, cs) = s07();
    let mut buckets = vec![(0.0f64, 0usize, 0.0f64); 20];
    for track in research_tracks()
        .into_iter()
        .chain((200..210).map(|s| make_track(true, s, 12, 300.0)))
    {
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (_, ev) = run(&cl, r.clone(), &p, None, true);
        let mut last_pair = 0.0;
        for e in &ev {
            match e {
                Emit::Match {
                    outcome: telemetry_analysis::align::MatchOutcome::Accepted { cur_m, .. },
                    ..
                } => last_pair = *cur_m,
                Emit::Point {
                    slot: 0, point: q, ..
                } if q.quality == Quality::Provisional && q.t_ns <= cl.t_line1_ns => {
                    let since = q.d_m - last_pair;
                    let Ok(tau) = r.time_at(q.u_m.unwrap()) else {
                        continue;
                    };
                    let (Some(sr), Some(sc)) = (
                        rl.s_at(tau + rl.t_line0_ns as f64 * 1e-9),
                        cl.s_at(q.t_ns as f64 * 1e-9),
                    ) else {
                        continue;
                    };
                    let k = ((since / 100.0) as usize).min(19);
                    let e = (sr - sc).abs();
                    buckets[k].0 += e * e;
                    buckets[k].1 += 1;
                    buckets[k].2 = buckets[k].2.max(e);
                }
                _ => {}
            }
        }
    }
    for (k, (se, n, mx)) in buckets.iter().enumerate() {
        if *n > 0 {
            println!(
                "provisional {:4}-{:4} m since pair: rms {:.2} max {:.2} m (n {n})",
                k * 100,
                k * 100 + 100,
                (se / *n as f64).sqrt(),
                mx
            );
        }
    }
    let p = Params::default();
    for track in research_tracks() {
        let rl = simulate(&track, &rs);
        let cl = simulate(&track, &cs);
        let r = build_ref(&rl, &p);
        let (_, ev) = run(&cl, r, &p, None, true);
        let lv: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                Emit::Point { slot: 0, point, .. }
                    if point.t_ns > cl.t_line0_ns && point.t_ns <= cl.t_line1_ns =>
                {
                    Some(*point)
                }
                _ => None,
            })
            .collect();
        let avail = lv
            .iter()
            .filter(|q| q.quality != Quality::Unavailable)
            .count();
        println!(
            "{}: live available {:.1} % of {} points (final after corrections: 100 %)",
            track.name,
            100.0 * avail as f64 / lv.len() as f64,
            lv.len()
        );
    }
}

#[test]
#[ignore]
fn flat_policy_sweep() {
    // ADR-0006 amendment 1: reject flat refinements vs keep the centroid
    // pair, on S07 of the research tracks and 199 generated tracks.
    use telemetry_analysis::align::Emit;
    use telemetry_analysis::synth::research_tracks;
    let (rs, cs) = s07();
    let reject = Params::default();
    let mut fb = Params::default();
    fb.anchors.loc_centroid_fallback = true;
    let mut tracks = research_tracks().to_vec();
    tracks.extend((1..200u64).map(|s| make_track(true, s, 12, 300.0)));
    let mut agg = [(0.0f64, 0.0f64, 0usize, 0.0f64); 2];
    for (ti, track) in tracks.iter().enumerate() {
        let rl = simulate(track, &rs);
        let cl = simulate(track, &cs);
        for (k, p) in [&reject, &fb].into_iter().enumerate() {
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
            let acc = ev
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        Emit::Match {
                            outcome: telemetry_analysis::align::MatchOutcome::Accepted { .. },
                            ..
                        }
                    )
                })
                .count();
            agg[k].0 = agg[k].0.max(s.max);
            agg[k].1 = agg[k].1.max(s.rms);
            agg[k].2 += acc;
            agg[k].3 += s.rms;
            if ti < 2 {
                println!(
                    "{} {}: rms {:.3} max {:.3} anchors {acc}",
                    track.name,
                    ["reject", "centroid"][k],
                    s.rms,
                    s.max
                );
            }
            if s.max > 3.5 {
                println!(
                    "  {} {}: max {:.2} rms {:.2}",
                    track.name,
                    ["reject", "centroid"][k],
                    s.max,
                    s.rms
                );
            }
        }
    }
    for (k, a) in agg.iter().enumerate() {
        println!(
            "{}: worst max {:.2} m, worst rms {:.3} m, mean rms {:.3} m, anchors {}",
            ["reject", "centroid"][k],
            a.0,
            a.1,
            a.3 / tracks.len() as f64,
            a.2
        );
    }
}
