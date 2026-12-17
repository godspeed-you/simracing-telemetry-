//! R12: synthetic world coordinates of `synth-ld --profile laps` lie on the
//! synthetic geometry within the documented tolerance; the respawn is a
//! discontinuity; a session not marked synthetic has no position source.

use std::sync::Arc;
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_track::geometry::Polyline;
use telemetry_track::position::PosQuality;
use telemetry_track::source::{ChannelPositionSource, Continuity};

/// Distance from `p` to the nearest segment of `pts` (closed).
fn dist_to(pts: &[[f32; 2]], p: [f32; 2]) -> f64 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let (ax, ay, bx, by) = (
                f64::from(a[0]),
                f64::from(a[1]),
                f64::from(b[0]),
                f64::from(b[1]),
            );
            let (px, py) = (f64::from(p[0]), f64::from(p[1]));
            let (dx, dy) = (bx - ax, by - ay);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 {
                (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (px - ax - t * dx).hypot(py - ay - t * dy)
        })
        .fold(f64::INFINITY, f64::min)
}

fn import(ld: &[u8], ldx: &[u8]) -> Arc<telemetry_core::session::Session> {
    Arc::new(
        import_ld(
            InputFile {
                file_name: "laps.ld",
                bytes: ld,
            },
            Some(InputFile {
                file_name: "laps.ldx",
                bytes: ldx,
            }),
            &ImportOptions::default(),
        )
        .unwrap(),
    )
}

#[test]
fn synthetic_positions_lie_on_the_synthetic_geometry() {
    let s = telemetry_reference::synthld::default_session();
    let g = &s.geometry;
    g.validate().unwrap();
    assert_eq!(
        g.provenance.kind,
        telemetry_track::geometry::ProvenanceKind::Synthetic
    );
    let racing = &g.sections[0];
    assert!(racing.closed);
    let line = Polyline::new(racing);
    assert!(
        (line.length() - s.track_length_m).abs() < 10.0,
        "geometry {} vs track {}",
        line.length(),
        s.track_length_m
    );
    let sess = import(&s.ld, &s.ldx);
    assert!(sess.meta.source.synthetic);
    let src = ChannelPositionSource::find(&sess).expect("synthetic position source");
    assert_eq!(src.map.coordinate_system, g.coordinate_system.id);
    let mut worst: f64 = 0.0;
    let mut cont = Continuity::default();
    let mut teleports = 0;
    let end = *s.markers_ns.last().unwrap();
    let mut t = 1_000_000_000i64;
    let (d0, d1) = s.position_dropout_s.expect("dropout");
    let (d0, d1) = ((d0 * 1e9) as i64, (d1 * 1e9) as i64);
    let mut stale_seen = 0;
    while t < end {
        let v = src.sample(t);
        assert_eq!(v.quality, PosQuality::Synthetic);
        let xy =
            v.xy.expect("position available (the last valid one in the dropout)");
        if t >= d0 + 1_100_000_000 && t < d1 {
            // in the dropout: the last valid sample, stale after 1 s, never
            // a future one
            assert!(v.stale, "stale at {t}");
            assert!(v.heading.is_none(), "stale heading withheld");
            stale_seen += 1;
            t += 50_000_000;
            continue;
        }
        if !(d0..d1 + 50_000_000).contains(&t) {
            assert!(v.heading.is_some());
            assert!(!v.stale, "20 Hz samples are fresh at {t}");
        }
        worst = worst.max(dist_to(&racing.points, xy));
        if cont.is_discontinuous(0, t, Some(xy)) && t > 1_000_000_000 {
            teleports += 1;
        }
        t += 50_000_000;
    }
    println!(
        "synthetic positions: max distance to the geometry {worst:.3} m, {teleports} discontinuities"
    );
    // tolerance: positions are centreline points of the 0.5 m model grid,
    // the geometry keeps every 5 m (chord error of the tightest corner)
    assert!(worst < 0.5, "{worst}");
    assert!(stale_seen >= 30, "{stale_seen}");
    // the respawn teleport and the return after the 3 s dropout (gap > 1 s)
    assert_eq!(teleports, 2, "respawn and dropout end");
    // never a future sample: before the first sample nothing is available
    assert!(src.sample(-1).xy.is_none());
}

#[test]
fn non_synthetic_sessions_get_no_position_source() {
    let s = telemetry_reference::synthld::default_session();
    let mut sess = (*import(&s.ld, &s.ldx)).clone();
    sess.meta.source.synthetic = false; // as a real recording would be
    assert!(ChannelPositionSource::find(&Arc::new(sess)).is_none());
}
