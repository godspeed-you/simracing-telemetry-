use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
use std::fs;
use std::path::{Path, PathBuf};
use telemetry_core::sample::RawValues;
use telemetry_inventory::{
    Category, InventoryLimits, RecordingStatus, extract, inventory, inventory_7z,
};
use telemetry_motec::synth::{SynthProfile, generate};
use telemetry_motec::writer::{WriterChannel, WriterHeader, write_ld};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "simtel-inv-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn empty_ld() -> Vec<u8> {
    // Valid structure, one channel with zero samples (like the tiny real files
    // mentioned in docs/DATA-INPUTS.md, whose contents are unknown).
    write_ld(
        &WriterHeader::synthetic("Car B", "Venue B"),
        &[WriterChannel::from_raw(
            "Synth X",
            "m",
            10,
            &RawValues::I16(vec![]),
        )],
    )
}

fn build_archive(path: &Path) {
    let (ld, ldx) = generate(SynthProfile::SMALL);
    let mut w = ArchiveWriter::create(path).unwrap();
    let mut add = |name: &str, data: &[u8], attrs: Option<u32>| {
        let mut e = ArchiveEntry::new_file(name);
        if let Some(a) = attrs {
            e.has_windows_attributes = true;
            e.windows_attributes = a;
        }
        w.push_archive_entry(e, Some(data)).unwrap();
    };
    add("MoTec/Car A/Track A/s1.ld", &ld, None);
    add("MoTec/Car A/Track A/s1.ldx", &ldx, None);
    add("MoTec/Car B/Venue B/empty.ld", &empty_ld(), None);
    add("MoTec/Car B/Venue B/garbage.ld", b"not an ld file", None);
    add("MoTec/replay.rpy", b"replay", None);
    add("MoTec/nested.7z", b"7z..", None);
    add("../escape.ld", &ld, None);
    add("/abs/x.ld", &ld, None);
    add("C:\\win\\x.ld", &ld, None);
    add("MoTec/link.ld", b"target", Some(0x8000 | (0o120777 << 16)));
    add("MoTec/junction.ld", b"x", Some(0x400));
    w.finish().unwrap();
}

#[test]
fn archive_inventory_reports_and_rejects() {
    let d = TempDir::new("7z");
    let a = d.0.join("test.7z");
    build_archive(&a);
    let r = inventory_7z(&a, &InventoryLimits::default()).unwrap();
    assert_eq!(r.entries_total, 11);
    let rejected: Vec<_> = r.entries.iter().filter(|e| !e.accepted).collect();
    assert_eq!(rejected.len(), 5, "{rejected:#?}");
    for (needle, reason) in [
        ("escape.ld", "traversal"),
        ("abs/x.ld", "absolute"),
        ("win", "drive"),
        ("link.ld", "symbolic link"),
        ("junction.ld", "reparse"),
    ] {
        let e = rejected
            .iter()
            .find(|e| e.path.contains(needle))
            .unwrap_or_else(|| panic!("{needle} not rejected"));
        assert!(e.rejection.as_ref().unwrap().contains(reason), "{e:?}");
    }
    let nested = r
        .entries
        .iter()
        .find(|e| e.category == Category::NestedArchive)
        .unwrap();
    assert!(nested.rejection.as_ref().unwrap().contains("not extracted"));
    assert_eq!(r.category_counts["game_replay"], 1);
    // Three accepted LD files parsed (rejected ones are never read).
    assert_eq!(r.recordings.len(), 3);
    let by = |p: &str| r.recordings.iter().find(|x| x.path.ends_with(p)).unwrap();
    let s1 = by("s1.ld");
    assert!(matches!(s1.status, RecordingStatus::Ok));
    assert_eq!(s1.ldx.as_deref(), Some("MoTec/Car A/Track A/s1.ldx"));
    assert_eq!(s1.ldx_status.as_deref(), Some("parsed"));
    assert_eq!(s1.laps, 3);
    assert_eq!(s1.uncertain_laps, 3);
    assert_eq!(s1.channel_count, 25);
    assert_eq!(s1.unsupported_channels, 1);
    assert!(s1.synthetic);
    assert_eq!(s1.path_hint, vec!["MoTec", "Car A", "Track A"]);
    assert_eq!(s1.sha256.as_ref().unwrap().len(), 64);
    assert!(matches!(by("empty.ld").status, RecordingStatus::Empty(_)));
    assert!(matches!(
        by("garbage.ld").status,
        RecordingStatus::Invalid(_)
    ));
    assert!(r.channel_union.contains_key("Synth Speed"));
    assert_eq!(r.channel_union["Synth X"].recordings, 1);
    assert!(r.input_sha256.is_some());
    // JSON serializable, no absolute path.
    let j = serde_json::to_string(&r).unwrap();
    assert!(!j.contains(&d.0.display().to_string()));
}

#[test]
fn limits_are_enforced() {
    let d = TempDir::new("lim");
    let a = d.0.join("test.7z");
    build_archive(&a);
    let tight = InventoryLimits {
        max_entries: 3,
        ..InventoryLimits::default()
    };
    assert!(inventory_7z(&a, &tight).is_err());
    let small_entries = InventoryLimits {
        max_entry_bytes: 1000,
        ..InventoryLimits::default()
    };
    let r = inventory_7z(&a, &small_entries).unwrap();
    assert!(r.entries.iter().any(|e| {
        e.rejection
            .as_deref()
            .is_some_and(|x| x.contains("larger than"))
    }));
    assert!(r.recordings.iter().all(|x| !x.path.ends_with("s1.ld")));
    let no_parse = InventoryLimits {
        max_parse_bytes: 100,
        ..InventoryLimits::default()
    };
    let r = inventory_7z(&a, &no_parse).unwrap();
    assert!(
        r.recordings
            .iter()
            .filter(|x| x.size > 100)
            .all(|x| matches!(x.status, RecordingStatus::Skipped(_)))
    );
    assert_eq!(r.recordings.iter().filter(|x| x.size > 100).count(), 2);
    let total = InventoryLimits {
        max_total_bytes: 10,
        ..InventoryLimits::default()
    };
    assert!(inventory_7z(&a, &total).is_err());
}

#[test]
fn extraction_is_safe_and_never_overwrites() {
    let d = TempDir::new("ex");
    let a = d.0.join("test.7z");
    build_archive(&a);
    let out = d.0.join("out");
    let files = extract(&a, &out, &[".ld".into()], &InventoryLimits::default()).unwrap();
    let mut paths: Vec<_> = files.iter().map(|f| f.path.clone()).collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            "MoTec/Car A/Track A/s1.ld",
            "MoTec/Car A/Track A/s1.ldx",
            "MoTec/Car B/Venue B/empty.ld",
            "MoTec/Car B/Venue B/garbage.ld",
        ]
    );
    assert!(!d.0.join("escape.ld").exists());
    assert!(!out.join("MoTec/link.ld").exists());
    let (ld, _) = generate(SynthProfile::SMALL);
    let got = fs::read(out.join("MoTec/Car A/Track A/s1.ld")).unwrap();
    assert_eq!(got, ld);
    // Second extraction refuses to overwrite and leaves existing files intact.
    assert!(extract(&a, &out, &[".ld".into()], &InventoryLimits::default()).is_err());
    assert_eq!(fs::read(out.join("MoTec/Car A/Track A/s1.ld")).unwrap(), ld);
    // Directory inventory of the extracted tree matches.
    let r = inventory(&out, &InventoryLimits::default()).unwrap();
    assert_eq!(r.recordings.len(), 3);
    assert_eq!(r.input_kind, "directory");
}

#[cfg(unix)]
#[test]
fn directory_inventory_does_not_follow_symlinks() {
    let d = TempDir::new("dir");
    let root = d.0.join("rec");
    fs::create_dir_all(root.join("car")).unwrap();
    let (ld, ldx) = generate(SynthProfile::SMALL);
    fs::write(root.join("car/a.ld"), &ld).unwrap();
    fs::write(root.join("car/a.ldx"), &ldx).unwrap();
    fs::write(d.0.join("outside.ld"), &ld).unwrap();
    std::os::unix::fs::symlink(d.0.join("outside.ld"), root.join("car/link.ld")).unwrap();
    std::os::unix::fs::symlink(&d.0, root.join("loop")).unwrap();
    let r = inventory(&root, &InventoryLimits::default()).unwrap();
    assert_eq!(r.recordings.len(), 1);
    assert_eq!(r.entries_rejected, 2);
    assert!(
        r.entries.iter().filter(|e| !e.accepted).all(|e| e
            .rejection
            .as_ref()
            .unwrap()
            .contains("symbolic link"))
    );
}
