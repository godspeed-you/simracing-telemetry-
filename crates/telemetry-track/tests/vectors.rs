//! Position-frame golden vectors shared with the TypeScript client
//! (`web/src/lib/track/posframe.test.ts`). Regenerate with
//! `SIMTEL_UPDATE_VECTORS=1 cargo test -p telemetry-track --test vectors`.

use telemetry_track::position::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn v(id: u8) -> VehiclePosition {
    VehiclePosition {
        id,
        xy: Some([12.5 + f32::from(id), -3.25]),
        heading: Some(1.5),
        progress: None,
        race_pos: Some(id + 1),
        in_pit: Some(false),
        age_ms: 50,
        stale: false,
        discontinuity: false,
        quality: PosQuality::Synthetic,
    }
}

#[test]
fn position_vectors_roundtrip_and_match_committed_file() {
    let mut missing = v(1);
    missing.xy = None;
    missing.heading = None;
    missing.race_pos = None;
    missing.in_pit = None;
    missing.stale = true;
    missing.discontinuity = true;
    missing.quality = PosQuality::Unavailable;
    let mut pit = v(2);
    pit.in_pit = Some(true);
    pit.progress = Some(0.25);
    let frame = PositionFrame {
        epoch: 9,
        geometry_tag: 0x0abc_def0,
        seq: 1234,
        t_ns: 98_765_432_100,
        reset: true,
        own: Some(0),
        vehicles: vec![v(0), missing, pit],
    };
    let mut good = Vec::new();
    encode(&frame, &mut good);
    assert_eq!(decode(&good).unwrap(), frame);
    let mut empty = Vec::new();
    encode(
        &PositionFrame {
            epoch: 1,
            geometry_tag: 0,
            seq: 1,
            t_ns: 0,
            reset: false,
            own: None,
            vehicles: vec![],
        },
        &mut empty,
    );
    let mut invalid = Vec::new();
    let mut add = |name: &str, b: Vec<u8>, err: DecodeError| {
        assert_eq!(decode(&b), Err(err), "{name}");
        invalid
            .push(serde_json::json!({"name": name, "hex": hex(&b), "error": format!("{err:?}")}));
    };
    let mut b = good.clone();
    b[0] = 1;
    add("bad_version", b, DecodeError::Version);
    add("short", good[..30].to_vec(), DecodeError::Short);
    let mut b = good.clone();
    b[4] = b[4].wrapping_add(1);
    add("length_mismatch", b, DecodeError::Length);
    let mut b = good.clone();
    b[2] = 2;
    add("unknown_flag", b, DecodeError::Flags);
    let mut b = good.clone();
    b[33] = 3;
    add("own_out_of_range", b, DecodeError::Own);
    let mut b = good.clone();
    b[36 + 3] = 7;
    add("bad_quality", b, DecodeError::Quality);
    let mut b = good.clone();
    b[36 + 12..36 + 16].copy_from_slice(&f32::INFINITY.to_le_bytes());
    add("non_finite_heading", b, DecodeError::Invalid);
    let vec_json = |f: &PositionFrame| {
        serde_json::json!({
            "epoch": f.epoch, "geometry_tag": f.geometry_tag, "seq": f.seq, "t_ns": f.t_ns,
            "reset": f.reset, "own": f.own,
            "vehicles": f.vehicles.iter().map(|v| serde_json::json!({
                "id": v.id, "xy": v.xy, "heading": v.heading, "progress": v.progress,
                "race_pos": v.race_pos, "in_pit": v.in_pit, "age_ms": v.age_ms,
                "stale": v.stale, "discontinuity": v.discontinuity, "quality": v.quality as u8,
            })).collect::<Vec<_>>(),
        })
    };
    let doc = serde_json::json!({
        "format": "simtel-position-vectors-1",
        "valid": [
            {"name": "three_vehicles", "hex": hex(&good), "frame": vec_json(&frame)},
            {"name": "empty", "hex": hex(&empty), "frame": vec_json(&decode(&empty).unwrap())},
        ],
        "invalid": invalid,
    });
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/position-vectors.json");
    let text = serde_json::to_string_pretty(&doc).unwrap() + "\n";
    if std::env::var_os("SIMTEL_UPDATE_VECTORS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let committed = std::fs::read_to_string(&path)
        .expect("committed vectors (SIMTEL_UPDATE_VECTORS=1 to create)");
    // a Windows checkout may convert line endings
    assert_eq!(
        committed.replace("\r\n", "\n"),
        text,
        "vectors changed: regenerate and review"
    );
}
