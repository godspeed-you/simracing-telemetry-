//! Local telemetry storage (`ARCHITECTURE.md` § Persistence, ADR-0002).
//!
//! Layout of a store directory:
//!
//! ```text
//! <root>/catalog.sqlite        SQLite (WAL): sessions, channels, chunks, laps
//! <root>/sessions/<id>.stdata  immutable chunk file per session (see `chunk`)
//! <root>/tmp/                  in-progress writes; stale ones removed by recovery
//! <root>/store.lock            writer lock (never deleted; content unused)
//! <root>/derived/<key>.drv     bounded derived cache (catalog v2, see `v2`)
//! ```
//!
//! Catalog version 2 (ADR-0005) adds layout evidence, the relation index,
//! family overrides, references, the shared selection and the derived
//! cache. A v1 store is migrated only by [`v2::migrate`] (`simtel
//! migrate`); [`Store::open`] refuses it with [`StoreError::NeedsMigration`]
//! and [`Store::open_read_only`] opens it in compatibility mode (v2
//! features report [`StoreError::NotMigrated`]).
//!
//! Write protocol: data file written to `tmp/`, fsynced, renamed into
//! `sessions/`, directory fsynced, then all catalog rows are inserted in one
//! transaction. A crash at any point leaves either no trace (tmp files and
//! uncatalogued data files are removed by recovery) or a complete session.
//! Catalogued sessions whose data file is missing or has the wrong size are
//! reported as damaged; nothing is silently dropped or repaired. Imported
//! originals are never touched.
//!
//! # Concurrency
//!
//! * **One writer at a time per store**, across threads and processes. Every
//!   operation that creates, renames or deletes store files or writes the
//!   catalog (schema initialisation, recovery, `insert_session`) holds the
//!   exclusive OS file lock on `store.lock` for its whole duration
//!   (`flock` on Unix, `LockFileEx` on Windows, via `std::fs::File::try_lock`
//!   polled with bounded back-off).
//!   The lock is per operation, not per handle, so a long-running server and
//!   a CLI import can share a store; they are serialized. A writer that cannot
//!   get the lock within [`StoreOptions::lock_timeout`] fails with
//!   [`StoreError::Locked`]. The OS releases the lock if a process dies.
//! * Because recovery only runs under the lock, every tmp file and every
//!   uncatalogued data file it sees belongs to an import that is no longer
//!   running, so deleting it is safe.
//! * **Readers** ([`Store::open_read_only`]) take no lock and never modify
//!   anything. They use a read-only SQLite connection (WAL snapshot
//!   isolation) and only see committed sessions, whose data files always
//!   exist (rename happens before commit; nothing deletes catalogued files).
//! * Duplicate imports are detected under the lock, so two concurrent imports
//!   of the same file yield one `Imported` and one `AlreadyPresent`.
//! * Requires a local file system with working advisory locks (not network
//!   shares).

pub mod chunk;
pub mod v2;

pub use v2::{ImportEvidence, MigrateFault, MigrateReport, layout_slug, migrate};

use chunk::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use telemetry_core::hash::{sha256_reader, to_hex};
use telemetry_core::sample::{ChannelData, RawValues, SampleValidity, Timestamps, Validity};
use telemetry_core::session::{Session, SessionId, SessionMeta};
use telemetry_core::{SCHEMA_VERSION, SchemaVersion};

/// Catalog (SQLite) layout version.
pub const CATALOG_VERSION: i64 = 2;

#[derive(Debug)]
pub enum StoreError {
    Io {
        context: String,
        source: std::io::Error,
    },
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    Corrupt {
        session: String,
        detail: String,
    },
    NotFound(String),
    Incompatible(String),
    InsufficientSpace {
        needed: u64,
        available: u64,
    },
    /// Another writer held the store lock for longer than the timeout.
    Locked {
        waited_ms: u64,
    },
    /// Write attempted through a read-only handle.
    ReadOnly,
    /// No store (catalog) exists at this path.
    NoStore(PathBuf),
    /// A v1 (v0.0.2) catalog: run `simtel migrate` before writing.
    NeedsMigration {
        found: i64,
    },
    /// A v2 feature was used on a v1 store opened in compatibility mode.
    NotMigrated,
    /// Injected fault (tests only).
    Fault(&'static str),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io { context, source } => write!(f, "{context}: {source}"),
            StoreError::Sql(e) => write!(f, "catalog error: {e}"),
            StoreError::Json(e) => write!(f, "metadata error: {e}"),
            StoreError::Corrupt { session, detail } => {
                write!(f, "session {session} is corrupt: {detail}")
            }
            StoreError::NotFound(s) => write!(f, "session {s} not found"),
            StoreError::Incompatible(s) => write!(f, "incompatible store: {s}"),
            StoreError::InsufficientSpace { needed, available } => write!(
                f,
                "insufficient disk space: need {needed} bytes, {available} available"
            ),
            StoreError::Locked { waited_ms } => write!(
                f,
                "store is locked by another writer (waited {waited_ms} ms); try again later"
            ),
            StoreError::ReadOnly => f.write_str("store was opened read-only"),
            StoreError::NoStore(p) => write!(f, "no store at {}", p.display()),
            StoreError::NeedsMigration { found } => write!(
                f,
                "store catalog version {found} must be migrated to {CATALOG_VERSION}: run `simtel migrate --backup DIR` (no automatic migration)"
            ),
            StoreError::NotMigrated => f.write_str(
                "store_not_migrated: this store has catalog version 1; run `simtel migrate` to use references and analysis",
            ),
            StoreError::Fault(p) => write!(f, "injected fault at {p}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sql(e)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        StoreError::Json(e)
    }
}

fn io(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> StoreError {
    let context = context.into();
    move |source| StoreError::Io { context, source }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Points at which a test can make `insert_session` fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultPoint {
    /// Mid-way through writing the temporary data file.
    DuringDataWrite,
    /// Data file renamed into place, catalog not yet written.
    AfterRename,
    /// Catalog rows inserted, transaction not committed.
    BeforeCommit,
}

/// Points at which a test hook observes `insert_session` (synchronization
/// for deterministic concurrency tests; never used in production).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPoint {
    /// Temporary data file fully written, not yet renamed.
    TmpWritten,
    /// Data file renamed into `sessions/`, catalog not yet committed.
    Renamed,
}

/// Test-only callback invoked at each [`SyncPoint`].
#[derive(Clone, Default)]
pub struct SyncHook(pub Option<std::sync::Arc<dyn Fn(SyncPoint) + Send + Sync>>);

impl fmt::Debug for SyncHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "SyncHook(set)"
        } else {
            "SyncHook(none)"
        })
    }
}

impl SyncHook {
    fn fire(&self, p: SyncPoint) {
        if let Some(h) = &self.0 {
            h(p);
        }
    }
}

#[derive(Clone, Debug)]
pub struct StoreOptions {
    /// Samples per chunk.
    pub chunk_samples: usize,
    pub zstd_level: i32,
    /// Refuse imports that would leave less than this many bytes free.
    pub min_free_bytes: u64,
    /// Maximum time a writer waits for the store write lock.
    pub lock_timeout: std::time::Duration,
    #[doc(hidden)]
    pub fault: Option<FaultPoint>,
    #[doc(hidden)]
    pub hook: SyncHook,
}

impl Default for StoreOptions {
    fn default() -> Self {
        StoreOptions {
            chunk_samples: 65_536,
            zstd_level: 3,
            min_free_bytes: 1 << 30,
            lock_timeout: std::time::Duration::from_secs(30),
            fault: None,
            hook: SyncHook::default(),
        }
    }
}

/// What recovery found and fixed ([`Store::open`], and before every import;
/// see [`Store::take_recovery_report`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReconcileReport {
    pub removed_tmp_files: Vec<String>,
    pub removed_orphan_data_files: Vec<String>,
    pub damaged_sessions: Vec<String>,
}

impl ReconcileReport {
    pub fn is_clean(&self) -> bool {
        self.removed_tmp_files.is_empty()
            && self.removed_orphan_data_files.is_empty()
            && self.damaged_sessions.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", content = "session_id", rename_all = "snake_case")]
pub enum InsertOutcome {
    Imported(SessionId),
    /// Identical source bytes were imported before (idempotent).
    AlreadyPresent(SessionId),
}

impl InsertOutcome {
    pub fn id(&self) -> &SessionId {
        match self {
            InsertOutcome::Imported(i) | InsertOutcome::AlreadyPresent(i) => i,
        }
    }
}

/// One line of `list`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub status: String,
    pub source_file: String,
    pub source_sha256: String,
    pub synthetic: bool,
    pub car: Option<String>,
    pub venue: Option<String>,
    pub duration_s: f64,
    pub channels: usize,
    pub laps: usize,
    pub uncertain_laps: usize,
    pub imported_at_unix: i64,
    pub data_bytes: u64,
}

/// Per-chunk verification result.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyReport {
    pub session: String,
    pub data_file_sha256_ok: bool,
    pub chunks_checked: usize,
    pub chunk_errors: Vec<String>,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.data_file_sha256_ok && self.chunk_errors.is_empty()
    }
}

/// Channel storage description kept in the catalog.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct ChannelLayout {
    timestamps: StoredTimestamps,
    per_sample_validity: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredTimestamps {
    Uniform { start_ns: i64, hz: u32 },
    Explicit,
}

struct ChunkRow {
    channel: u32,
    seq: u32,
    offset: u64,
    length: u64,
    first_sample: u64,
    count: u32,
    t_first: i64,
    t_last: i64,
    sha256: String,
}

#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    conn: Connection,
    opts: StoreOptions,
    read_only: bool,
    /// Catalog layout version (1 only for read-only compatibility handles).
    layout_version: i64,
    /// Recovery done by `insert_session` since the last
    /// [`Store::take_recovery_report`].
    recovered: ReconcileReport,
}

/// Held exclusive write lock; released when dropped (file closed).
#[derive(Debug)]
struct WriteLock {
    _file: File,
}

fn acquire_write_lock(root: &Path, timeout: std::time::Duration) -> Result<WriteLock> {
    use std::time::{Duration, Instant};
    let path = root.join("store.lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(io(format!("open {}", path.display())))?;
    let start = Instant::now();
    let mut backoff = Duration::from_millis(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(WriteLock { _file: file }),
            Err(fs::TryLockError::WouldBlock) => {
                let waited = start.elapsed();
                if waited >= timeout {
                    return Err(StoreError::Locked {
                        waited_ms: waited.as_millis() as u64,
                    });
                }
                // Sleep (no busy waiting), bounded by the remaining time.
                std::thread::sleep(backoff.min(timeout - waited));
                backoff = (backoff * 2).min(Duration::from_millis(100));
            }
            Err(fs::TryLockError::Error(e)) => {
                return Err(StoreError::Io {
                    context: format!("lock {}", path.display()),
                    source: e,
                });
            }
        }
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Free bytes on the file system containing `path` (`None` if unknown).
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
        // SAFETY: `c` is a valid NUL-terminated path that outlives the call;
        // `s` points to writable memory of the correct type. statvfs only
        // writes into `s` and has no other side effects. The struct is read
        // only after a successful (0) return, when it is fully initialized.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::statvfs(c.as_ptr(), s.as_mut_ptr()) };
        if rc != 0 {
            return None;
        }
        // SAFETY: statvfs returned 0, so the struct was initialized.
        #[allow(unsafe_code)]
        let s = unsafe { s.assume_init() };
        #[allow(clippy::unnecessary_cast)]
        Some((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(io(format!("fsync {}", dir.display())))?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

impl Store {
    /// Open (or create) a store and reconcile interrupted writes.
    ///
    /// Takes the write lock (see module docs) for initialisation and recovery
    /// only; the returned handle does not hold it.
    pub fn open(root: &Path, opts: StoreOptions) -> Result<(Store, ReconcileReport)> {
        fs::create_dir_all(root.join("sessions")).map_err(io("create store directory"))?;
        fs::create_dir_all(root.join("tmp")).map_err(io("create tmp directory"))?;
        let lock = acquire_write_lock(root, opts.lock_timeout)?;
        let conn = Connection::open(root.join("catalog.sqlite"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS store_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions(
                id TEXT PRIMARY KEY,
                source_sha256 TEXT NOT NULL UNIQUE,
                schema_major INTEGER NOT NULL,
                schema_minor INTEGER NOT NULL,
                imported_at_unix INTEGER NOT NULL,
                data_file TEXT NOT NULL,
                data_sha256 TEXT NOT NULL,
                data_len INTEGER NOT NULL,
                meta_json TEXT NOT NULL,
                status TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS channels(
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                idx INTEGER NOT NULL,
                channel_id TEXT NOT NULL,
                layout_json TEXT NOT NULL,
                PRIMARY KEY(session_id, idx));
             CREATE TABLE IF NOT EXISTS chunks(
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                channel_idx INTEGER NOT NULL,
                seq INTEGER NOT NULL,
                offset INTEGER NOT NULL,
                length INTEGER NOT NULL,
                first_sample INTEGER NOT NULL,
                count INTEGER NOT NULL,
                t_first INTEGER NOT NULL,
                t_last INTEGER NOT NULL,
                sha256 TEXT NOT NULL,
                PRIMARY KEY(session_id, channel_idx, seq));
             CREATE TABLE IF NOT EXISTS laps(
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                idx INTEGER NOT NULL,
                start_ns INTEGER NOT NULL,
                end_ns INTEGER NOT NULL,
                certainty TEXT NOT NULL,
                lap_json TEXT NOT NULL,
                PRIMARY KEY(session_id, idx));",
        )?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT value FROM store_meta WHERE key='catalog_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            None => {
                // A new store is created directly at the current version.
                let tx = conn.unchecked_transaction()?;
                tx.execute_batch(v2::V2_DDL)?;
                tx.execute(
                    "INSERT INTO store_meta(key,value) VALUES('catalog_version',?1)",
                    [CATALOG_VERSION.to_string()],
                )?;
                tx.commit()?;
            }
            Some(v) if v == CATALOG_VERSION.to_string() => {}
            Some(v) if v == "1" => return Err(StoreError::NeedsMigration { found: 1 }),
            Some(v) => {
                return Err(StoreError::Incompatible(format!(
                    "catalog version {v}, this build supports {CATALOG_VERSION}"
                )));
            }
        }
        let store = Store {
            root: root.to_path_buf(),
            conn,
            opts,
            read_only: false,
            layout_version: CATALOG_VERSION,
            recovered: ReconcileReport::default(),
        };
        let report = store.reconcile(&lock)?;
        drop(lock);
        Ok((store, report))
    }

    /// Open an existing store for reading only. Takes no lock, performs no
    /// recovery and never modifies files or the catalog, so it is safe while
    /// other processes import. Sees committed sessions only.
    pub fn open_read_only(root: &Path, opts: StoreOptions) -> Result<Store> {
        let db = root.join("catalog.sqlite");
        if !db.is_file() {
            return Err(StoreError::NoStore(root.to_path_buf()));
        }
        let conn = Connection::open_with_flags(
            &db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let v: Option<String> = conn
            .query_row(
                "SELECT value FROM store_meta WHERE key='catalog_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let layout_version = match v {
            Some(v) if v == CATALOG_VERSION.to_string() => CATALOG_VERSION,
            // v0.0.2 store: sessions, replay and catalog work; v2 features
            // report `NotMigrated` (compatibility mode, ADR-0005 §1).
            Some(v) if v == "1" => 1,
            Some(v) => {
                return Err(StoreError::Incompatible(format!(
                    "catalog version {v}, this build supports {CATALOG_VERSION}"
                )));
            }
            None => return Err(StoreError::NoStore(root.to_path_buf())),
        };
        Ok(Store {
            root: root.to_path_buf(),
            conn,
            opts,
            read_only: true,
            layout_version,
            recovered: ReconcileReport::default(),
        })
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Returns and clears what recovery removed during `insert_session`
    /// calls on this handle (a long-lived handle cleans up after imports
    /// that crashed in other processes). `damaged_sessions` is the state at
    /// the most recent recovery. Nothing is removed without being reported
    /// here or in the report of [`Store::open`].
    pub fn take_recovery_report(&mut self) -> ReconcileReport {
        std::mem::take(&mut self.recovered)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn data_path(&self, file: &str) -> PathBuf {
        self.root.join("sessions").join(file)
    }

    /// Recovery. Requires the write lock (enforced by the parameter): with it
    /// held, no import is in progress, so leftovers are stale.
    fn reconcile(&self, _lock: &WriteLock) -> Result<ReconcileReport> {
        let mut rep = ReconcileReport::default();
        for e in fs::read_dir(self.root.join("tmp")).map_err(io("read tmp"))? {
            let e = e.map_err(io("read tmp entry"))?;
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                fs::remove_file(e.path()).map_err(io("remove tmp file"))?;
                rep.removed_tmp_files
                    .push(e.file_name().to_string_lossy().into_owned());
            }
        }
        let mut known = std::collections::BTreeMap::new();
        {
            let mut st = self
                .conn
                .prepare("SELECT id, data_file, data_len, status FROM sessions")?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (id, file, len, status) = row?;
                known.insert(file, (id, len, status));
            }
        }
        for e in fs::read_dir(self.root.join("sessions")).map_err(io("read sessions"))? {
            let e = e.map_err(io("read sessions entry"))?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".stdata") && !known.contains_key(&name) {
                fs::remove_file(e.path()).map_err(io("remove orphan"))?;
                rep.removed_orphan_data_files.push(name);
            }
        }
        for (file, (id, len, status)) in &known {
            let ok = fs::metadata(self.data_path(file))
                .map(|m| m.len() == *len as u64)
                .unwrap_or(false);
            if !ok {
                if status != "damaged" {
                    self.conn
                        .execute("UPDATE sessions SET status='damaged' WHERE id=?1", [id])?;
                }
                rep.damaged_sessions.push(id.clone());
            }
        }
        Ok(rep)
    }

    /// Store a session. Idempotent on the primary source file hash.
    ///
    /// Holds the write lock for the whole operation; stale leftovers of
    /// crashed imports are cleaned up first (safe under the lock).
    pub fn insert_session(&mut self, session: &Session) -> Result<InsertOutcome> {
        self.insert_session_with(session, &ImportEvidence::default())
    }

    /// [`Store::insert_session`] plus import layout evidence (folder names),
    /// written in the same transaction. A re-import of identical bytes adds
    /// missing folder evidence to the existing session.
    pub fn insert_session_with(
        &mut self,
        session: &Session,
        evidence: &ImportEvidence,
    ) -> Result<InsertOutcome> {
        if self.read_only {
            return Err(StoreError::ReadOnly);
        }
        let meta = &session.meta;
        let src_sha = meta
            .source
            .primary_sha256()
            .ok_or_else(|| StoreError::Incompatible("session has no primary source file".into()))?
            .to_string();
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let rep = self.reconcile(&lock)?;
        self.recovered
            .removed_tmp_files
            .extend(rep.removed_tmp_files);
        self.recovered
            .removed_orphan_data_files
            .extend(rep.removed_orphan_data_files);
        self.recovered.damaged_sessions = rep.damaged_sessions;
        if let Some(id) = self
            .conn
            .query_row(
                "SELECT id FROM sessions WHERE source_sha256=?1",
                [&src_sha],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            drop(lock);
            if evidence.layout_folder.is_some() {
                self.add_import_evidence(&id, evidence)?;
            }
            return Ok(InsertOutcome::AlreadyPresent(SessionId(id)));
        }
        if session.channels.len() != meta.channels.len() {
            return Err(StoreError::Incompatible(
                "channel data and descriptors disagree".into(),
            ));
        }
        let estimate: u64 = session
            .channels
            .iter()
            .map(|c| (c.len() * (c.raw.scalar_type().width() + 9)) as u64)
            .sum();
        if let Some(free) = free_space(&self.root)
            && free < estimate.saturating_add(self.opts.min_free_bytes)
        {
            return Err(StoreError::InsufficientSpace {
                needed: estimate.saturating_add(self.opts.min_free_bytes),
                available: free,
            });
        }

        let id = meta.id.clone();
        let file_name = format!("{id}.stdata");
        let tmp = self.root.join("tmp").join(format!(
            "{id}.{}.{}.partial",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let res = self.write_data_file(&tmp, session);
        let (rows, layouts, data_sha, data_len) = match res {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        };
        self.opts.hook.fire(SyncPoint::TmpWritten);
        let final_path = self.data_path(&file_name);
        fs::rename(&tmp, &final_path).map_err(io("rename data file into place"))?;
        sync_dir(&self.root.join("sessions"))?;
        self.opts.hook.fire(SyncPoint::Renamed);
        if self.opts.fault == Some(FaultPoint::AfterRename) {
            return Err(StoreError::Fault("after-rename"));
        }

        let meta_json = serde_json::to_string(meta)?;
        let fault = self.opts.fault;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO sessions(id, source_sha256, schema_major, schema_minor, imported_at_unix,
                data_file, data_sha256, data_len, meta_json, status)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'complete')",
            params![
                id.as_str(),
                src_sha,
                meta.schema_version.major,
                meta.schema_version.minor,
                now_unix(),
                file_name,
                data_sha,
                data_len as i64,
                meta_json
            ],
        )?;
        {
            let mut st = tx.prepare(
                "INSERT INTO channels(session_id, idx, channel_id, layout_json) VALUES(?1,?2,?3,?4)",
            )?;
            for (d, l) in meta.channels.iter().zip(&layouts) {
                st.execute(params![
                    id.as_str(),
                    d.index,
                    d.id,
                    serde_json::to_string(l)?
                ])?;
            }
            let mut st = tx.prepare(
                "INSERT INTO chunks(session_id, channel_idx, seq, offset, length, first_sample,
                    count, t_first, t_last, sha256) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            )?;
            for r in &rows {
                st.execute(params![
                    id.as_str(),
                    r.channel,
                    r.seq,
                    r.offset as i64,
                    r.length as i64,
                    r.first_sample as i64,
                    r.count,
                    r.t_first,
                    r.t_last,
                    r.sha256
                ])?;
            }
            let mut st = tx.prepare(
                "INSERT INTO laps(session_id, idx, start_ns, end_ns, certainty, lap_json)
                 VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            for lap in &meta.laps {
                let cert = match lap.certainty {
                    telemetry_core::session::LapCertainty::Verified { .. } => "verified",
                    telemetry_core::session::LapCertainty::Uncertain { .. } => "uncertain",
                };
                st.execute(params![
                    id.as_str(),
                    lap.index,
                    lap.start_ns,
                    lap.end_ns,
                    cert,
                    serde_json::to_string(lap)?
                ])?;
            }
        }
        v2::insert_import_evidence(&tx, meta, evidence)?;
        if fault == Some(FaultPoint::BeforeCommit) {
            // Dropping `tx` rolls back.
            return Err(StoreError::Fault("before-commit"));
        }
        tx.commit()?;
        drop(lock);
        Ok(InsertOutcome::Imported(id))
    }

    #[allow(clippy::type_complexity)]
    fn write_data_file(
        &self,
        path: &Path,
        session: &Session,
    ) -> Result<(Vec<ChunkRow>, Vec<ChannelLayout>, String, u64)> {
        let f = File::create(path).map_err(io("create temporary data file"))?;
        let mut w = BufWriter::new(f);
        let mut file_hash = Sha256::new();
        let mut offset = 0u64;
        let mut emit = |w: &mut BufWriter<File>, b: &[u8], off: &mut u64| -> Result<()> {
            w.write_all(b).map_err(io("write data file"))?;
            file_hash.update(b);
            *off += b.len() as u64;
            Ok(())
        };
        let mut header = Vec::with_capacity(FILE_HEADER_LEN);
        header.extend_from_slice(FILE_MAGIC);
        header.extend_from_slice(&FILE_FORMAT_VERSION.to_le_bytes());
        header.extend_from_slice(&0u16.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        emit(&mut w, &header, &mut offset)?;

        let mut rows = Vec::new();
        let mut layouts = Vec::new();
        let total_chunks: usize = session
            .channels
            .iter()
            .map(|c| c.len().div_ceil(self.opts.chunk_samples))
            .sum();
        let mut written_chunks = 0usize;
        let mut payload = Vec::new();
        for (ci, ch) in session.channels.iter().enumerate() {
            let per_sample = matches!(ch.validity, Validity::PerSample(_));
            let explicit = matches!(ch.timestamps, Timestamps::Explicit(_));
            layouts.push(ChannelLayout {
                timestamps: match &ch.timestamps {
                    Timestamps::Uniform { start_ns, hz } => StoredTimestamps::Uniform {
                        start_ns: *start_ns,
                        hz: *hz,
                    },
                    Timestamps::Explicit(_) => StoredTimestamps::Explicit,
                },
                per_sample_validity: per_sample,
            });
            let n = ch.len();
            let mut start = 0usize;
            let mut seq = 0u32;
            while start < n {
                let end = (start + self.opts.chunk_samples).min(n);
                payload.clear();
                ch.raw.encode_le(start, end, &mut payload);
                if let Validity::PerSample(v) = &ch.validity {
                    payload.extend(v[start..end].iter().map(|x| *x as u8));
                }
                if let Timestamps::Explicit(t) = &ch.timestamps {
                    for x in &t[start..end] {
                        payload.extend_from_slice(&x.to_le_bytes());
                    }
                }
                let compressed = zstd::bulk::compress(&payload, self.opts.zstd_level)
                    .map_err(io("compress chunk"))?;
                let mut h = ChunkHeader {
                    channel: ci as u32,
                    seq,
                    scalar: ch.raw.scalar_type(),
                    codec: CODEC_ZSTD,
                    per_sample_validity: per_sample,
                    explicit_timestamps: explicit,
                    first_sample: start as u64,
                    count: (end - start) as u32,
                    payload_len: payload.len() as u32,
                    compressed_len: compressed.len() as u32,
                    t_first: ch.timestamps.at(start).unwrap_or(0),
                    t_last: ch.timestamps.at(end - 1).unwrap_or(0),
                    sha256: [0; 32],
                };
                let mut hh = Sha256::new();
                hh.update(h.encode(true));
                hh.update(&payload);
                h.sha256 = hh.finalize().into();
                let chunk_off = offset;
                emit(&mut w, &h.encode(false), &mut offset)?;
                emit(&mut w, &compressed, &mut offset)?;
                rows.push(ChunkRow {
                    channel: ci as u32,
                    seq,
                    offset: chunk_off,
                    length: offset - chunk_off,
                    first_sample: start as u64,
                    count: h.count,
                    t_first: h.t_first,
                    t_last: h.t_last,
                    sha256: to_hex(&h.sha256),
                });
                written_chunks += 1;
                if self.opts.fault == Some(FaultPoint::DuringDataWrite)
                    && written_chunks * 2 >= total_chunks
                {
                    w.flush().map_err(io("flush"))?;
                    return Err(StoreError::Fault("during-data-write"));
                }
                start = end;
                seq += 1;
            }
        }
        let f = w.into_inner().map_err(|e| StoreError::Io {
            context: "flush data file".into(),
            source: e.into_error(),
        })?;
        f.sync_all().map_err(io("fsync data file"))?;
        Ok((rows, layouts, to_hex(&file_hash.finalize()), offset))
    }

    /// Sessions in import order.
    pub fn list(&self) -> Result<Vec<SessionSummary>> {
        let mut st = self.conn.prepare(
            "SELECT id, status, source_sha256, imported_at_unix, data_len, meta_json
             FROM sessions ORDER BY imported_at_unix, id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, status, sha, at, len, json) = row?;
            let m: SessionMeta = serde_json::from_str(&json)?;
            out.push(SessionSummary {
                id,
                status,
                source_file: m
                    .source
                    .files
                    .first()
                    .map(|f| f.file_name.clone())
                    .unwrap_or_default(),
                source_sha256: sha,
                synthetic: m.source.synthetic,
                car: m.identity.car.map(|a| a.value),
                venue: m.identity.venue.map(|a| a.value),
                duration_s: m.duration_ns as f64 / 1e9,
                channels: m.channels.len(),
                laps: m.laps.len(),
                uncertain_laps: m
                    .laps
                    .iter()
                    .filter(|l| {
                        matches!(
                            l.certainty,
                            telemetry_core::session::LapCertainty::Uncertain { .. }
                        )
                    })
                    .count(),
                imported_at_unix: at,
                data_bytes: len as u64,
            });
        }
        Ok(out)
    }

    /// Session metadata (no sample data).
    pub fn meta(&self, id: &SessionId) -> Result<SessionMeta> {
        let json: String = self
            .conn
            .query_row(
                "SELECT meta_json FROM sessions WHERE id=?1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        let m: SessionMeta = serde_json::from_str(&json)?;
        if !m.schema_version.is_readable() {
            return Err(StoreError::Incompatible(format!(
                "session schema {} not readable by schema {SCHEMA_VERSION}",
                m.schema_version
            )));
        }
        Ok(m)
    }

    fn session_file(&self, id: &SessionId) -> Result<(String, String, u64, String)> {
        self.conn
            .query_row(
                "SELECT data_file, data_sha256, data_len, status FROM sessions WHERE id=?1",
                [id.as_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    fn chunk_rows(&self, id: &SessionId) -> Result<Vec<ChunkRow>> {
        let mut st = self.conn.prepare(
            "SELECT channel_idx, seq, offset, length, first_sample, count, t_first, t_last, sha256
             FROM chunks WHERE session_id=?1 ORDER BY channel_idx, seq",
        )?;
        let rows = st.query_map([id.as_str()], |r| {
            Ok(ChunkRow {
                channel: r.get(0)?,
                seq: r.get(1)?,
                offset: r.get::<_, i64>(2)? as u64,
                length: r.get::<_, i64>(3)? as u64,
                first_sample: r.get::<_, i64>(4)? as u64,
                count: r.get(5)?,
                t_first: r.get(6)?,
                t_last: r.get(7)?,
                sha256: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn layouts(&self, id: &SessionId) -> Result<Vec<ChannelLayout>> {
        let mut st = self
            .conn
            .prepare("SELECT layout_json FROM channels WHERE session_id=?1 ORDER BY idx")?;
        let rows = st.query_map([id.as_str()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(serde_json::from_str(&r?)?);
        }
        Ok(out)
    }

    fn read_chunk(
        &self,
        file: &mut File,
        id: &SessionId,
        row: &ChunkRow,
    ) -> Result<(ChunkHeader, ChunkPayload)> {
        let corrupt = |d: String| StoreError::Corrupt {
            session: id.to_string(),
            detail: format!("channel {} chunk {}: {d}", row.channel, row.seq),
        };
        if row.length < CHUNK_HEADER_LEN as u64 || row.length > (MAX_PAYLOAD as u64) * 2 {
            return Err(corrupt("implausible chunk length".into()));
        }
        file.seek(SeekFrom::Start(row.offset))
            .map_err(io("seek data file"))?;
        let mut buf = vec![0u8; row.length as usize];
        file.read_exact(&mut buf)
            .map_err(|e| corrupt(format!("read failed: {e}")))?;
        let h = ChunkHeader::decode(&buf).map_err(corrupt)?;
        if h.codec != CODEC_ZSTD {
            return Err(corrupt(format!("unknown codec {}", h.codec)));
        }
        let expected = h
            .expected_payload_len()
            .filter(|l| *l == h.payload_len as usize && *l <= MAX_PAYLOAD)
            .ok_or_else(|| corrupt("payload length inconsistent".into()))?;
        if CHUNK_HEADER_LEN + h.compressed_len as usize != buf.len() {
            return Err(corrupt("compressed length inconsistent".into()));
        }
        if h.channel != row.channel
            || h.seq != row.seq
            || h.first_sample != row.first_sample
            || h.count != row.count
        {
            return Err(corrupt("header does not match catalog".into()));
        }
        let payload = zstd::bulk::decompress(&buf[CHUNK_HEADER_LEN..], expected)
            .map_err(|e| corrupt(format!("decompression failed: {e}")))?;
        if payload.len() != expected {
            return Err(corrupt("decompressed length mismatch".into()));
        }
        let mut hh = Sha256::new();
        hh.update(h.encode(true));
        hh.update(&payload);
        let sha: [u8; 32] = hh.finalize().into();
        if sha != h.sha256 || to_hex(&sha) != row.sha256 {
            return Err(corrupt("checksum mismatch".into()));
        }
        let p = split_payload(&h, &payload).map_err(corrupt)?;
        Ok((h, p))
    }

    /// Load a complete session, verifying every chunk checksum.
    pub fn load(&self, id: &SessionId) -> Result<Session> {
        let (meta, channels) = self.load_impl(id, None)?;
        Ok(Session { meta, channels })
    }

    /// Load only the channels with the given descriptor indices (verifying
    /// their chunks), in index order. Unknown indices are ignored. Used by
    /// the analysis service, which needs a handful of channels of a
    /// 78-channel session.
    pub fn load_channels(
        &self,
        id: &SessionId,
        indices: &[usize],
    ) -> Result<(SessionMeta, Vec<ChannelData>)> {
        self.load_impl(id, Some(indices))
    }

    fn load_impl(
        &self,
        id: &SessionId,
        want: Option<&[usize]>,
    ) -> Result<(SessionMeta, Vec<ChannelData>)> {
        let meta = self.meta(id)?;
        let (file, _, len, status) = self.session_file(id)?;
        if status != "complete" {
            return Err(StoreError::Corrupt {
                session: id.to_string(),
                detail: format!("status {status}"),
            });
        }
        let mut f = File::open(self.data_path(&file)).map_err(io("open data file"))?;
        let actual = f.metadata().map_err(io("stat data file"))?.len();
        if actual != len {
            return Err(StoreError::Corrupt {
                session: id.to_string(),
                detail: format!("data file length {actual}, catalog says {len}"),
            });
        }
        let layouts = self.layouts(id)?;
        if layouts.len() != meta.channels.len() {
            return Err(StoreError::Corrupt {
                session: id.to_string(),
                detail: "channel layout count mismatch".into(),
            });
        }
        let rows = self.chunk_rows(id)?;
        let mut channels = Vec::with_capacity(meta.channels.len());
        let mut rows_it = rows.iter().peekable();
        for (ci, (desc, layout)) in meta.channels.iter().zip(&layouts).enumerate() {
            if want.is_some_and(|w| !w.contains(&ci)) {
                while rows_it.next_if(|r| r.channel as usize == ci).is_some() {}
                continue;
            }
            let t = desc
                .scalar_type
                .unwrap_or(telemetry_core::channel::ScalarType::I16);
            let mut raw = RawValues::empty(t);
            let mut validity: Vec<SampleValidity> = Vec::new();
            let mut ts: Vec<i64> = Vec::new();
            let mut expected_first = 0u64;
            while let Some(r) = rows_it.next_if(|r| r.channel as usize == ci) {
                let (h, p) = self.read_chunk(&mut f, id, r)?;
                if h.first_sample != expected_first || h.scalar != t {
                    return Err(StoreError::Corrupt {
                        session: id.to_string(),
                        detail: format!("channel {ci}: chunk sequence or type mismatch"),
                    });
                }
                expected_first += u64::from(h.count);
                let mut b = Vec::new();
                p.values.encode_le(0, p.values.len(), &mut b);
                raw.extend_from_le(&b).map_err(|e| StoreError::Corrupt {
                    session: id.to_string(),
                    detail: e.into(),
                })?;
                if let Some(v) = p.validity {
                    validity.extend(v);
                }
                if let Some(t) = p.timestamps {
                    ts.extend(t);
                }
            }
            if expected_first != desc.sample_count {
                return Err(StoreError::Corrupt {
                    session: id.to_string(),
                    detail: format!(
                        "channel {ci}: {expected_first} samples stored, descriptor says {}",
                        desc.sample_count
                    ),
                });
            }
            let timestamps = match layout.timestamps {
                StoredTimestamps::Uniform { start_ns, hz } => Timestamps::Uniform { start_ns, hz },
                StoredTimestamps::Explicit => Timestamps::Explicit(ts),
            };
            channels.push(ChannelData {
                descriptor: desc.clone(),
                timestamps,
                raw,
                validity: if layout.per_sample_validity {
                    Validity::PerSample(validity)
                } else {
                    Validity::AllValid
                },
            });
        }
        if rows_it.next().is_some() {
            return Err(StoreError::Corrupt {
                session: id.to_string(),
                detail: "chunks reference unknown channels".into(),
            });
        }
        Ok((meta, channels))
    }

    /// Verify the data file hash and every chunk without building the session.
    pub fn verify(&self, id: &SessionId) -> Result<VerifyReport> {
        let (file, sha, _, _) = self.session_file(id)?;
        let path = self.data_path(&file);
        let file_ok = match File::open(&path) {
            Ok(f) => sha256_reader(f).map(|(h, _)| h == sha).unwrap_or(false),
            Err(_) => false,
        };
        let mut errors = Vec::new();
        let rows = self.chunk_rows(id)?;
        if let Ok(mut f) = File::open(&path) {
            for r in &rows {
                if let Err(e) = self.read_chunk(&mut f, id, r) {
                    errors.push(e.to_string());
                }
            }
        } else {
            errors.push("data file missing".into());
        }
        Ok(VerifyReport {
            session: id.to_string(),
            data_file_sha256_ok: file_ok,
            chunks_checked: rows.len(),
            chunk_errors: errors,
        })
    }

    /// Export a session as `<dir>/manifest.json` + `<dir>/data.stdata`.
    /// Personal fields are redacted unless `include_personal`.
    pub fn export(&self, id: &SessionId, dir: &Path, include_personal: bool) -> Result<PathBuf> {
        let mut meta = self.meta(id)?;
        let v = self.verify(id)?;
        if !v.ok() {
            return Err(StoreError::Corrupt {
                session: id.to_string(),
                detail: format!("verification failed: {:?}", v.chunk_errors),
            });
        }
        if !include_personal {
            meta.identity = meta.identity.redacted();
        }
        let (file, sha, len, _) = self.session_file(id)?;
        fs::create_dir_all(dir).map_err(io("create export directory"))?;
        let data_out = dir.join("data.stdata");
        fs::copy(self.data_path(&file), &data_out).map_err(io("copy data file"))?;
        let (copied_sha, _) = sha256_reader(File::open(&data_out).map_err(io("open export"))?)
            .map_err(io("hash export"))?;
        if copied_sha != sha {
            return Err(StoreError::Corrupt {
                session: id.to_string(),
                detail: "exported copy hash mismatch".into(),
            });
        }
        let chunks: Vec<serde_json::Value> = self
            .chunk_rows(id)?
            .iter()
            .map(|r| {
                serde_json::json!({
                    "channel": r.channel, "seq": r.seq, "offset": r.offset, "length": r.length,
                    "first_sample": r.first_sample, "count": r.count,
                    "t_first_ns": r.t_first, "t_last_ns": r.t_last, "sha256": r.sha256
                })
            })
            .collect();
        let manifest = serde_json::json!({
            "manifest_version": 1,
            "producer": format!("telemetry-storage {}", env!("CARGO_PKG_VERSION")),
            "schema_version": SCHEMA_VERSION,
            "data_file": { "name": "data.stdata", "sha256": sha, "bytes": len,
                           "format": "STDATA01 (see docs/STORAGE.md)" },
            "personal_fields_redacted": !include_personal,
            "channel_layouts": self.layouts(id)?,
            "chunks": chunks,
            "session": meta,
        });
        let mpath = dir.join("manifest.json");
        fs::write(&mpath, serde_json::to_vec_pretty(&manifest)?).map_err(io("write manifest"))?;
        Ok(mpath)
    }

    /// Schema version of a stored session.
    pub fn schema_of(&self, id: &SessionId) -> Result<SchemaVersion> {
        Ok(self.meta(id)?.schema_version)
    }

    /// Session IDs whose status is not `complete`.
    pub fn damaged(&self) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM sessions WHERE status != 'complete' ORDER BY id")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Changes whenever another connection (e.g. a concurrent `simtel import`)
    /// commits to the catalog (`PRAGMA data_version`). Long-running readers
    /// such as the SPEC-002 server use it to refresh cached listings without
    /// polling the whole catalog.
    pub fn catalog_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    /// SQLite integrity check result (`ok` when healthy).
    pub fn integrity_check(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))?)
    }
}
