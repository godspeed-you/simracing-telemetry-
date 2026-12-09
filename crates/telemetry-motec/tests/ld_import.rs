//! LD/LDX import tests against synthetic fixtures with known values.

use telemetry_core::canonical::{MappingRule, MappingTable};
use telemetry_core::capability::{CanonicalStatus, CapabilityReport};
use telemetry_core::channel::{ChannelStatus, QualityFlag, ScalarType};
use telemetry_core::hash::sha256_hex;
use telemetry_core::sample::{RawValues, SampleValidity};
use telemetry_core::session::{LapCertainty, SourceKind};
use telemetry_motec::ld::{LdFile, LdLimits, LdWarning};
use telemetry_motec::synth::{SynthProfile, XorShift, generate};
use telemetry_motec::writer::{WriterChannel, WriterHeader, write_ld};
use telemetry_motec::{ImportOptions, InputFile, LdError, import_ld};

fn inp<'a>(name: &'a str, b: &'a [u8]) -> InputFile<'a> {
    InputFile {
        file_name: name,
        bytes: b,
    }
}

/// Known fixture: every decoded engineering value is computed by hand.
fn known_fixture() -> Vec<u8> {
    let chans = vec![
        // i16, scale 10, dec 1: value = raw / 10 / 10
        WriterChannel::from_raw(
            "K Int16",
            "km/h",
            10,
            &RawValues::I16(vec![0, 100, -250, 32767]),
        )
        .with_conversion(0, 1, 10, 1),
        // i32 identity
        WriterChannel::from_raw(
            "K Int32",
            "rpm",
            5,
            &RawValues::I32(vec![0, 7000, -1, i32::MAX]),
        ),
        // f32 with NaN / Inf -> invalid
        WriterChannel::from_raw(
            "K Float32",
            "deg",
            4,
            &RawValues::F32(vec![1.5, f32::NAN, f32::INFINITY, -0.0]),
        ),
        // f16: 1.0, -2.0, 65504, NaN
        WriterChannel::from_raw(
            "K Float16",
            "bar",
            2,
            &RawValues::F16(vec![0x3c00, 0xc000, 0x7bff, 0x7e00]),
        ),
        // negative dec places, mul 3, shift 0: raw * 100 * 3
        WriterChannel::from_raw("K NegDec", "m", 1, &RawValues::I16(vec![2]))
            .with_conversion(0, 3, 1, -2),
        // zero scale -> conversion invalid
        WriterChannel::from_raw("K ZeroScale", "m", 1, &RawValues::I16(vec![1, 2]))
            .with_conversion(0, 1, 0, 0),
    ];
    write_ld(&WriterHeader::synthetic("Known Car", "Known Venue"), &chans)
}

#[test]
fn known_fixture_values_are_exact() {
    let b = known_fixture();
    let s = import_ld(inp("known.ld", &b), None, &ImportOptions::default()).unwrap();
    assert_eq!(s.channels.len(), 6);
    let vals = |i: usize| -> Vec<(f64, SampleValidity)> {
        (0..s.channels[i].len())
            .map(|k| s.channels[i].value(k).unwrap())
            .collect()
    };
    let v = vals(0);
    assert_eq!(
        v.iter().map(|x| x.0).collect::<Vec<_>>(),
        vec![0.0, 1.0, -2.5, 327.67]
    );
    assert_eq!(vals(1)[1].0, 7000.0);
    assert_eq!(vals(1)[3].0, f64::from(i32::MAX));
    let f = vals(2);
    assert_eq!(f[0], (1.5, SampleValidity::Valid));
    assert_eq!(f[1].1, SampleValidity::Invalid);
    assert_eq!(f[2].1, SampleValidity::Invalid);
    assert_eq!(f[3].0.to_bits(), (-0.0f64).to_bits());
    let h = vals(3);
    assert_eq!(h[0].0, 1.0);
    assert_eq!(h[1].0, -2.0);
    assert_eq!(h[2].0, 65504.0);
    assert_eq!(h[3].1, SampleValidity::Invalid);
    assert_eq!(vals(4)[0].0, 600.0);
    assert!(vals(5).iter().all(|x| x.1 == SampleValidity::Invalid));
    assert!(
        s.meta.channels[5]
            .quality
            .iter()
            .any(|q| matches!(q, QualityFlag::ConversionInvalid { .. }))
    );
    // SI conversion: km/h -> m/s ; deg -> rad ; bar -> Pa.
    let (si, _) = s.channels[0].si_value(1).unwrap();
    assert!((si - 1.0 / 3.6).abs() < 1e-12);
    let (si, _) = s.channels[3].si_value(0).unwrap();
    assert_eq!(si, 100_000.0);
    // Timestamps: 4 Hz -> 250 ms steps.
    assert_eq!(s.channels[2].timestamps.at(3), Some(750_000_000));
    // Identity metadata comes from the header with origin.
    assert_eq!(s.meta.identity.car.as_ref().unwrap().value, "Known Car");
    assert_eq!(
        s.meta.identity.car.as_ref().unwrap().origin,
        "ld.header.vehicle_id"
    );
    assert!(
        s.meta.identity.simulator.is_none(),
        "simulator never inferred"
    );
    assert!(s.meta.identity.driver.is_none());
    assert!(s.meta.source.synthetic);
}

#[test]
fn synthetic_fixture_hash_is_pinned() {
    // Pinned so that any change to the writer or generator is visible.
    // Recorded in docs/evidence/FIXTURES.md.
    let (ld, ldx) = generate(SynthProfile::SMALL);
    let got = (sha256_hex(&ld), sha256_hex(&ldx), ld.len(), ldx.len());
    let expected = include_str!("fixtures/small.sha256").trim().to_string();
    let line = format!("{} {} {} {}", got.0, got.1, got.2, got.3);
    if expected != line {
        panic!("synthetic fixture changed:\n expected {expected}\n got      {line}");
    }
}

#[test]
fn synthetic_fixture_import() {
    let (ld, ldx) = generate(SynthProfile::SMALL);
    let s = import_ld(
        inp("small.ld", &ld),
        Some(inp("small.ldx", &ldx)),
        &ImportOptions::default(),
    )
    .unwrap();
    let m = &s.meta;
    assert_eq!(m.source.kind, SourceKind::Synthetic);
    assert_eq!(m.channels.len(), 25);
    let by = |n: &str| m.channels.iter().find(|c| c.source_name == n).unwrap();
    assert!(by("Synth Gear").unit.is_none());
    assert!(by("Synth Gear").quality.contains(&QualityFlag::UnitUnknown));
    assert!(
        by("Synth Ambiguous Conv")
            .quality
            .iter()
            .any(|q| matches!(q, QualityFlag::ConversionAmbiguous { .. }))
    );
    assert!(
        by("Synth Beacon")
            .quality
            .iter()
            .any(|q| matches!(q, QualityFlag::DatatypeAmbiguous { .. }))
    );
    assert!(matches!(
        by("Synth Unsupported F64").status,
        ChannelStatus::Unsupported { .. }
    ));
    assert!(
        by("Synth G Lat")
            .quality
            .iter()
            .any(|q| matches!(q, QualityFlag::UnitCaveat { .. }))
    );
    assert_eq!(by("Synth Fast 333Hz").sample_count, 12 * 333);
    assert_eq!(by("Synth Brake").scalar_type, Some(ScalarType::F16));
    // Native rates preserved.
    assert_eq!(by("Synth Susp FL").nominal_hz(), Some(200));
    assert_eq!(by("Synth Tyre Temp RR").nominal_hz(), Some(10));
    // Duration = last sample of the longest channel.
    assert_eq!(m.duration_ns, 11_996_996_996);
    // Laps from LDX: markers at 5 s and 10 s -> 3 segments, all uncertain.
    assert_eq!(m.laps.len(), 3);
    assert_eq!(
        (m.laps[1].start_ns, m.laps[1].end_ns),
        (5_000_000_000, 10_000_000_000)
    );
    assert!(
        m.laps
            .iter()
            .all(|l| matches!(l.certainty, LapCertainty::Uncertain { .. }))
    );
    assert_eq!(m.source_metadata["ldx.details.Total Laps"], "2");
    assert_eq!(m.source.files.len(), 2);
    assert_eq!(m.source.files[1].status, "parsed");
    // No canonical mapping without rules: every canonical channel missing.
    let cap = CapabilityReport::from_channels(&m.channels);
    assert_eq!(cap.canonical_available(), 0);
    assert_eq!(cap.source_channels_unsupported.len(), 1);
    assert_eq!(cap.rates["100"], 7);
}

#[test]
fn mapping_rules_apply_with_unit_check() {
    let (ld, _) = generate(SynthProfile::SMALL);
    let rule = |id: &str, name: &str, unit: &str, can: &str| MappingRule {
        id: id.into(),
        source_name: name.into(),
        source_unit: unit.into(),
        canonical_id: can.into(),
        verified: false,
        note: String::new(),
    };
    let opts = ImportOptions {
        mapping: MappingTable {
            version: "test-1".into(),
            rules: vec![
                rule("speed", "Synth Speed", "km/h", "vehicle.speed"),
                rule("rpm-wrong", "Synth RPM", "rpm", "vehicle.speed"),
                rule("steer", "Synth Steer", "deg", "input.steering"),
                rule("glat", "Synth G Lat", "G", "accel.lateral"),
            ],
        },
        ..ImportOptions::default()
    };
    opts.mapping.validate().unwrap();
    let s = import_ld(inp("x.ld", &ld), None, &opts).unwrap();
    let cap = CapabilityReport::from_channels(&s.meta.channels);
    assert!(matches!(
        cap.canonical["vehicle.speed"],
        CanonicalStatus::Available {
            verified: false,
            hz: Some(100),
            ..
        }
    ));
    assert!(matches!(
        cap.canonical["input.steering"],
        CanonicalStatus::Available { .. }
    ));
    // G has a unit caveat -> ambiguous, not silently available.
    assert!(matches!(
        cap.canonical["accel.lateral"],
        CanonicalStatus::Ambiguous { .. }
    ));
    assert_eq!(cap.canonical["engine.rpm"], CanonicalStatus::Missing);
    assert!(s.meta.notes.iter().any(|n| n.contains("rpm-wrong")));
    let speed = s
        .meta
        .channels
        .iter()
        .find(|c| c.source_name == "Synth Speed")
        .unwrap();
    assert!(
        speed
            .quality
            .iter()
            .any(|q| matches!(q, QualityFlag::MappingUnverified { .. }))
    );
}

#[test]
fn truncated_file_flags_and_keeps_complete_samples() {
    let (ld, _) = generate(SynthProfile::SMALL);
    let cut = &ld[..ld.len() - 1001];
    let s = import_ld(inp("cut.ld", cut), None, &ImportOptions::default()).unwrap();
    let last = s
        .meta
        .channels
        .iter()
        .rev()
        .find(|c| c.is_available())
        .unwrap();
    let t = last
        .quality
        .iter()
        .find_map(|q| match q {
            QualityFlag::Truncated {
                declared,
                available,
            } => Some((*declared, *available)),
            _ => None,
        })
        .expect("truncation flagged");
    assert!(t.1 < t.0);
    assert_eq!(last.sample_count, t.1);
}

#[test]
fn ldx_problems_do_not_fail_import() {
    let (ld, _) = generate(SynthProfile::SMALL);
    let s = import_ld(
        inp("a.ld", &ld),
        Some(inp("a.ldx", b"<LDXFile><broken></LDXFile>")),
        &ImportOptions::default(),
    )
    .unwrap();
    assert!(s.meta.laps.is_empty());
    assert!(s.meta.source.files[1].status.starts_with("rejected"));
}

#[test]
fn malformed_structures_are_handled() {
    let l = LdLimits::default();
    let (mut ld, _) = generate(SynthProfile::SMALL);
    let meta = u32::from_le_bytes(ld[8..12].try_into().unwrap()) as usize;
    // Point channel 1's `next` back at channel 0 -> cycle.
    let second = meta + 124;
    ld[second + 4..second + 8].copy_from_slice(&(meta as u32).to_le_bytes());
    let f = LdFile::parse(&ld, &l).unwrap();
    assert_eq!(f.channels.len(), 2);
    assert!(
        f.warnings
            .iter()
            .any(|w| matches!(w, LdWarning::ChannelListCycle { .. }))
    );
    assert!(
        f.warnings
            .iter()
            .any(|w| matches!(w, LdWarning::ChannelCountMismatch { .. }))
    );
    // next pointer out of bounds.
    let len = ld.len() as u32;
    ld[second + 4..second + 8].copy_from_slice(&(len - 10).to_le_bytes());
    let f = LdFile::parse(&ld, &l).unwrap();
    assert!(
        f.warnings
            .iter()
            .any(|w| matches!(w, LdWarning::ChannelRecordOutOfBounds { .. }))
    );
    // first pointer out of bounds -> fatal.
    ld[8..12].copy_from_slice(&(len + 5).to_le_bytes());
    assert!(matches!(
        LdFile::parse(&ld, &l),
        Err(LdError::ChannelListOutOfBounds { .. })
    ));
    // channel limit
    let (ld, _) = generate(SynthProfile::SMALL);
    let tight = LdLimits {
        max_channels: 3,
        ..l
    };
    assert_eq!(
        LdFile::parse(&ld, &tight),
        Err(LdError::TooManyChannels { max: 3 })
    );
}

#[test]
fn mutation_sweep_never_panics() {
    // Deterministic corruption of a valid file: random byte flips in the
    // metadata area and truncations. The parser must return Ok or Err,
    // never panic, and never return more samples than the file can hold.
    let (ld, ldx) = generate(SynthProfile::SMALL);
    let meta_end = 0x6E2 + 1154 + 1100 + 260 + 25 * 124;
    let mut rng = XorShift::new(42);
    let opts = ImportOptions::default();
    for iter in 0..1500 {
        let mut b = ld.clone();
        let flips = 1 + (rng.next_u64() % 8) as usize;
        for _ in 0..flips {
            let pos = (rng.next_u64() as usize) % meta_end;
            b[pos] = rng.next_u64() as u8;
        }
        if iter % 3 == 0 {
            let cut = (rng.next_u64() as usize) % b.len();
            b.truncate(cut);
        }
        if let Ok(s) = import_ld(inp("m.ld", &b), Some(inp("m.ldx", &ldx)), &opts) {
            for c in &s.channels {
                assert!(c.len() * c.raw.scalar_type().width() <= b.len());
                for k in 0..c.len().min(4) {
                    let _ = c.value(k);
                }
            }
        }
    }
    // Every truncation length of the header region.
    for n in 0..=0x700 {
        let _ = import_ld(inp("t.ld", &ld[..n]), None, &opts);
    }
}

/// Header-only exports (seen in the owner's archive) import as empty
/// sessions with an explicit note instead of failing or inventing data.
#[test]
fn header_only_recording_is_reported_empty() {
    let chans = vec![
        WriterChannel::from_raw("E Speed", "m/s", 60, &RawValues::F32(vec![])),
        WriterChannel::from_raw("E Gear", "no", 20, &RawValues::F32(vec![])),
    ];
    let ld = write_ld(&WriterHeader::synthetic("Empty Car", "Empty Venue"), &chans);
    let s = import_ld(inp("empty.ld", &ld), None, &ImportOptions::default()).unwrap();
    assert_eq!(s.total_samples(), 0);
    assert_eq!(s.meta.duration_ns, 0);
    assert_eq!(s.channels.len(), 2);
    assert!(s.meta.notes.iter().any(|n| n.contains("no samples")));
}
