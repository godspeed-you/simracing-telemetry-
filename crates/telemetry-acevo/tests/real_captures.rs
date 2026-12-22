//! Private real-capture regression (SPEC-005A A-N02/A-N03). Runs only when
//! `SIMTEL_ACEVO_CAPTURES` names a directory with the owner's raw captures
//! (`*.straw`); otherwise it reports a skip. Nothing about the captures is
//! in this file: no names, hashes, values or paths. It prints aggregate
//! numbers only.
//!
//! `SIMTEL_ACEVO_CAPTURES=<private dir> cargo test -p telemetry-acevo --test real_captures -- --nocapture`

use std::io::BufReader;
use telemetry_acevo::decode::{Compat, DecodeOptions};
use telemetry_acevo::import::{FileInfo, ImportLimits, decode_recording};
use telemetry_acevo::raw::RawReader;
use telemetry_core::sample::SampleValidity;
use telemetry_core::session::Session;

fn decode(path: &std::path::Path) -> (Vec<Session>, telemetry_acevo::import::RawReport) {
    let f = std::fs::File::open(path).expect("open capture");
    let mut rd = RawReader::new(BufReader::with_capacity(1 << 20, f)).expect("raw header");
    let info = FileInfo {
        file_name: "capture.straw".into(),
        sha256: "0".repeat(64),
        size: 0,
    };
    decode_recording(
        &mut rd,
        &info,
        DecodeOptions::default(),
        &ImportLimits::default(),
        true,
    )
    .expect("decode")
}

/// `(min, max, valid, total)` of a channel.
fn range(s: &Session, id: &str) -> (f64, f64, usize, usize) {
    let c = s
        .channels
        .iter()
        .find(|c| c.descriptor.id == id)
        .unwrap_or_else(|| panic!("channel {id} missing"));
    let (mut lo, mut hi, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0);
    for i in 0..c.len() {
        if let Some((v, SampleValidity::Valid)) = c.value(i) {
            lo = lo.min(v);
            hi = hi.max(v);
            n += 1;
        }
    }
    (lo, hi, n, c.len())
}

/// Every sample of every channel as bits: channel, time, value, validity.
fn bits(sessions: &[Session]) -> Vec<(usize, i64, u64, u8)> {
    let mut v = Vec::new();
    for s in sessions {
        for (c, ch) in s.channels.iter().enumerate() {
            for i in 0..ch.len() {
                let (x, q) = ch.value(i).expect("sample");
                v.push((c, ch.timestamps.at(i).expect("time"), x.to_bits(), q as u8));
            }
        }
    }
    v
}

#[test]
fn real_captures_verify_and_decode_within_the_ledger() {
    let Ok(dir) = std::env::var("SIMTEL_ACEVO_CAPTURES") else {
        eprintln!("SIMTEL_ACEVO_CAPTURES not set: skipped (private data)");
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("capture directory")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "straw"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no captures in the directory");
    for (k, path) in files.iter().enumerate() {
        let (sessions, rep) = decode(path);
        // A-N02: every frame verifies, the recording is complete and ordered
        assert!(rep.issue.is_none(), "capture {k}: {:?}", rep.issue);
        assert!(rep.complete && rep.monotonic, "capture {k}");
        assert_eq!(rep.lost_observations, 0);
        assert_eq!(rep.regions.len(), 3);
        for r in &rep.regions {
            assert_eq!(r.unavailable + r.inconsistent, 0, "capture {k} {}", r.id);
            assert!(r.snapshots > 0);
        }
        // the producer's cadence, measured, never assumed
        let phys = rep.regions[0].counter_hz.expect("physics counter rate");
        let gfx = rep.regions[1].counter_hz.expect("graphics counter rate");
        assert!(
            (330.0..337.0).contains(&phys),
            "capture {k}: physics {phys}"
        );
        assert!((55.0..62.0).contains(&gfx), "capture {k}: graphics {gfx}");
        // compatibility: the validated interface and build
        assert!(
            matches!(&rep.compat, Some(Compat::Supported { interface, .. }) if interface == "1.0"),
            "capture {k}: {:?}",
            rep.compat
        );
        let st = rep.decode_stats.as_ref().expect("decode stats");
        assert_eq!(st.producer_resets, 0);
        assert!(
            st.skipped_updates > 0,
            "polling below the producer rate is never lossless"
        );
        // A-N03: one session, plausible ranges of the cross-checked channels
        assert_eq!(sessions.len(), 1, "capture {k}");
        let s = &sessions[0];
        assert!(s.meta.identity.driver.is_none() && s.meta.identity.comment.is_none());
        assert!(!s.meta.source.synthetic);
        let (lo, hi, n, total) = range(s, "acevo.speed");
        assert!(
            lo >= 0.0 && hi < 400.0 && n == total,
            "capture {k}: speed {lo}..{hi}"
        );
        let (lo, hi, ..) = range(s, "acevo.rpm");
        assert!(lo >= 0.0 && hi < 12_000.0, "capture {k}: rpm {lo}..{hi}");
        let (lo, hi, ..) = range(s, "acevo.gear");
        assert!(lo >= -1.0 && hi <= 8.0, "capture {k}: gear {lo}..{hi}");
        for id in ["acevo.throttle", "acevo.brake"] {
            let (lo, hi, ..) = range(s, id);
            assert!(lo >= 0.0 && hi <= 1.0, "capture {k}: {id} {lo}..{hi}");
        }
        for id in ["acevo.tc_active", "acevo.abs_active"] {
            let (lo, hi, ..) = range(s, id);
            assert!(
                lo == 0.0 && (hi == 0.0 || hi == 1.0),
                "capture {k}: {id} {lo}..{hi}"
            );
        }
        // the respawn transients of the brake bias never reach the output
        let (lo, hi, n, _) = range(s, "acevo.brake_bias");
        assert!(
            n > 0 && (hi - lo).abs() < 1e-6,
            "capture {k}: brake bias {lo}..{hi}"
        );
        for w in ["fl", "fr", "rl", "rr"] {
            let (lo, hi, ..) = range(s, &format!("acevo.tyre_pressure_{w}"));
            assert!(
                lo > 15.0 && hi < 40.0,
                "capture {k}: pressure {w} {lo}..{hi}"
            );
        }
        // deterministic: a second decode gives identical sessions
        let (again, rep2) = decode(path);
        // (bitwise: invalid samples are NaN, which never equals itself)
        assert!(
            bits(&sessions) == bits(&again),
            "capture {k}: decoding is not deterministic"
        );
        assert_eq!(rep.decode_stats, rep2.decode_stats);
        eprintln!(
            "capture {k}: v{} {} frames, {:.0} s, {} overruns, physics {:.1}/s, graphics {:.1}/s, {} samples, {} invalid, {} not decoded (counter stopped), {} zero-filled, {} stale period(s)",
            rep.format_version,
            rep.frames,
            rep.span_s,
            rep.overruns,
            phys,
            gfx,
            st.samples,
            st.invalid_samples,
            st.same_counter_changed,
            st.zero_filled,
            st.stale_periods
        );
    }
}
