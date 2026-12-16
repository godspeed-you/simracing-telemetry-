//! R07: catalog v1 -> v2 migration on a real v1 store written by the
//! released v0.0.2 binary (synthetic data), compatibility mode, aborted
//! migration, idempotence, raw-data immutability and the v2 tables.
use std::fs;
use std::path::{Path, PathBuf};
use telemetry_core::hash::sha256_reader;
use telemetry_motec::synth::{SynthProfile, generate};
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_storage::v2::{CacheRead, NewReference, cache_key};
use telemetry_storage::{
    ImportEvidence, InsertOutcome, MigrateFault, MigrateReport, Store, StoreError, StoreOptions,
    migrate,
};

const FIXTURE: &str = "tests/fixtures/v1-store-v0.0.2";
const SID: &str = "s-7a91e36555856997";

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "simtel-mig-{tag}-{}-{}",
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

fn v1_store(tag: &str) -> (TempDir, PathBuf) {
    let t = TempDir::new(tag);
    let root = t.0.join("store");
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::create_dir_all(root.join("tmp")).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    fs::copy(src.join("catalog.sqlite"), root.join("catalog.sqlite")).unwrap();
    for e in fs::read_dir(src.join("sessions")).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), root.join("sessions").join(e.file_name())).unwrap();
    }
    (t, root)
}

fn sha(p: &Path) -> String {
    sha256_reader(fs::File::open(p).unwrap()).unwrap().0
}

fn opts() -> StoreOptions {
    StoreOptions {
        min_free_bytes: 0,
        ..StoreOptions::default()
    }
}

fn timeout() -> std::time::Duration {
    std::time::Duration::from_secs(5)
}

/// v1 table contents (rows) for before/after comparison.
fn v1_rows(root: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open_with_flags(
        root.join("catalog.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut out = Vec::new();
    for (t, cols) in [
        (
            "sessions",
            "id, source_sha256, data_file, data_sha256, data_len, meta_json, status",
        ),
        ("channels", "session_id, idx, channel_id, layout_json"),
        (
            "chunks",
            "session_id, channel_idx, seq, offset, length, first_sample, count, t_first, t_last, sha256",
        ),
        (
            "laps",
            "session_id, idx, start_ns, end_ns, certainty, lap_json",
        ),
    ] {
        let sql = format!("SELECT {cols} FROM {t} ORDER BY 1, 2");
        let mut st = c.prepare(&sql).unwrap();
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                let mut s = String::from(t);
                for i in 0..n {
                    let v: rusqlite::types::Value = r.get(i)?;
                    s.push_str(&format!("|{v:?}"));
                }
                Ok(s)
            })
            .unwrap();
        out.extend(rows.map(|r| r.unwrap()));
    }
    out
}

fn tables(root: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open_with_flags(
        root.join("catalog.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut st = c
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    st.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

#[test]
fn v1_store_is_refused_for_writing_and_readable_in_compatibility_mode() {
    let (_t, root) = v1_store("compat");
    let before = v1_rows(&root);
    let data = sha(&root.join("sessions").join(format!("{SID}.stdata")));
    match Store::open(&root, opts()) {
        Err(StoreError::NeedsMigration { found: 1 }) => {}
        other => panic!("expected NeedsMigration, got {other:?}"),
    }
    let msg = StoreError::NeedsMigration { found: 1 }.to_string();
    assert!(msg.contains("simtel migrate"));
    let ro = Store::open_read_only(&root, opts()).unwrap();
    assert_eq!(ro.layout_version(), 1);
    let list = ro.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, SID);
    let s = ro
        .load(&telemetry_core::session::SessionId(SID.into()))
        .unwrap();
    assert_eq!(s.channels.len(), 25);
    assert!(
        ro.verify(&telemetry_core::session::SessionId(SID.into()))
            .unwrap()
            .ok()
    );
    assert!(matches!(ro.references(), Err(StoreError::NotMigrated)));
    assert!(matches!(ro.selection(), Err(StoreError::NotMigrated)));
    drop(ro);
    assert_eq!(
        v1_rows(&root),
        before,
        "refused open and compatibility reads change nothing"
    );
    assert!(!tables(&root).contains(&"reference".to_string()));
    assert_eq!(
        sha(&root.join("sessions").join(format!("{SID}.stdata"))),
        data
    );
}

#[test]
fn interrupted_migration_leaves_a_v1_store_and_rerun_succeeds() {
    let (_t, root) = v1_store("abort");
    let before = v1_rows(&root);
    let e = migrate(&root, timeout(), None, Some(MigrateFault::BeforeCommit)).unwrap_err();
    assert!(matches!(e, StoreError::Fault(_)));
    assert!(matches!(
        Store::open(&root, opts()),
        Err(StoreError::NeedsMigration { .. })
    ));
    assert!(
        !tables(&root).contains(&"layout_evidence".to_string()),
        "rolled back"
    );
    assert_eq!(v1_rows(&root), before);
    let r = migrate(&root, timeout(), None, None).unwrap();
    assert!(matches!(
        r,
        MigrateReport::Migrated {
            from: 1,
            to: 2,
            sessions: 1,
            layout_evidence_rows: 1,
            ..
        }
    ));
}

#[test]
fn migration_is_transactional_idempotent_and_keeps_raw_data() {
    let (t, root) = v1_store("migrate");
    let before = v1_rows(&root);
    let data = sha(&root.join("sessions").join(format!("{SID}.stdata")));
    let backup_dir = t.0.join("backup");
    let r = migrate(&root, timeout(), Some(&backup_dir), None).unwrap();
    let MigrateReport::Migrated {
        backup: Some(b), ..
    } = &r
    else {
        panic!("{r:?}")
    };
    // the backup is a v1 catalog with the same rows
    let broot = t.0.join("restored");
    fs::create_dir_all(broot.join("sessions")).unwrap();
    fs::copy(b, broot.join("catalog.sqlite")).unwrap();
    assert_eq!(v1_rows(&broot), before);
    assert!(!tables(&broot).contains(&"reference".to_string()));
    // v1 rows and raw data untouched, v2 tables present
    assert_eq!(v1_rows(&root), before);
    assert_eq!(
        sha(&root.join("sessions").join(format!("{SID}.stdata"))),
        data
    );
    for tname in [
        "layout_evidence",
        "fingerprint",
        "block_hash",
        "relation",
        "family_override",
        "override_log",
        "reference",
        "selection",
        "derived_cache",
    ] {
        assert!(tables(&root).contains(&tname.to_string()), "{tname}");
    }
    assert_eq!(
        migrate(&root, timeout(), None, None).unwrap(),
        MigrateReport::AlreadyCurrent { version: 2 }
    );
    let (st, _) = Store::open(&root, opts()).unwrap();
    assert_eq!(st.layout_version(), 2);
    let ev = st.layout_evidence(SID).unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].source, "import-flag");
    assert_eq!(ev[0].layout, "synthetic-loop");
    assert_eq!(ev[0].raw, "Synthetic Loop");
    assert!(
        st.verify(&telemetry_core::session::SessionId(SID.into()))
            .unwrap()
            .ok()
    );
}

#[test]
fn migration_waits_for_the_writer_lock_and_readers_keep_working() {
    let (_t, root) = v1_store("lock");
    let ro = Store::open_read_only(&root, opts()).unwrap();
    // hold the writer lock from "another process"
    let lockf = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("store.lock"))
        .unwrap();
    lockf.lock().unwrap();
    let e = migrate(&root, std::time::Duration::from_millis(200), None, None).unwrap_err();
    assert!(matches!(e, StoreError::Locked { .. }));
    lockf.unlock().unwrap();
    migrate(&root, timeout(), None, None).unwrap();
    // an open compatibility reader still reads sessions after migration
    assert_eq!(ro.list().unwrap().len(), 1);
}

fn small_session(name: &str) -> telemetry_core::session::Session {
    let (ld, ldx) = generate(SynthProfile::SMALL);
    let f = format!("{name}.ld");
    let x = format!("{name}.ldx");
    import_ld(
        InputFile {
            file_name: &f,
            bytes: &ld,
        },
        Some(InputFile {
            file_name: &x,
            bytes: &ldx,
        }),
        &ImportOptions::default(),
    )
    .unwrap()
}

#[test]
fn v2_layout_evidence_overrides_references_selection() {
    let (_t, root) = v1_store("v2ops");
    migrate(&root, timeout(), None, None).unwrap();
    let (mut st, _) = Store::open(&root, opts()).unwrap();
    // re-import of identical bytes from a folder adds folder evidence once
    let s = small_session("synthetic");
    let ev = ImportEvidence {
        car_folder: Some("Synthetic Car".into()),
        layout_folder: Some("Synthetic Loop".into()),
    };
    assert!(matches!(
        st.insert_session_with(&s, &ev).unwrap(),
        InsertOutcome::AlreadyPresent(_)
    ));
    assert!(matches!(
        st.insert_session_with(&s, &ev).unwrap(),
        InsertOutcome::AlreadyPresent(_)
    ));
    let e = st.layout_evidence(SID).unwrap();
    assert_eq!(e.iter().filter(|x| x.source == "import-folder").count(), 1);
    // owner assignment: audited, reversible, slug validated
    assert!(st.assign_layout(SID, Some("Not A Slug"), "owner").is_err());
    st.assign_layout(SID, Some("loop-a"), "owner").unwrap();
    st.assign_layout(SID, Some("loop-b"), "owner").unwrap();
    let owner: Vec<_> = st
        .layout_evidence(SID)
        .unwrap()
        .into_iter()
        .filter(|x| x.source == "owner")
        .collect();
    assert_eq!(owner.len(), 2);
    assert_eq!(owner.iter().filter(|x| x.active).count(), 1);
    st.assign_layout(SID, None, "owner").unwrap();
    assert!(
        st.layout_evidence(SID)
            .unwrap()
            .iter()
            .all(|x| x.source != "owner" || !x.active)
    );
    assert!(matches!(
        st.assign_layout("s-0000000000000000", Some("x"), "owner"),
        Err(StoreError::NotFound(_))
    ));
    // family overrides
    assert!(st.add_override("merge", SID, None, "owner").is_err());
    let id = st
        .add_override("representative", SID, None, "owner")
        .unwrap();
    assert!(st.undo_override(id, "owner").unwrap());
    assert!(!st.undo_override(id, "owner").unwrap());
    let log = st.override_log(100).unwrap();
    let actions: Vec<_> = log.iter().map(|l| l.action.as_str()).collect();
    for a in [
        "layout-assign",
        "layout-unassign",
        "family-representative",
        "family-undo",
    ] {
        assert!(actions.contains(&a), "{a} in {actions:?}");
    }
    // references: versions per (car, layout), idempotent identity
    let nr = |id: &str| NewReference {
        id: id.into(),
        kind: "full".into(),
        car: "Synthetic Car".into(),
        layout: "synthetic-loop".into(),
        label: "test".into(),
        session_id: SID.into(),
        interval_key: "1:0:1".into(),
        t0_ns: 0,
        t1_ns: 1,
        identity_json: "{}".into(),
        created_by: "owner".into(),
    };
    let a = st.insert_reference(&nr("r-aaaaaaaaaaaaaaaa")).unwrap();
    let b = st.insert_reference(&nr("r-bbbbbbbbbbbbbbbb")).unwrap();
    let a2 = st.insert_reference(&nr("r-aaaaaaaaaaaaaaaa")).unwrap();
    assert_eq!((a.version, b.version, a2.version), (1, 2, 1));
    st.set_selection(
        &["r-aaaaaaaaaaaaaaaa".into(), "r-bbbbbbbbbbbbbbbb".into()],
        "owner",
    )
    .unwrap();
    assert!(
        st.set_selection(&vec!["r-aaaaaaaaaaaaaaaa".to_string(); 2], "owner")
            .is_err()
    );
    assert!(
        st.set_selection(
            &(0..5).map(|k| format!("r-{k}")).collect::<Vec<_>>(),
            "owner"
        )
        .is_err()
    );
    // retiring removes it from the selection, never deletes the row
    st.set_reference_status("r-bbbbbbbbbbbbbbbb", "retired", Some("test"), "owner")
        .unwrap();
    let sel: Vec<_> = st
        .selection()
        .unwrap()
        .into_iter()
        .map(|s| s.reference_id)
        .collect();
    assert_eq!(sel, vec!["r-aaaaaaaaaaaaaaaa".to_string()]);
    assert_eq!(
        st.reference("r-bbbbbbbbbbbbbbbb").unwrap().unwrap().status,
        "retired"
    );
    assert!(
        st.set_selection(&["r-bbbbbbbbbbbbbbbb".into()], "owner")
            .is_err()
    );
    // a read-only handle cannot mutate
    let mut ro = Store::open_read_only(&root, opts()).unwrap();
    assert!(matches!(
        ro.assign_layout(SID, Some("x"), "viewer"),
        Err(StoreError::ReadOnly)
    ));
    assert!(matches!(
        ro.set_selection(&[], "viewer"),
        Err(StoreError::ReadOnly)
    ));
    assert_eq!(ro.references().unwrap().len(), 2);
}

#[test]
fn derived_cache_is_checksummed_bounded_and_rebuildable() {
    let (_t, root) = v1_store("cache");
    migrate(&root, timeout(), None, None).unwrap();
    let (mut st, _) = Store::open(&root, opts()).unwrap();
    let raw = sha(&root.join("sessions").join(format!("{SID}.stdata")));
    // incompressible payload (xorshift), 200 kB per entry
    let payload = |k: u8| -> Vec<u8> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15 ^ u64::from(k);
        (0..200_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    };
    let keys: Vec<String> = (0..6u8)
        .map(|k| cache_key(&["facts", "laps-1", &k.to_string()]))
        .collect();
    let limit = 600_000;
    for (k, key) in keys.iter().enumerate() {
        st.cache_put(key, "facts", "laps-1", &payload(k as u8), limit)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let stats = st.cache_stats(limit).unwrap();
    assert!(stats.bytes <= limit, "{stats:?}");
    assert!(stats.entries < 6, "LRU evicted the oldest entries");
    assert_eq!(
        st.cache_get(&keys[0], "facts", "laps-1").unwrap(),
        CacheRead::Miss
    );
    let last = keys.last().unwrap();
    assert_eq!(
        st.cache_get(last, "facts", "laps-1").unwrap(),
        CacheRead::Hit(payload(5))
    );
    // wrong version is not a hit
    assert!(matches!(
        st.cache_get(last, "facts", "laps-2").unwrap(),
        CacheRead::Corrupt(_)
    ));
    // corruption is detected and treated as a miss, then replaced
    let f = root.join("derived").join(format!("{last}.drv"));
    let mut b = fs::read(&f).unwrap();
    let n = b.len();
    b[n / 2] ^= 0xff;
    fs::write(&f, &b).unwrap();
    assert!(matches!(
        st.cache_get(last, "facts", "laps-1").unwrap(),
        CacheRead::Corrupt(_)
    ));
    st.cache_put(last, "facts", "laps-1", &payload(5), limit)
        .unwrap();
    assert_eq!(
        st.cache_get(last, "facts", "laps-1").unwrap(),
        CacheRead::Hit(payload(5))
    );
    // invalid keys never touch the file system outside derived/
    assert!(st.cache_get("../catalog", "facts", "laps-1").is_err());
    // clearing removes cache files only
    st.cache_clear().unwrap();
    assert_eq!(st.cache_stats(limit).unwrap().entries, 0);
    assert_eq!(
        sha(&root.join("sessions").join(format!("{SID}.stdata"))),
        raw
    );
    assert_eq!(st.list().unwrap().len(), 1);
}

#[test]
fn new_store_is_created_at_v2_and_records_import_evidence() {
    let t = TempDir::new("fresh");
    let root = t.0.join("store");
    let (mut st, _) = Store::open(&root, opts()).unwrap();
    assert_eq!(st.layout_version(), 2);
    let mut s = small_session("fresh");
    s.meta.identity.layout = Some(telemetry_core::session::Attributed::new(
        "Flag Layout",
        "user",
    ));
    let ev = ImportEvidence {
        car_folder: Some("Car".into()),
        layout_folder: Some("Folder Layout".into()),
    };
    let id = st.insert_session_with(&s, &ev).unwrap();
    let e = st.layout_evidence(id.id().as_str()).unwrap();
    let got: Vec<_> = e
        .iter()
        .map(|x| (x.source.as_str(), x.layout.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("import-flag", "flag-layout"),
            ("import-folder", "folder-layout")
        ]
    );
}

/// Legacy-executable refusal with the released v0.0.2 binary. Runs only
/// when `SIMTEL_V002_BIN` points at it (evidence run; not in CI).
#[test]
fn released_v002_binary_refuses_a_v2_store() {
    let Ok(bin) = std::env::var("SIMTEL_V002_BIN") else {
        eprintln!("SIMTEL_V002_BIN not set: skipped");
        return;
    };
    let (t, root) = v1_store("legacy");
    migrate(&root, timeout(), None, None).unwrap();
    let before = v1_rows(&root);
    let cat = sha(&root.join("catalog.sqlite"));
    let ld = t.0.join("other.ld");
    let (bytes, _) = generate(SynthProfile::REPRESENTATIVE);
    fs::write(&ld, bytes).unwrap();
    for args in [
        vec![
            "import",
            ld.to_str().unwrap(),
            "--store",
            root.to_str().unwrap(),
        ],
        vec!["list", "--store", root.to_str().unwrap()],
    ] {
        let out = std::process::Command::new(&bin)
            .args(&args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        eprintln!(
            "v0.0.2 {:?}: exit {:?} stderr {}",
            args[0],
            out.status.code(),
            err.trim()
        );
        assert!(!out.status.success());
        assert!(err.contains("catalog version 2"), "{err}");
    }
    assert_eq!(v1_rows(&root), before);
    assert_eq!(
        sha(&root.join("catalog.sqlite")),
        cat,
        "the old writer did not modify the catalog"
    );
}

#[test]
fn load_channels_equals_the_same_channels_of_a_full_load() {
    let (_t, root) = v1_store("chan");
    let ro = Store::open_read_only(&root, opts()).unwrap();
    let id = telemetry_core::session::SessionId(SID.into());
    let full = ro.load(&id).unwrap();
    let (meta, part) = ro.load_channels(&id, &[7, 0, 3, 999]).unwrap();
    assert_eq!(meta, full.meta);
    assert_eq!(part.len(), 3);
    assert_eq!(part[0], full.channels[0]);
    assert_eq!(part[1], full.channels[3]);
    assert_eq!(part[2], full.channels[7]);
}
