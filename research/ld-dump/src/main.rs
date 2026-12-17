//! Research dumper (SPEC-003A). Not part of the product.
//!
//! `ld-dump <ld-root> <out-dir>` walks `<ld-root>` for `*.ld` files, decodes
//! every channel with `telemetry-motec` (bit-identical to two independent
//! readers on the owner's archive) and writes, per recording,
//! `<out>/<sha256[..16]>/meta.json` plus one little-endian `f32` file per
//! channel. The LDX sidecar (same stem) is parsed with the product LDX
//! parser; all marker attributes are kept verbatim.
//!
//! The output contains private metadata (file names, header dates) and must
//! stay outside Git.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use telemetry_core::hash::sha256_hex;
use telemetry_core::sample::RawValues;
use telemetry_motec::{LdFile, LdLimits, LdxFile, LdxLimits};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ld")) {
            out.push(p);
        }
    }
}

fn identity(m: &telemetry_motec::ld::LdChannelMeta) -> bool {
    m.shift == 0 && m.mul == 1 && m.scale == 1 && m.dec_places == 0
}

fn dump(ld_path: &Path, root: &Path, out_root: &Path) -> Result<Value, String> {
    let data = fs::read(ld_path).map_err(|e| e.to_string())?;
    let sha = sha256_hex(&data);
    let id = &sha[..16];
    let dir = out_root.join(id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ld = LdFile::parse(&data, &LdLimits::default()).map_err(|e| e.to_string())?;
    let mut chans = Vec::new();
    for (i, m) in ld.channels.iter().enumerate() {
        let name = m.name.text.clone();
        let mut entry = json!({
            "index": i, "name": name, "unit": m.unit.text, "rate_hz": m.rate_hz,
            "declared": m.sample_count, "datatype": format!("{:?}", m.datatype),
            "identity_conversion": identity(m),
        });
        match LdFile::decode(&data, m, &LdLimits::default()) {
            Some(d) => {
                entry["available"] = json!(d.available);
                match (&d.raw, identity(m)) {
                    (RawValues::F32(v), true) => {
                        let file = format!("{i:03}.f32");
                        let mut bytes = Vec::with_capacity(v.len() * 4);
                        for x in v {
                            bytes.extend_from_slice(&x.to_le_bytes());
                        }
                        fs::write(dir.join(&file), &bytes).map_err(|e| e.to_string())?;
                        entry["file"] = json!(file);
                    }
                    _ => entry["skipped"] = json!("not f32 with identity conversion"),
                }
            }
            None => entry["skipped"] = json!("unsupported datatype"),
        }
        chans.push(entry);
    }
    let ldx_path = ld_path.with_extension("ldx");
    let ldx = match fs::read(&ldx_path) {
        Ok(b) => match LdxFile::parse(&b, &LdxLimits::default()) {
            Ok(x) => json!({
                "present": true, "sha256": sha256_hex(&b), "bytes": b.len(),
                "root": x.root_attributes, "details": x.details,
                "markers": x.markers.iter().map(|m| json!({
                    "element": m.element, "group": m.group, "attributes": m.attributes,
                })).collect::<Vec<_>>(),
            }),
            Err(e) => json!({"present": true, "error": e.to_string()}),
        },
        Err(_) => json!({"present": false}),
    };
    let rel = ld_path.strip_prefix(root).unwrap_or(ld_path);
    let h = &ld.header;
    let ev = ld.event.as_ref();
    let meta = json!({
        "sha256": sha, "bytes": data.len(),
        "path": rel.to_string_lossy(),
        "folder_layout": rel.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()),
        "folder_car": rel.parent().and_then(|p| p.parent()).and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()),
        "header": {
            "device_type": h.device_type.text, "device_version": h.device_version,
            "device_serial": h.device_serial, "date": h.date.text, "time": h.time.text,
            "driver": h.driver.text, "vehicle_id": h.vehicle_id.text, "venue": h.venue.text,
            "short_comment": h.short_comment.text,
        },
        "event": ev.map(|e| json!({
            "name": e.name.text, "session": e.session.text, "comment": e.comment.text,
            "venue": e.venue.as_ref().map(|v| json!({
                "name": v.name.text,
                "vehicle": v.vehicle.as_ref().map(|x| json!({"id": x.id.text, "weight": x.weight,
                    "type": x.vehicle_type.text, "comment": x.comment.text})),
            })),
        })),
        "warnings": ld.warnings.iter().map(|w| format!("{w:?}")).collect::<Vec<_>>(),
        "channels": chans, "ldx": ldx,
    });
    fs::write(
        dir.join("meta.json"),
        serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(
        json!({"id": id, "sha256": sha, "path": rel.to_string_lossy(), "channels": ld.channels.len()}),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: ld-dump <ld-root> <out-dir>");
        std::process::exit(2);
    }
    let (root, out) = (Path::new(&args[1]), Path::new(&args[2]));
    let mut files = Vec::new();
    walk(root, &mut files);
    let mut index = Vec::new();
    let mut failed = 0;
    for f in &files {
        match dump(f, root, out) {
            Ok(v) => index.push(v),
            Err(e) => {
                failed += 1;
                eprintln!("failed: {}: {e}", f.display());
            }
        }
    }
    fs::write(
        out.join("index.json"),
        serde_json::to_vec_pretty(&index).unwrap(),
    )
    .unwrap();
    println!(
        "{} files, {} dumped, {} failed",
        files.len(),
        index.len(),
        failed
    );
    if failed > 0 {
        std::process::exit(1);
    }
}
