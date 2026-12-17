//! R03 real-corpus consistency regression (private data; skipped unless
//! `SIMTEL_R03_STORE` points at a store with the owner's corpus imported).
//!
//! All 15 pairs of the consistent intervals: matched anchors (>= 60),
//! leave-one-anchor-out RMS (<= 5 m) and normalized-vs-anchored RMS
//! (<= 6 m), as defined in research/experiments/d_align_real.py. These are
//! consistency regression targets, not accuracy guarantees. Only session
//! IDs (hashes) and aggregate numbers are printed.
use telemetry_analysis::Quality;
use telemetry_analysis::align::{Comparator, Emit, PairKind, Params, Streams, drive};
use telemetry_analysis::intervals::IntervalClass;
use telemetry_analysis::roles::Role;
use telemetry_reference::Library;
use telemetry_reference::compare::{Request, compare};
use telemetry_reference::data::SessionData;
use telemetry_reference::intervals::classify_sessions;
use telemetry_reference::refs::{create_full, load};
use telemetry_storage::{Store, StoreOptions};

#[test]
#[allow(clippy::needless_range_loop)] // pairs (i, j) index two parallel lists
fn r03_pairs_of_consistent_intervals() {
    let Ok(root) = std::env::var("SIMTEL_R03_STORE") else {
        eprintln!("SIMTEL_R03_STORE not set: skipped (private data)");
        return;
    };
    let (store, _) = Store::open(std::path::Path::new(&root), StoreOptions::default()).unwrap();
    let mut lib = Library::new(store);
    let all = classify_sessions(&mut lib, &[]).unwrap();
    let mut cons = Vec::new();
    for s in all.iter().filter(|s| s.duplicate_of.is_none()) {
        for iv in s
            .intervals
            .iter()
            .filter(|i| i.class == IntervalClass::Consistent)
        {
            cons.push((s.session.clone(), iv.clone()));
        }
    }
    println!("consistent intervals: {}", cons.len());
    assert_eq!(cons.len(), 6);
    let refs: Vec<_> = cons
        .iter()
        .map(|(s, iv)| create_full(&mut lib, s, &iv.key, "r03", "r03").unwrap())
        .collect();
    // R05: loaded reference arrays per representative ~20.7 km lap
    for r in &refs {
        let lap = load(&mut lib, r).unwrap();
        println!(
            "reference {} : {:.1} m, {} anchors, {} traces, arrays {} B (limit {} B), encoded {} B",
            &r.session_id[2..],
            lap.length_m,
            lap.anchors.len(),
            lap.traces.len(),
            lap.bytes(),
            telemetry_analysis::reference::MAX_REFERENCE_BYTES,
            lap.encode().len()
        );
        assert!(lap.bytes() <= telemetry_analysis::reference::MAX_REFERENCE_BYTES);
    }
    let mut worst = (usize::MAX, 0.0f64, 0.0f64);
    let mut fails = Vec::new();
    for i in 0..cons.len() {
        for j in i + 1..cons.len() {
            let (cs, civ) = &cons[j];
            let t = std::time::Instant::now();
            let rep = compare(
                &mut lib,
                &Request {
                    session: cs.clone(),
                    interval_key: civ.key.clone(),
                    references: vec![refs[i].id.clone()],
                    partial_start_ns: None,
                },
            )
            .unwrap();
            let ms = t.elapsed().as_secs_f64() * 1e3;
            let sl = &rep.payload.slots[0];
            assert!(sl.available, "{:?}", sl.unavailable_reason);
            let p = &sl.pairs;
            let anchors = p.iter().filter(|x| x.kind == PairKind::Anchor).count();
            // leave-one-anchor-out over interior pairs
            let mut se = 0.0;
            let mut n = 0;
            let mut mx: f64 = 0.0;
            for k in 1..p.len() - 1 {
                let (a, b) = (p[k - 1], p[k + 1]);
                let pred =
                    a.ref_m + (p[k].cur_m - a.cur_m) * (b.ref_m - a.ref_m) / (b.cur_m - a.cur_m);
                let e = pred - p[k].ref_m;
                se += e * e;
                mx = mx.max(e.abs());
                n += 1;
            }
            let loao = (se / n as f64).sqrt();
            // normalized versus anchored over all anchored points
            let lap = load(&mut lib, &refs[i]).unwrap();
            let l_cur = sl.points.iter().map(|q| q.d_m).fold(0.0, f64::max);
            let mut se2 = 0.0;
            let mut n2 = 0;
            for q in sl.points.iter().filter(|q| q.quality == Quality::Anchored) {
                let d = q.d_m * lap.length_m / l_cur - q.u_m.unwrap();
                se2 += d * d;
                n2 += 1;
            }
            let nva = (se2 / n2 as f64).sqrt();
            let cov = sl.summary.coverage.get("anchored").copied().unwrap_or(0.0);
            println!(
                "ref {} <- cur {}: anchors {anchors} (rejected {} {:?}), end pair {}, LOAO rms {loao:.2} max {mx:.2} m, normalized-vs-anchored rms {nva:.2} m, anchored coverage {cov:.4}, final delta {:?} s, {ms:.0} ms",
                &refs[i].session_id[2..],
                &cs[2..],
                sl.summary.anchors_rejected,
                sl.summary.rejections,
                sl.summary.end_pair,
                sl.summary.final_delta_s.map(|d| (d * 10.0).round() / 10.0)
            );
            worst = (worst.0.min(anchors), worst.1.max(loao), worst.2.max(nva));
            // the interval delta must equal the duration difference
            let dur_ref = lap.duration_ns as f64 * 1e-9;
            let fd = sl.summary.final_delta_s.expect("end pair accepted");
            assert!(
                (fd - (rep.payload.current.duration_s - dur_ref)).abs() < 0.05,
                "final delta {fd}"
            );
            if anchors < 60 || loao > 5.0 || nva > 6.0 {
                fails.push(format!("{i}-{j}"));
            }
        }
    }
    println!(
        "worst: min anchors {}, max LOAO rms {:.2} m, max normalized-vs-anchored rms {:.2} m; failing pairs {fails:?}",
        worst.0, worst.1, worst.2
    );
    // live (causal) availability on the same intervals, for the evidence
    for (k, (s, iv)) in cons.iter().enumerate().skip(1) {
        let r = load(&mut lib, &refs[0]).unwrap();
        let d = SessionData::load(
            &lib.store,
            s,
            &[Role::Speed, Role::YawRate, Role::Gear, Role::Fuel],
            false,
        )
        .unwrap();
        let mut c = Comparator::new(
            Params::default(),
            vec![r],
            vec![iv.start.t_ns, iv.end.t_ns],
            None,
        );
        let mut ev = Vec::new();
        let st = Streams {
            speed: d.get(Role::Speed).unwrap(),
            yaw: d.get(Role::YawRate),
            gear: d.get(Role::Gear),
            fuel: d.get(Role::Fuel),
        };
        let t = std::time::Instant::now();
        drive(&mut c, st, 0, iv.end.t_ns + 1_000_000_000, &mut ev);
        c.finish(true, &mut ev);
        let el = t.elapsed();
        let live: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                Emit::Point { point, .. }
                    if point.t_ns > iv.start.t_ns && point.t_ns <= iv.end.t_ns =>
                {
                    Some(*point)
                }
                _ => None,
            })
            .collect();
        let avail = live
            .iter()
            .filter(|q| q.quality != Quality::Unavailable)
            .count();
        let corr: Vec<usize> = ev
            .iter()
            .filter_map(|e| match e {
                Emit::Correction { correction, .. } => Some(correction.points.len()),
                _ => None,
            })
            .collect();
        println!(
            "live vs ref 0, cur {k}: available {:.1} % of {} points, {} corrections (max {} points, truncated {}), engine {:.1} ms ({:.2} us/sample)",
            100.0 * avail as f64 / live.len() as f64,
            live.len(),
            corr.len(),
            corr.iter().max().unwrap_or(&0),
            ev.iter()
                .filter(
                    |e| matches!(e, Emit::Correction { correction, .. } if correction.truncated)
                )
                .count(),
            el.as_secs_f64() * 1e3,
            el.as_secs_f64() * 1e6 / live.len() as f64
        );
    }
    assert!(
        fails.is_empty(),
        "pairs outside the regression targets: {fails:?}"
    );
}
