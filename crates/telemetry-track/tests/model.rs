//! R12 data model: geometry and position serialization, identity,
//! validation, bounds, malformed input, continuity and the synthetic field.

use telemetry_track::geometry::*;
use telemetry_track::position::*;
use telemetry_track::source::{Continuity, SyntheticField};

fn square(closed: bool, kind: ProvenanceKind) -> Geometry {
    Geometry {
        format: GEOMETRY_FORMAT.into(),
        version: 1,
        identity: TrackIdentity {
            simulator: Some("synthetic".into()),
            track: "test-track".into(),
            layout: "test-layout".into(),
            display_name: "Test".into(),
            aliases: vec![],
        },
        coordinate_system: CoordinateSystem {
            id: "test-xy-1".into(),
            unit: "m".into(),
            axes: "x east, y north".into(),
            heading: "rad ccw from +x".into(),
        },
        sections: vec![
            Section {
                id: "racing".into(),
                kind: SectionKind::Racing,
                closed,
                points: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
                points3d: None,
            },
            Section {
                id: "pit".into(),
                kind: SectionKind::Pit,
                closed: false,
                points: vec![[10.0, -10.0], [90.0, -10.0]],
                points3d: Some(vec![[10.0, -10.0, 1.0], [90.0, -10.0, 1.5]]),
            },
        ],
        markers: vec![Marker {
            kind: MarkerKind::StartFinish,
            label: "s/f".into(),
            a: [0.0, -5.0],
            b: [0.0, 5.0],
        }],
        completeness: Completeness::Complete,
        provenance: Provenance {
            kind,
            source: "unit test".into(),
            notes: String::new(),
        },
    }
}

#[test]
fn geometry_roundtrip_identity_and_bounds() {
    let g = square(true, ProvenanceKind::Synthetic);
    g.validate().unwrap();
    let j = g.canonical_json();
    let g2 = Geometry::from_json(&j).unwrap();
    assert_eq!(g, g2);
    assert_eq!(g.content_id(), g2.content_id());
    assert_eq!(g.content_id().len(), 64);
    // any change changes the identity; the version is part of it
    let mut g3 = g.clone();
    g3.version = 2;
    assert_ne!(g.content_id(), g3.content_id());
    let b = g.bounds();
    assert_eq!(b.min, [0.0, -10.0]);
    assert_eq!(b.max, [100.0, 100.0]);
    assert_eq!(g.point_count(), 6);
    // identity: different layouts of one track are different identities
    let mut other = g.clone();
    other.identity.layout = "test-layout-gp".into();
    assert_ne!(other.identity, g.identity);
    assert_ne!(other.content_id(), g.content_id());
}

#[test]
fn malformed_and_invalid_geometry_is_refused() {
    let ok = square(true, ProvenanceKind::Imported);
    let mut cases: Vec<(&str, Geometry)> = Vec::new();
    let mut g = ok.clone();
    g.format = "other".into();
    cases.push(("format", g));
    let mut g = ok.clone();
    g.sections[0].points[1] = [f32::NAN, 0.0];
    cases.push(("nan", g));
    let mut g = ok.clone();
    g.sections[0].points[1] = [2.0e6, 0.0];
    cases.push(("range", g));
    let mut g = ok.clone();
    g.sections[0].points.truncate(2);
    cases.push(("closed with 2 points", g));
    let mut g = ok.clone();
    g.sections[1].id = "racing".into();
    cases.push(("duplicate section id", g));
    let mut g = ok.clone();
    g.sections[1].points3d = Some(vec![[0.0, 0.0, 0.0]]);
    cases.push(("3d mismatch", g));
    let mut g = ok.clone();
    g.coordinate_system.unit = "ft".into();
    cases.push(("unit", g));
    let mut g = ok.clone();
    g.identity.layout = "Bad Layout".into();
    cases.push(("slug", g));
    let mut g = ok.clone();
    g.sections = vec![];
    cases.push(("no sections", g));
    let mut g = ok.clone();
    g.sections = (0..17)
        .map(|k| Section {
            id: format!("s{k}"),
            ..ok.sections[1].clone()
        })
        .collect();
    cases.push(("too many sections", g));
    let mut g = ok.clone();
    g.sections[0].points = vec![[0.0, 0.0]; MAX_POINTS_PER_SECTION + 1];
    cases.push(("too many points", g));
    let mut g = ok.clone();
    g.provenance.kind = ProvenanceKind::Partial;
    cases.push(("partial provenance, complete", g));
    for (what, g) in cases {
        assert!(g.validate().is_err(), "{what}");
    }
    // malformed JSON, unknown fields and oversized input
    assert!(matches!(
        Geometry::from_json(b"{"),
        Err(GeometryError::Malformed(_))
    ));
    let mut v: serde_json::Value = serde_json::from_slice(&ok.canonical_json()).unwrap();
    v["extra"] = serde_json::json!(1);
    assert!(matches!(
        Geometry::from_json(v.to_string().as_bytes()),
        Err(GeometryError::Malformed(_))
    ));
    let big = vec![b' '; MAX_GEOMETRY_BYTES + 1];
    assert_eq!(Geometry::from_json(&big), Err(GeometryError::TooLarge));
}

#[test]
fn open_sections_clamp_closed_sections_wrap() {
    let g = square(true, ProvenanceKind::Synthetic);
    let closed = Polyline::new(&g.sections[0]);
    assert!((closed.length() - 400.0).abs() < 1e-9);
    let (p, h) = closed.at(450.0); // wraps to 50 m
    assert!((p[0] - 50.0).abs() < 1e-9 && p[1].abs() < 1e-9 && h.abs() < 1e-9);
    let (p, _) = closed.at(350.0); // on the closing segment back to the start
    assert!(p[0].abs() < 1e-9 && (p[1] - 50.0).abs() < 1e-9);
    let open = Polyline::new(&square(false, ProvenanceKind::Synthetic).sections[0]);
    assert!((open.length() - 300.0).abs() < 1e-9, "never joined");
    let (p, _) = open.at(1000.0);
    assert_eq!(p, [0.0, 100.0], "clamped at the open end");
}

fn veh(id: u8, x: f32) -> VehiclePosition {
    VehiclePosition {
        id,
        xy: Some([x, -x]),
        heading: Some(0.5),
        progress: None,
        race_pos: Some(id),
        in_pit: Some(id.is_multiple_of(2)),
        age_ms: 40,
        stale: false,
        discontinuity: id == 3,
        quality: PosQuality::Synthetic,
    }
}

#[test]
fn position_frame_roundtrip_with_missing_values_and_60_vehicles() {
    let mut vs: Vec<VehiclePosition> = (0..MAX_VEHICLES as u8)
        .map(|k| veh(k, f32::from(k) * 10.0))
        .collect();
    vs[5].xy = None; // unavailable: never zero coordinates
    vs[5].heading = None;
    vs[5].race_pos = None;
    vs[5].in_pit = None;
    vs[6].stale = true;
    let f = PositionFrame {
        epoch: 7,
        geometry_tag: geometry_tag("deadbeef00"),
        seq: 42,
        t_ns: 123_456_789,
        reset: true,
        own: Some(0),
        vehicles: vs,
    };
    let mut b = Vec::new();
    let n = encode(&f, &mut b);
    assert_eq!(n, MAX_POS_FRAME);
    assert_eq!(n, 1476);
    let d = decode(&b).unwrap();
    assert_eq!(d, f);
    assert_eq!(d.geometry_tag, 0xdead_beef);
    assert_eq!(d.vehicles[5].xy, None);
    assert!(d.vehicles[6].stale && d.vehicles[3].discontinuity);
    // more than 60 vehicles: only 60 are written
    let mut f2 = f.clone();
    f2.vehicles.push(veh(200, 1.0));
    assert_eq!(encode(&f2, &mut b), MAX_POS_FRAME);
}

#[test]
fn position_decoder_rejects_malformed_frames() {
    let f = PositionFrame {
        epoch: 1,
        geometry_tag: 0,
        seq: 1,
        t_ns: 0,
        reset: false,
        own: Some(0),
        vehicles: vec![veh(0, 1.0), veh(1, 2.0)],
    };
    let mut b = Vec::new();
    encode(&f, &mut b);
    let bad = |m: &dyn Fn(&mut Vec<u8>), e: DecodeError| {
        let mut x = b.clone();
        m(&mut x);
        assert_eq!(decode(&x), Err(e));
    };
    bad(&|x| x.truncate(20), DecodeError::Short);
    bad(&|x| x[0] = 1, DecodeError::Version);
    bad(&|x| x[1] = 2, DecodeError::Type);
    bad(&|x| x[2] = 4, DecodeError::Flags);
    bad(&|x| x[4] = 99, DecodeError::Length);
    bad(&|x| x.push(0), DecodeError::Length);
    bad(&|x| x[33] = 5, DecodeError::Own);
    bad(&|x| x[34] = 1, DecodeError::Reserved);
    bad(&|x| x[36 + 3] = 9, DecodeError::Quality);
    bad(
        &|x| x[36 + 4..36 + 8].copy_from_slice(&f32::NAN.to_le_bytes()),
        DecodeError::Invalid,
    );
    bad(&|x| x[32] = 61, DecodeError::TooMany);
}

#[test]
fn continuity_flags_first_samples_gaps_and_teleports() {
    let mut c = Continuity::default();
    let s = 1_000_000_000i64;
    assert!(c.is_discontinuous(0, 0, Some([0.0, 0.0])), "first sample");
    assert!(
        !c.is_discontinuous(0, s / 20, Some([2.5, 0.0])),
        "50 m/s for 50 ms"
    );
    assert!(
        c.is_discontinuous(0, s / 10, Some([400.0, 0.0])),
        "teleport"
    );
    assert!(!c.is_discontinuous(0, s / 10 + s / 20, Some([402.0, 0.0])));
    assert!(
        c.is_discontinuous(0, 3 * s, Some([403.0, 0.0])),
        "gap > 1 s"
    );
    assert!(c.is_discontinuous(0, 3 * s + 1, None), "missing");
    assert!(
        c.is_discontinuous(0, 3 * s + 2, Some([403.0, 0.0])),
        "after missing"
    );
    assert!(
        c.is_discontinuous(0, 2 * s, Some([403.0, 0.0])),
        "time going back"
    );
    c.reset();
    assert!(
        c.is_discontinuous(0, 5 * s, Some([403.0, 0.0])),
        "after reset"
    );
}

#[test]
fn synthetic_field_only_on_synthetic_geometry() {
    assert!(SyntheticField::new(&square(true, ProvenanceKind::Imported), 10).is_none());
    let f = SyntheticField::new(&square(true, ProvenanceKind::Synthetic), 60).unwrap();
    let a = f.sample(10_000_000_000);
    assert_eq!(
        a.len(),
        59,
        "opponents only (the own vehicle comes from its source)"
    );
    assert_eq!(a, f.sample(10_000_000_000), "deterministic");
    let mut pos: Vec<u8> = a.iter().map(|v| v.race_pos.unwrap()).collect();
    pos.sort_unstable();
    assert_eq!(pos, (1..=59).collect::<Vec<u8>>());
    assert!(
        a.iter()
            .all(|v| v.quality == PosQuality::Synthetic && v.xy.is_some())
    );
    // on the square: every opponent lies on its edges
    for v in &a {
        let [x, y] = v.xy.unwrap();
        let on = (x.abs() < 1e-3
            || (x - 100.0).abs() < 1e-3
            || y.abs() < 1e-3
            || (y - 100.0).abs() < 1e-3)
            && (-1e-3..=100.001).contains(&x)
            && (-1e-3..=100.001).contains(&y);
        assert!(on, "{x},{y}");
    }
}
