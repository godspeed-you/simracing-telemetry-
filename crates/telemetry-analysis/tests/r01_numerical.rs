//! R01 numerical correctness on synthetic laps with exact ground truth.
//! Synthetic accuracy only: this does not verify real track position.
mod common;
use common::*;
use telemetry_analysis::Quality;
use telemetry_analysis::align::{Emit, MatchOutcome, Params};
use telemetry_analysis::synth::{Perturbation, Sim, research_tracks, simulate};

#[test]
fn r01_identical_interval_delta_below_1ms() {
    let p = Params::default();
    for track in research_tracks() {
        let l = simulate(&track, &Sim::default());
        let r = build_ref(&l, &p);
        let (pts, _) = run(&l, r, &p, None, true);
        let mut n = 0;
        let mut worst: f64 = 0.0;
        for q in pts
            .iter()
            .filter(|q| q.quality == Quality::Anchored && q.t_ns <= l.t_line1_ns)
        {
            let d = q.delta_s.expect("delta on anchored point");
            worst = worst.max(d.abs());
            n += 1;
        }
        println!(
            "{}: identical anchored points {n}, max |delta| {worst:.2e} s",
            track.name
        );
        assert!(n > 1000);
        assert!(worst < 1e-3, "identical delta {worst}");
        let last = pts.iter().rfind(|q| q.t_ns <= l.t_line1_ns).unwrap();
        assert_eq!(last.quality, Quality::Anchored);
        assert!(last.delta_s.unwrap().abs() < 1e-3);
    }
}

#[test]
fn r01_known_offset_sign_and_value() {
    // current is slower in three corners: delta must be positive and
    // follow the true elapsed-time difference
    let p = Params::default();
    for track in research_tracks() {
        let rl = simulate(&track, &Sim::default());
        let slow = Perturbation {
            corner_speed_scale: vec![(2, 0.9), (6, 0.85), (10, 0.9)],
            ..Perturbation::default()
        };
        let cl = simulate(
            &track,
            &Sim {
                pert: slow,
                t_pre: 4.7,
                ..Sim::default()
            },
        );
        let r = build_ref(&rl, &p);
        let (pts, _) = run(&cl, r, &p, None, true);
        let mut se = 0.0;
        let mut mx: f64 = 0.0;
        let mut n = 0;
        for q in pts
            .iter()
            .filter(|q| q.quality == Quality::Anchored && q.t_ns <= cl.t_line1_ns)
        {
            let Some(t) = true_delta(&rl, &cl, q.t_ns as f64 * 1e-9) else {
                continue;
            };
            let e = q.delta_s.unwrap() - t;
            se += e * e;
            mx = mx.max(e.abs());
            n += 1;
        }
        let rms = (se / n as f64).sqrt();
        let end = pts
            .iter()
            .rfind(|q| q.t_ns <= cl.t_line1_ns)
            .unwrap()
            .delta_s
            .unwrap();
        let truth = cl.lap_time - rl.lap_time;
        println!(
            "{}: lap time diff {truth:.4} s, final delta {end:.4} s; delta err rms {rms:.4} max {mx:.4} s (n {n})",
            track.name
        );
        assert!(truth > 0.3, "perturbation must make the lap slower");
        assert!(end > 0.0);
        assert!((end - truth).abs() < 0.02, "final delta {end} vs {truth}");
        assert!(rms < 0.02 && mx < 0.05);
        // and the opposite sign with the roles swapped
        let r2 = build_ref(&cl, &p);
        let (pts2, _) = run(&rl, r2, &p, None, true);
        let end2 = pts2
            .iter()
            .rfind(|q| q.t_ns <= rl.t_line1_ns)
            .unwrap()
            .delta_s
            .unwrap();
        assert!((end2 + truth).abs() < 0.02, "swapped final delta {end2}");
    }
}

#[test]
fn r01_s07_aligned_rms_below_1m() {
    let p = Params::default();
    let (rs, cs) = s07();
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
        let acc = ev
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Emit::Match {
                        outcome: MatchOutcome::Accepted { .. },
                        ..
                    }
                )
            })
            .count();
        println!(
            "{}: S07 anchored rms {:.3} m max {:.3} m n {} coverage {:.3}; anchors {acc}/{}",
            track.name,
            s.rms,
            s.max,
            s.n,
            s.coverage,
            r.anchors.len()
        );
        assert!(s.rms < 1.0, "S07 rms {}", s.rms);
        assert!(s.coverage > 0.99);
    }
}

#[test]
fn r01_s02_phase_recovery_within_half_metre() {
    let p = Params::default();
    for track in research_tracks() {
        let rl = simulate(&track, &Sim::default());
        for (t_pre, phase) in [(9.3, 0.41), (3.05, 0.77), (5.5, 0.13)] {
            let cl = simulate(
                &track,
                &Sim {
                    t_pre,
                    phase,
                    ..Sim::default()
                },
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
            println!(
                "{}: S02 t_pre {t_pre} phase {phase}: rms {:.4} max {:.4} m",
                track.name, s.rms, s.max
            );
            assert!(s.max < 0.5, "phase recovery max {}", s.max);
        }
    }
}
