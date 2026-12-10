//! Protocol v1 golden vectors shared with the TypeScript client
//! (`web/src/lib/protocol/frame.test.ts`). Regenerate with
//! `SIMTEL_UPDATE_VECTORS=1 cargo test -p telemetry-server --test vectors`.

use telemetry_server::protocol::{
    FrameBlock, HubFrame, V_GAP, V_INVALID, V_STALE, V_VALID, WireSample, decode_frame,
    encode_frame,
};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn s(t: i64, v: f64, validity: u8) -> WireSample {
    WireSample {
        t_ns: t,
        value: v,
        validity,
    }
}

fn frames() -> Vec<(&'static str, HubFrame, Vec<bool>, u32)> {
    vec![
        (
            "empty_frame",
            HubFrame {
                epoch: 1,
                rate_hz: 60,
                seq: 1,
                position_ns: 0,
                flush_us: 10,
                oldest_ingest_us: 0,
                blocks: vec![],
            },
            vec![],
            0,
        ),
        (
            "mixed_validity",
            HubFrame {
                epoch: 7,
                rate_hz: 60,
                seq: 42,
                position_ns: 1_234_567_890,
                flush_us: 99_000,
                oldest_ingest_us: 98_500,
                blocks: vec![
                    FrameBlock {
                        channel: 0,
                        decimated: false,
                        represented: 3,
                        samples: vec![
                            s(1_000_000_000, 0.0, V_VALID),
                            s(1_016_666_666, -0.0, V_VALID),
                            s(1_033_333_333, 47.25, V_VALID),
                        ],
                    },
                    FrameBlock {
                        channel: 5,
                        decimated: false,
                        represented: 4,
                        samples: vec![
                            s(1_000_000_000, 1.5e-310, V_VALID),
                            s(1_050_000_000, f64::NAN, V_INVALID),
                            s(1_100_000_000, f64::NAN, V_GAP),
                            s(1_150_000_000, -3.25, V_STALE),
                        ],
                    },
                ],
            },
            vec![true, false, false, false, false, true],
            6,
        ),
        (
            "decimated_30hz",
            HubFrame {
                epoch: u32::MAX,
                rate_hz: 30,
                seq: u64::MAX - 1,
                position_ns: i64::MAX,
                flush_us: u64::MAX,
                oldest_ingest_us: 1,
                blocks: vec![FrameBlock {
                    channel: 2,
                    decimated: true,
                    represented: 1000,
                    samples: vec![s(-5, -1e300, V_VALID), s(0, 1e300, V_VALID)],
                }],
            },
            vec![false, false, true],
            3,
        ),
    ]
}

#[test]
fn golden_vectors() {
    let mut valid = Vec::new();
    for (name, f, subs, nch) in frames() {
        let mut buf = Vec::new();
        encode_frame(&f, &subs, &mut buf);
        let d = decode_frame(&buf, nch).unwrap();
        assert_eq!(d.frame.blocks.len(), f.blocks.len(), "{name}");
        let blocks: Vec<serde_json::Value> = d
            .frame
            .blocks
            .iter()
            .map(|b| {
                serde_json::json!({
                    "channel": b.channel,
                    "decimated": b.decimated,
                    "represented": b.represented,
                    "samples": b.samples.iter().map(|x| serde_json::json!({
                        "t_ns": x.t_ns.to_string(),
                        "value_bits": format!("{:016x}", x.value.to_bits()),
                        "validity": x.validity,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        valid.push(serde_json::json!({
            "name": name,
            "channel_count": nch,
            "hex": hex(&buf),
            "flags": d.flags,
            "epoch": d.frame.epoch,
            "rate_hz": d.frame.rate_hz,
            "seq": d.frame.seq.to_string(),
            "position_ns": d.frame.position_ns.to_string(),
            "flush_us": d.frame.flush_us.to_string(),
            "oldest_ingest_us": d.frame.oldest_ingest_us.to_string(),
            "blocks": blocks,
        }));
    }
    // Malformed variants of "mixed_validity" with the expected rejection.
    let (_, f, subs, nch) = frames().remove(1);
    let mut good = Vec::new();
    encode_frame(&f, &subs, &mut good);
    let set_len = |b: &mut Vec<u8>| {
        let l = b.len() as u32;
        b[4..8].copy_from_slice(&l.to_le_bytes());
    };
    let mut invalid = Vec::new();
    let mut add = |name: &str, b: Vec<u8>, nch: u32, err: &str| {
        let got = decode_frame(&b, nch).unwrap_err();
        let got = format!("{got:?}");
        assert!(got.starts_with(err), "{name}: {got}");
        invalid.push(
            serde_json::json!({"name": name, "hex": hex(&b), "channel_count": nch, "error": err}),
        );
    };
    let mut b = good.clone();
    b[0] = 2;
    add("bad_version", b, nch, "Version");
    let mut b = good.clone();
    b[1] = 9;
    add("bad_type", b, nch, "Type");
    let mut b = good.clone();
    b[4] = b[4].wrapping_add(1);
    add("length_mismatch", b, nch, "Length");
    let mut b = good.clone();
    b.truncate(30);
    add("short", b, nch, "Short");
    add("channel_out_of_schema", good.clone(), 5, "Channel");
    let mut b = good.clone();
    b.push(0);
    set_len(&mut b);
    add("trailing", b, nch, "Trailing");
    let mut b = good.clone();
    b[48 + 12 + 16] = 9;
    add("bad_validity", b, nch, "Validity");
    let mut b = good.clone();
    // second sample of block 0 earlier than the first
    b[48 + 12 + 17..48 + 12 + 25].copy_from_slice(&0i64.to_le_bytes());
    add("time_order", b, nch, "TimeOrder");
    let mut b = good.clone();
    b[48 + 12 + 8..48 + 12 + 16].copy_from_slice(&f64::INFINITY.to_bits().to_le_bytes());
    add("non_finite_valid", b, nch, "NonFinite");
    let mut b = good.clone();
    b[48 + 4] = 0;
    b[48 + 5] = 0;
    add("zero_samples", b, nch, "SampleCount");
    let mut b = good.clone();
    b[48 + 8..48 + 12].copy_from_slice(&1u32.to_le_bytes());
    add("represented_lt_n", b, nch, "Represented");
    let mut b = good.clone();
    b[15] = 1;
    add("too_many_blocks", b, nch, "TooManyBlocks");
    let mut b = good.clone();
    b[2] = 0x80;
    add("reserved_flags", b, nch, "Flags");

    let doc = serde_json::json!({
        "protocol": 1,
        "note": "Generated by crates/telemetry-server/tests/vectors.rs; decoded by Rust and TypeScript tests.",
        "valid": valid,
        "invalid": invalid,
    });
    let text = serde_json::to_string_pretty(&doc).unwrap() + "\n";
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/protocol-v1-vectors.json");
    if std::env::var("SIMTEL_UPDATE_VECTORS").is_ok_and(|v| v == "1") {
        std::fs::write(&path, &text).unwrap();
    }
    let committed = std::fs::read_to_string(&path)
        .expect("vectors file (regenerate with SIMTEL_UPDATE_VECTORS=1)");
    assert_eq!(
        committed.replace("\r\n", "\n"),
        text,
        "golden vectors changed: protocol compatibility break?"
    );
}
