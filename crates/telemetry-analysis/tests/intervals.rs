//! Interval classification (`laps-1`) on synthetic sessions.
mod common;
use telemetry_analysis::intervals::{
    BoundarySource, FactInputs, IntervalClass, SessionFacts, classify, facts, intervals,
    layout_stats,
};
use telemetry_analysis::series::Series;
use telemetry_analysis::synth::{Lap, Line, Sim, research_tracks, simulate};

fn session(l: &Lap, fuel: Option<&Series>, gear: Option<&Series>) -> SessionFacts {
    let markers = vec![
        (l.t_line0_ns, "microseconds".to_string(), 1000.0),
        (l.t_line1_ns, "microseconds".to_string(), 1000.0),
    ];
    facts(&FactInputs {
        speed: l.ch("SPEED"),
        yaw: Some(l.ch("ROTY")),
        fuel,
        rpm: None,
        gear,
        lap_beacon: None,
        duration_ns: *l.ch("SPEED").t_ns.last().unwrap(),
        markers: &markers,
    })
}

fn laps(n: u64) -> Vec<Lap> {
    let track = &research_tracks()[0];
    (0..n)
        .map(|k| {
            simulate(
                track,
                &Sim {
                    line: Line {
                        amplitude: 2.0,
                        seed: 40 + k,
                    },
                    t_pre: 2.0 + k as f64 * 0.37,
                    ..Sim::default()
                },
            )
        })
        .collect()
}

#[test]
fn closed_lap_between_markers_is_consistent_edges_are_partial() {
    let ls = laps(3);
    let fs: Vec<SessionFacts> = ls.iter().map(|l| session(l, None, None)).collect();
    let stats = layout_stats(&fs.iter().collect::<Vec<_>>());
    assert_eq!(stats.closed_n, 3);
    assert!((stats.limiter_mps.unwrap() - 40.0).abs() < 0.5);
    let mut iv = intervals(&fs[0], stats.limiter_mps);
    classify(&mut iv, &stats);
    let classes: Vec<_> = iv.iter().map(|i| i.class).collect();
    // the synthetic car already drives at the line speed (40 m/s) when the
    // recording starts and ends, so the limiter-speed edge rule infers
    // crossings there; the open edge intervals are then inconsistent
    assert_eq!(
        classes,
        vec![
            IntervalClass::Inconsistent,
            IntervalClass::Consistent,
            IntervalClass::Inconsistent
        ]
    );
    assert_eq!(iv[0].start.source, BoundarySource::FileStart);
    assert_eq!(iv[2].end.source, BoundarySource::FileEnd);
    // without a limiter speed the edges carry no crossing evidence
    let mut iv0 = intervals(&fs[0], None);
    classify(&mut iv0, &stats);
    let c0: Vec<_> = iv0.iter().map(|i| i.class).collect();
    assert_eq!(
        c0,
        vec![
            IntervalClass::Partial,
            IntervalClass::Consistent,
            IntervalClass::Partial
        ]
    );
    let lap = &iv[1];
    assert_eq!(lap.start.source, BoundarySource::Ldx);
    assert_eq!(lap.timing, "unverified");
    assert_eq!(lap.distance_check, "pass");
    assert_eq!(lap.direction.as_deref(), Some("clockwise"));
    assert!(
        lap.reasons
            .iter()
            .any(|r| r.contains("no independent timing"))
    );
    assert!(
        iv.iter().all(|i| i.class != IntervalClass::Verified),
        "verified is never produced"
    );
    // marker resolution is an upper estimate from the raw value
    assert!(fs[0].markers[0].resolution_ns >= 1000);
}

#[test]
fn reset_takes_precedence_over_distance_and_heading() {
    let ls = laps(3);
    let mut fs: Vec<SessionFacts> = ls.iter().map(|l| session(l, None, None)).collect();
    let l = &ls[0];
    let t_mid = l.t_line0_ns as f64 * 1e-9 + 30.0;
    let fuel = common::step_series(l.ch("SPEED"), 40.0, t_mid, f64::INFINITY, 45.0);
    fs[0] = session(l, Some(&fuel), None);
    let stats = layout_stats(&fs.iter().collect::<Vec<_>>());
    let mut iv = intervals(&fs[0], stats.limiter_mps);
    classify(&mut iv, &stats);
    assert_eq!(iv[1].class, IntervalClass::Interrupted);
    assert_eq!(iv[1].reasons, vec!["1 reset(s) inside".to_string()]);
}

#[test]
fn reverse_gap_and_too_few_closed_candidates_are_inconsistent() {
    let ls = laps(3);
    let l = &ls[0];
    let t_mid = l.t_line0_ns as f64 * 1e-9 + 30.0;
    let gear = common::step_series(l.ch("SPEED"), 3.0, t_mid, t_mid + 1.0, -1.0);
    let f = session(l, None, Some(&gear));
    let fs: Vec<SessionFacts> = ls.iter().map(|l| session(l, None, None)).collect();
    let stats = layout_stats(&fs.iter().collect::<Vec<_>>());
    let mut iv = intervals(&f, stats.limiter_mps);
    classify(&mut iv, &stats);
    assert_eq!(iv[1].class, IntervalClass::Inconsistent);
    assert!(iv[1].reasons.iter().any(|r| r.contains("reverse")));
    // a gap > 1 s: distance unknown
    let g = l.clone().with_gap(t_mid, t_mid + 2.0);
    let f = session(&g, None, None);
    let mut iv = intervals(&f, stats.limiter_mps);
    classify(&mut iv, &stats);
    assert_eq!(iv[1].class, IntervalClass::Inconsistent);
    assert_eq!(iv[1].distance_m, None);
    // only two closed candidates for the layout: fail closed
    let stats2 = layout_stats(&fs[..2].iter().collect::<Vec<_>>());
    let mut iv = intervals(&fs[0], stats2.limiter_mps);
    classify(&mut iv, &stats2);
    assert_eq!(iv[1].class, IntervalClass::Inconsistent);
    assert!(iv[1].distance_check.starts_with("not-evaluable"));
}

#[test]
fn distance_outside_tolerance_is_inconsistent() {
    let ls = laps(3);
    let fs: Vec<SessionFacts> = ls.iter().map(|l| session(l, None, None)).collect();
    let mut stats = layout_stats(&fs.iter().collect::<Vec<_>>());
    stats.median_m = stats.median_m.map(|m| m * 1.01);
    let mut iv = intervals(&fs[0], stats.limiter_mps);
    classify(&mut iv, &stats);
    assert_eq!(iv[1].class, IntervalClass::Inconsistent);
    assert_eq!(iv[1].distance_check, "fail");
}
