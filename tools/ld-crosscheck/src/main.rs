//! Cross-check telemetry-motec's LD decoding against i3rs-core 0.4.0 and
//! motec-i2 0.2.0 (both MIT). Output is a JSON report on stdout; it contains
//! channel names, rates and numeric agreement only — no file names, header
//! strings or sample values.
//!
//!   ld-crosscheck FILE.ld [FILE.ld ...]
//!
//! Exit code 0 when every channel agrees bit-for-bit with both references,
//! 1 when any channel disagrees, 2 on error.

use std::collections::BTreeMap;

use serde_json::{Value, json};

fn ours(bytes: &[u8]) -> Result<Vec<(String, String, u32, Vec<f64>)>, String> {
    let s = telemetry_motec::import_ld(
        telemetry_motec::InputFile {
            file_name: "input.ld",
            bytes,
        },
        None,
        &telemetry_motec::ImportOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    Ok(s.channels
        .iter()
        .map(|c| {
            let hz = match c.descriptor.cadence {
                telemetry_core::channel::Cadence::Uniform { hz } => hz,
                _ => 0,
            };
            let v = (0..c.len())
                .map(|i| c.value(i).map_or(f64::NAN, |x| x.0))
                .collect();
            (
                c.descriptor.source_name.clone(),
                c.descriptor.source_unit.clone(),
                hz,
                v,
            )
        })
        .collect())
}

fn i3rs(bytes: &[u8]) -> Result<Vec<(String, String, u32, Vec<f64>)>, String> {
    let f = i3rs_core::LdFile::from_bytes(bytes.to_vec())?;
    Ok(f.channels
        .iter()
        .map(|c| {
            (
                c.name.clone(),
                c.unit.clone(),
                u32::from(c.freq),
                f.read_channel_data(c).unwrap_or_default(),
            )
        })
        .collect())
}

fn i2(bytes: &[u8]) -> Result<Vec<(String, String, u32, Vec<f64>)>, String> {
    let mut cur = std::io::Cursor::new(bytes);
    let mut r = motec_i2::LDReader::new(&mut cur);
    let chans = r.read_channels().map_err(|e| format!("{e:?}"))?;
    let mut out = Vec::new();
    for c in &chans {
        let v = r
            .channel_data(c)
            .map_err(|e| format!("{e:?}"))?
            .iter()
            .map(|s| s.decode_f64(c))
            .collect();
        out.push((c.name.clone(), c.unit.clone(), u32::from(c.sample_rate), v));
    }
    Ok(out)
}

#[derive(Default)]
struct Cmp {
    bit_equal: usize,
    max_abs: f64,
    max_rel: f64,
    nan_mismatch: usize,
}

fn compare(a: &[f64], b: &[f64]) -> Cmp {
    let mut c = Cmp::default();
    for (&x, &y) in a.iter().zip(b) {
        if x.to_bits() == y.to_bits() || (x == y) {
            c.bit_equal += 1;
            continue;
        }
        if x.is_nan() || y.is_nan() {
            c.nan_mismatch += 1;
            continue;
        }
        let d = (x - y).abs();
        c.max_abs = c.max_abs.max(d);
        let m = x.abs().max(y.abs());
        if m > 0.0 {
            c.max_rel = c.max_rel.max(d / m);
        }
    }
    c
}

fn check(bytes: &[u8]) -> Result<(Value, bool), String> {
    let o = ours(bytes)?;
    let refs: [(&str, Result<Vec<_>, String>); 2] = [
        ("i3rs-core 0.4.0", i3rs(bytes)),
        ("motec-i2 0.2.0", i2(bytes)),
    ];
    let mut all_ok = true;
    let mut per_ref = BTreeMap::new();
    for (rname, r) in refs {
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                all_ok = false;
                per_ref.insert(rname, json!({ "error": e }));
                continue;
            }
        };
        let mut channels = Vec::new();
        let mut agree = 0;
        let mut samples = 0u64;
        let mut ok = r.len() == o.len();
        for (i, (name, unit, hz, vals)) in o.iter().enumerate() {
            let Some((rn, ru, rhz, rv)) = r.get(i) else {
                ok = false;
                continue;
            };
            let meta_eq = rn == name && ru == unit && rhz == hz;
            let len_eq = rv.len() == vals.len();
            let c = compare(vals, rv);
            let exact = meta_eq && len_eq && c.bit_equal == vals.len();
            samples += vals.len() as u64;
            if exact {
                agree += 1;
            } else {
                ok = false;
                channels.push(json!({
                    "index": i, "name": name,
                    "meta_equal": meta_eq,
                    "len_ours": vals.len(), "len_ref": rv.len(),
                    "bit_equal_samples": c.bit_equal,
                    "max_abs_diff": c.max_abs, "max_rel_diff": c.max_rel,
                    "nan_mismatch": c.nan_mismatch,
                }));
            }
        }
        all_ok &= ok;
        per_ref.insert(
            rname,
            json!({
                "channels_ours": o.len(), "channels_ref": r.len(),
                "channels_bit_identical": agree, "samples_compared": samples,
                "disagreements": channels,
            }),
        );
    }
    Ok((json!({ "references": per_ref }), all_ok))
}

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.is_empty() {
        eprintln!("usage: ld-crosscheck FILE.ld [FILE.ld ...]");
        std::process::exit(2);
    }
    let mut report = Vec::new();
    let mut all_ok = true;
    for f in &files {
        let bytes = match std::fs::read(f) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{f}: {e}");
                std::process::exit(2);
            }
        };
        let sha = telemetry_core::hash::sha256_hex(&bytes);
        match check(&bytes) {
            Ok((v, ok)) => {
                all_ok &= ok;
                report.push(json!({ "sha256": sha, "size": bytes.len(), "all_bit_identical": ok, "result": v }));
            }
            Err(e) => {
                all_ok = false;
                report.push(json!({ "sha256": sha, "size": bytes.len(), "error": e }));
            }
        }
    }
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
