use std::fs;
use std::path::PathBuf;
use telemetry_core::channel::ChannelStatus;
use telemetry_core::sample::{RawValues, SampleValidity, Timestamps, Validity};
use telemetry_core::session::{Attributed, Session};
use telemetry_motec::synth::{SynthProfile, generate};
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_storage::{FaultPoint, InsertOutcome, Store, StoreError, StoreOptions};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "simtel-storage-{tag}-{}-{}",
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

fn opts() -> StoreOptions {
    StoreOptions {
        chunk_samples: 1000, // force several chunks per channel
        min_free_bytes: 0,
        ..StoreOptions::default()
    }
}

fn session() -> Session {
    let (ld, ldx) = generate(SynthProfile::SMALL);
    let mut s = import_ld(
        InputFile {
            file_name: "small.ld",
            bytes: &ld,
        },
        Some(InputFile {
            file_name: "small.ldx",
            bytes: &ldx,
        }),
        &ImportOptions::default(),
    )
    .unwrap();
    s.meta.identity.driver = Some(Attributed::new("Private Person", "test"));
    // Special float payloads must survive bit-for-bit.
    let f = s
        .channels
        .iter_mut()
        .find(|c| matches!(&c.raw, RawValues::F32(v) if v.len() >= 4))
        .expect("synthetic fixture has an f32 channel");
    if let RawValues::F32(v) = &mut f.raw {
        v[0] = -0.0;
        v[1] = f32::from_bits(0x7fc0_1234); // NaN with payload
        v[2] = f32::INFINITY;
        v[3] = f32::from_bits(1); // smallest subnormal
    }
    // One channel with explicit timestamps and per-sample validity to cover
    // the irregular/live representation as well.
    let c = &mut s.channels[0];
    let n = c.len();
    c.timestamps = Timestamps::Explicit((0..n as i64).map(|i| i * 10_000_000 + (i % 3)).collect());
    c.validity = Validity::PerSample(
        (0..n)
            .map(|i| match i % 7 {
                0 => SampleValidity::Stale,
                1 => SampleValidity::Invalid,
                _ => SampleValidity::Valid,
            })
            .collect(),
    );
    s
}

fn assert_same(a: &Session, b: &Session) {
    assert_eq!(a.meta, b.meta);
    assert_eq!(a.channels.len(), b.channels.len());
    for (x, y) in a.channels.iter().zip(&b.channels) {
        assert!(x.raw.bit_eq(&y.raw), "raw mismatch in {}", x.descriptor.id);
        assert_eq!(x.timestamps, y.timestamps);
        assert_eq!(x.validity, y.validity);
        assert_eq!(x.descriptor, y.descriptor);
        for i in 0..x.len() {
            let (va, sa) = x.value(i).unwrap();
            let (vb, sb) = y.value(i).unwrap();
            assert_eq!(va.to_bits(), vb.to_bits());
            assert_eq!(sa, sb);
        }
    }
}

#[test]
fn roundtrip_is_lossless() {
    let d = TempDir::new("rt");
    let s = session();
    let (mut st, rep) = Store::open(&d.0, opts()).unwrap();
    assert!(rep.is_clean());
    let out = st.insert_session(&s).unwrap();
    assert_eq!(out, InsertOutcome::Imported(s.meta.id.clone()));
    let back = st.load(&s.meta.id).unwrap();
    assert_same(&s, &back);
    let unsupported = back
        .meta
        .channels
        .iter()
        .find(|c| matches!(c.status, ChannelStatus::Unsupported { .. }))
        .unwrap();
    assert_eq!(unsupported.sample_count, 0);
    assert!(st.verify(&s.meta.id).unwrap().ok());
    assert_eq!(st.integrity_check().unwrap(), "ok");
    // Reopen: still identical.
    drop(st);
    let (st, rep) = Store::open(&d.0, opts()).unwrap();
    assert!(rep.is_clean());
    assert_same(&s, &st.load(&s.meta.id).unwrap());
    let l = st.list().unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].laps, 3);
    assert_eq!(l[0].uncertain_laps, 3);
    assert!(l[0].synthetic);
}

#[test]
fn duplicate_import_is_idempotent() {
    let d = TempDir::new("dup");
    let s = session();
    let (mut st, _) = Store::open(&d.0, opts()).unwrap();
    let a = st.insert_session(&s).unwrap();
    let b = st.insert_session(&s).unwrap();
    assert_eq!(a, InsertOutcome::Imported(s.meta.id.clone()));
    assert_eq!(b, InsertOutcome::AlreadyPresent(s.meta.id.clone()));
    assert_eq!(st.list().unwrap().len(), 1);
    let files = fs::read_dir(d.0.join("sessions")).unwrap().count();
    assert_eq!(files, 1);
}

#[test]
fn interrupted_writes_leave_no_partial_session() {
    for fault in [
        FaultPoint::DuringDataWrite,
        FaultPoint::AfterRename,
        FaultPoint::BeforeCommit,
    ] {
        let d = TempDir::new("fault");
        let s = session();
        {
            let (mut st, _) = Store::open(
                &d.0,
                StoreOptions {
                    fault: Some(fault),
                    ..opts()
                },
            )
            .unwrap();
            let e = st.insert_session(&s).unwrap_err();
            assert!(matches!(e, StoreError::Fault(_)), "{fault:?}: {e}");
            assert!(st.list().unwrap().is_empty(), "{fault:?}");
        }
        // "Restart": reconcile removes leftovers.
        let (mut st, rep) = Store::open(&d.0, opts()).unwrap();
        match fault {
            // Temp file is removed by the error path itself.
            FaultPoint::DuringDataWrite => assert!(rep.is_clean(), "{rep:?}"),
            _ => assert_eq!(rep.removed_orphan_data_files.len(), 1, "{fault:?} {rep:?}"),
        }
        assert!(st.list().unwrap().is_empty());
        assert_eq!(fs::read_dir(d.0.join("sessions")).unwrap().count(), 0);
        // Re-import succeeds and round-trips.
        assert!(matches!(
            st.insert_session(&s).unwrap(),
            InsertOutcome::Imported(_)
        ));
        assert_same(&s, &st.load(&s.meta.id).unwrap());
    }
}

#[test]
fn stale_tmp_files_are_removed_on_open() {
    let d = TempDir::new("tmp");
    fs::create_dir_all(d.0.join("tmp")).unwrap();
    fs::write(d.0.join("tmp").join("x.partial"), b"junk").unwrap();
    let (_, rep) = Store::open(&d.0, opts()).unwrap();
    assert_eq!(rep.removed_tmp_files, vec!["x.partial".to_string()]);
}

#[test]
fn corruption_is_detected_not_ignored() {
    let d = TempDir::new("corrupt");
    let s = session();
    let (mut st, _) = Store::open(&d.0, opts()).unwrap();
    st.insert_session(&s).unwrap();
    let path = d.0.join("sessions").join(format!("{}.stdata", s.meta.id));
    let mut bytes = fs::read(&path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0x55;
    fs::write(&path, &bytes).unwrap();
    let v = st.verify(&s.meta.id).unwrap();
    assert!(!v.ok());
    assert!(!v.data_file_sha256_ok);
    assert!(matches!(
        st.load(&s.meta.id),
        Err(StoreError::Corrupt { .. })
    ));
    assert!(st.export(&s.meta.id, &d.0.join("exp"), false).is_err());
    // Truncation: detected at open as damaged.
    bytes.truncate(bytes.len() - 100);
    fs::write(&path, &bytes).unwrap();
    drop(st);
    let (st, rep) = Store::open(&d.0, opts()).unwrap();
    assert_eq!(rep.damaged_sessions, vec![s.meta.id.to_string()]);
    assert_eq!(st.damaged().unwrap(), vec![s.meta.id.to_string()]);
    assert!(st.load(&s.meta.id).is_err());
}

#[test]
fn export_redacts_personal_data_by_default() {
    let d = TempDir::new("export");
    let s = session();
    let (mut st, _) = Store::open(&d.0, opts()).unwrap();
    st.insert_session(&s).unwrap();
    let m = st.export(&s.meta.id, &d.0.join("out"), false).unwrap();
    let text = fs::read_to_string(&m).unwrap();
    assert!(!text.contains("Private Person"));
    assert!(text.contains("<redacted>"));
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let sha = v["data_file"]["sha256"].as_str().unwrap();
    let (h, _) =
        telemetry_core::hash::sha256_reader(fs::File::open(d.0.join("out/data.stdata")).unwrap())
            .unwrap();
    assert_eq!(h, sha);
    assert!(v["chunks"].as_array().unwrap().len() > 25);
    let m2 = st.export(&s.meta.id, &d.0.join("out2"), true).unwrap();
    assert!(fs::read_to_string(m2).unwrap().contains("Private Person"));
}

#[test]
fn unknown_session_is_not_found() {
    let d = TempDir::new("nf");
    let (st, _) = Store::open(&d.0, opts()).unwrap();
    let id = telemetry_core::session::SessionId::parse("s-0000000000000000").unwrap();
    assert!(matches!(st.load(&id), Err(StoreError::NotFound(_))));
}
