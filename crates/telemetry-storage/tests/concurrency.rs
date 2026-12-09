//! Store concurrency and recovery (review finding CR-001).
//!
//! Imports are paused deterministically at a [`SyncPoint`] while another
//! store handle (same process, separate SQLite connection and file handles,
//! i.e. the same situation as a second process) opens the store or imports.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use telemetry_core::session::Session;
use telemetry_motec::synth::{SynthProfile, generate};
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_storage::{InsertOutcome, Store, StoreError, StoreOptions, SyncHook, SyncPoint};

const WAIT: Duration = Duration::from_secs(20);

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "st-conc-{tag}-{}-{}",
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
        chunk_samples: 1000,
        min_free_bytes: 0,
        ..StoreOptions::default()
    }
}

/// Distinct synthetic sessions: byte `variant` is written after the NUL
/// terminator of the venue field, which changes the file hash (and thus the
/// session id) without changing any decoded value.
fn session(variant: u8) -> Session {
    let (mut ld, _) = generate(SynthProfile::SMALL);
    ld[0x15E + 63] = variant;
    import_ld(
        InputFile {
            file_name: "s.ld",
            bytes: &ld,
        },
        None,
        &ImportOptions::default(),
    )
    .unwrap()
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Hook that reports reaching `point` and then waits for permission.
fn pause_at(point: SyncPoint) -> (SyncHook, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (reached_tx, reached_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    let hook = SyncHook(Some(Arc::new(move |p| {
        if p == point {
            let _ = reached_tx.send(());
            let _ = go_rx.lock().unwrap().recv_timeout(WAIT);
        }
    })));
    (hook, reached_rx, go_tx)
}

/// Open a second handle while an import is paused at `point`; the active
/// import must survive and the session must be intact afterwards.
fn recovery_during_active_import(point: SyncPoint) {
    let d = TempDir::new("recovery");
    drop(Store::open(&d.0, opts()).unwrap());
    let (hook, reached, go) = pause_at(point);
    let root = d.0.clone();
    let writer = std::thread::spawn(move || {
        let (mut st, _) = Store::open(&root, StoreOptions { hook, ..opts() }).unwrap();
        st.insert_session(&session(1))
    });
    reached
        .recv_timeout(WAIT)
        .expect("writer reached sync point");
    let before_tmp = files(&d.0.join("tmp"));
    let before_sessions = files(&d.0.join("sessions"));

    // A second handle opens the store while the import is in flight.
    let second = Store::open(
        &d.0,
        StoreOptions {
            lock_timeout: Duration::from_millis(200),
            ..opts()
        },
    );
    match &second {
        Ok((_, rep)) => panic!(
            "read-write open succeeded while an import held the write lock at {point:?}: {rep:?}"
        ),
        Err(StoreError::Locked { .. }) => {}
        Err(e) => panic!("unexpected error: {e}"),
    }
    // Readers are not blocked and never see the uncommitted session.
    let reader = Store::open_read_only(&d.0, opts()).unwrap();
    assert!(reader.list().unwrap().is_empty());
    drop(reader);
    assert_eq!(files(&d.0.join("tmp")), before_tmp, "tmp files changed");
    assert_eq!(
        files(&d.0.join("sessions")),
        before_sessions,
        "session files changed"
    );
    drop(second);

    go.send(()).unwrap();
    let out = writer.join().unwrap();
    let id = match out {
        Ok(InsertOutcome::Imported(id)) => id,
        other => panic!("active import failed after concurrent open: {other:?}"),
    };
    let (st, rep) = Store::open(&d.0, opts()).unwrap();
    assert!(rep.is_clean(), "{rep:?}");
    assert!(st.verify(&id).unwrap().ok());
    assert!(st.damaged().unwrap().is_empty());
}

#[test]
fn recovery_does_not_delete_tmp_file_of_active_import() {
    recovery_during_active_import(SyncPoint::TmpWritten);
}

#[test]
fn recovery_does_not_delete_renamed_file_of_uncommitted_import() {
    recovery_during_active_import(SyncPoint::Renamed);
}

#[test]
fn concurrent_duplicate_imports_are_serialized() {
    let d = TempDir::new("dup");
    drop(Store::open(&d.0, opts()).unwrap());
    // Each writer announces reaching TmpWritten and then waits (bounded)
    // for the other one, so without mutual exclusion both are guaranteed
    // to be inside the critical section at the same time.
    let (a_tx, a_rx) = mpsc::channel::<()>();
    let (b_tx, b_rx) = mpsc::channel::<()>();
    let mk = |me: mpsc::Sender<()>, other: mpsc::Receiver<()>| {
        let other = std::sync::Mutex::new(other);
        SyncHook(Some(Arc::new(move |p| {
            if p == SyncPoint::TmpWritten {
                let _ = me.send(());
                let _ = other.lock().unwrap().recv_timeout(Duration::from_secs(2));
            }
        })))
    };
    let hooks = [mk(a_tx, b_rx), mk(b_tx, a_rx)];
    let handles: Vec<_> = hooks
        .into_iter()
        .map(|hook| {
            let root = d.0.clone();
            std::thread::spawn(move || {
                let (mut st, _) = Store::open(&root, StoreOptions { hook, ..opts() }).unwrap();
                st.insert_session(&session(7))
            })
        })
        .collect();
    let mut imported = 0;
    let mut present = 0;
    for h in handles {
        match h.join().unwrap() {
            Ok(InsertOutcome::Imported(_)) => imported += 1,
            Ok(InsertOutcome::AlreadyPresent(_)) => present += 1,
            Err(e) => panic!("duplicate import failed: {e}"),
        }
    }
    assert_eq!((imported, present), (1, 1));
    let (st, rep) = Store::open(&d.0, opts()).unwrap();
    assert!(rep.is_clean(), "{rep:?}");
    let l = st.list().unwrap();
    assert_eq!(l.len(), 1);
    assert!(
        st.verify(&telemetry_core::session::SessionId(l[0].id.clone()))
            .unwrap()
            .ok()
    );
}

#[test]
fn concurrent_distinct_imports_and_opens() {
    let d = TempDir::new("many");
    drop(Store::open(&d.0, opts()).unwrap());
    let n = 6u8;
    let handles: Vec<_> = (0..n)
        .map(|i| {
            let root = d.0.clone();
            std::thread::spawn(move || {
                let (mut st, _) = Store::open(&root, opts()).unwrap();
                let a = st.insert_session(&session(10 + i)).unwrap();
                // Re-open (recovery) while other threads are still importing.
                let (st2, _) = Store::open(&root, opts()).unwrap();
                drop(st2);
                let b = st.insert_session(&session(10 + i)).unwrap();
                (a, b)
            })
        })
        .collect();
    for h in handles {
        let (a, b) = h.join().unwrap();
        assert!(matches!(a, InsertOutcome::Imported(_)));
        assert!(matches!(b, InsertOutcome::AlreadyPresent(_)));
    }
    let (st, rep) = Store::open(&d.0, opts()).unwrap();
    assert!(rep.is_clean(), "{rep:?}");
    let l = st.list().unwrap();
    assert_eq!(l.len(), n as usize);
    for s in l {
        let id = telemetry_core::session::SessionId(s.id);
        assert!(st.verify(&id).unwrap().ok());
        assert_eq!(st.load(&id).unwrap().total_samples(), 23928);
    }
}

#[test]
fn read_only_handles_never_modify_the_store() {
    let d = TempDir::new("ro");
    assert!(matches!(
        Store::open_read_only(&d.0, opts()),
        Err(StoreError::NoStore(_))
    ));
    drop(Store::open(&d.0, opts()).unwrap());
    // Leftovers of a "crashed" import stay untouched by readers.
    fs::write(d.0.join("tmp/x.partial"), b"partial").unwrap();
    fs::write(d.0.join("sessions/s-00000000000000aa.stdata"), b"orphan").unwrap();
    let mut ro = Store::open_read_only(&d.0, opts()).unwrap();
    assert!(ro.is_read_only());
    assert!(matches!(
        ro.insert_session(&session(3)),
        Err(StoreError::ReadOnly)
    ));
    assert!(ro.list().unwrap().is_empty());
    assert_eq!(files(&d.0.join("tmp")), vec!["x.partial".to_string()]);
    assert_eq!(
        files(&d.0.join("sessions")),
        vec!["s-00000000000000aa.stdata".to_string()]
    );
    // A writer (holding the lock) recovers them.
    let (_, rep) = Store::open(&d.0, opts()).unwrap();
    assert_eq!(rep.removed_tmp_files, vec!["x.partial".to_string()]);
    assert_eq!(
        rep.removed_orphan_data_files,
        vec!["s-00000000000000aa.stdata".to_string()]
    );
}

#[test]
fn readers_run_concurrently_with_a_writer() {
    let d = TempDir::new("readers");
    drop(Store::open(&d.0, opts()).unwrap());
    let n = 5u8;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let root = d.0.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut loads = 0u64;
                loop {
                    // Read the flag first so one full pass always follows the
                    // writer's completion.
                    let last = stop.load(std::sync::atomic::Ordering::SeqCst);
                    let ro = Store::open_read_only(&root, opts()).unwrap();
                    for s in ro.list().unwrap() {
                        let id = telemetry_core::session::SessionId(s.id);
                        // Every visible session is complete and intact.
                        assert!(ro.verify(&id).unwrap().ok());
                        assert_eq!(ro.load(&id).unwrap().total_samples(), 23928);
                        loads += 1;
                    }
                    if last {
                        break;
                    }
                }
                loads
            })
        })
        .collect();
    let root = d.0.clone();
    let writer = std::thread::spawn(move || {
        let (mut st, _) = Store::open(&root, opts()).unwrap();
        for i in 0..n {
            assert!(matches!(
                st.insert_session(&session(40 + i)).unwrap(),
                InsertOutcome::Imported(_)
            ));
        }
    });
    writer.join().unwrap();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let loads: u64 = readers.into_iter().map(|r| r.join().unwrap()).sum();
    assert!(
        loads >= 2 * n as u64,
        "each reader saw all sessions at least once"
    );
    let ro = Store::open_read_only(&d.0, opts()).unwrap();
    assert_eq!(ro.list().unwrap().len(), n as usize);
}

/// A long-lived handle (e.g. the SPEC-002 server) must recover from an
/// import that another handle abandoned after renaming its data file.
#[test]
fn long_lived_handle_recovers_abandoned_import() {
    let d = TempDir::new("abandoned");
    let (mut server, _) = Store::open(&d.0, opts()).unwrap();
    {
        let (mut cli, _) = Store::open(
            &d.0,
            StoreOptions {
                fault: Some(telemetry_storage::FaultPoint::AfterRename),
                ..opts()
            },
        )
        .unwrap();
        assert!(cli.insert_session(&session(5)).is_err());
    }
    assert_eq!(files(&d.0.join("sessions")).len(), 1, "orphan left behind");
    // Same session through the long-lived handle: the orphan occupying the
    // final file name is stale (lock held), removed, and the import succeeds
    // (on Windows a rename onto an existing file would otherwise fail).
    let id = match server.insert_session(&session(5)).unwrap() {
        InsertOutcome::Imported(id) => id,
        o => panic!("{o:?}"),
    };
    assert!(server.verify(&id).unwrap().ok());
    assert!(server.damaged().unwrap().is_empty());
    // The clean-up is reported, not silent.
    let rep = server.take_recovery_report();
    assert_eq!(rep.removed_orphan_data_files, vec![format!("{id}.stdata")]);
    assert!(server.take_recovery_report().is_clean());
}

#[test]
fn lock_is_released_when_the_holder_panics() {
    let d = TempDir::new("panic");
    drop(Store::open(&d.0, opts()).unwrap());
    let root = d.0.clone();
    let r = std::thread::spawn(move || {
        let hook = SyncHook(Some(Arc::new(|p| {
            if p == SyncPoint::Renamed {
                panic!("simulated crash while holding the write lock");
            }
        })));
        let (mut st, _) = Store::open(&root, StoreOptions { hook, ..opts() }).unwrap();
        let _ = st.insert_session(&session(6));
    })
    .join();
    assert!(r.is_err(), "writer thread panicked as intended");
    let (mut st, rep) = Store::open(
        &d.0,
        StoreOptions {
            lock_timeout: Duration::from_secs(2),
            ..opts()
        },
    )
    .unwrap();
    assert_eq!(rep.removed_orphan_data_files.len(), 1);
    assert!(matches!(
        st.insert_session(&session(6)).unwrap(),
        InsertOutcome::Imported(_)
    ));
}
