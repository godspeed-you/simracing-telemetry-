//! Catalog version 2 (ADR-0005): explicit migration, layout evidence,
//! recording-relation index, family overrides with an audit log,
//! references, the shared comparison selection and the bounded derived
//! cache.
//!
//! Everything here is typed storage only: no analysis. Raw session data
//! (`sessions/*.stdata`, the v1 tables) is never modified by any function
//! in this module, including the migration.

use crate::{Result, Store, StoreError, acquire_write_lock, io, now_unix};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use telemetry_core::hash::to_hex;
use telemetry_core::session::SessionMeta;

/// Tables added by catalog version 2. `IF NOT EXISTS` so that creating a
/// fresh store and migrating share one definition.
pub(crate) const V2_DDL: &str = "
CREATE TABLE IF NOT EXISTS layout_evidence(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    layout TEXT NOT NULL,
    raw TEXT NOT NULL,
    car_folder TEXT,
    active INTEGER NOT NULL,
    actor TEXT NOT NULL,
    created_at_unix INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS layout_evidence_session ON layout_evidence(session_id);
CREATE TABLE IF NOT EXISTS fingerprint(
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    rule TEXT NOT NULL,
    status TEXT NOT NULL,
    reason TEXT,
    channel_set_hash TEXT,
    speed_samples INTEGER NOT NULL,
    indexed_at_unix INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS block_hash(
    hash INTEGER NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    block INTEGER NOT NULL,
    PRIMARY KEY(session_id, block));
CREATE INDEX IF NOT EXISTS block_hash_hash ON block_hash(hash);
CREATE TABLE IF NOT EXISTS relation(
    a TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    b TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    run_samples INTEGER NOT NULL,
    a_start INTEGER NOT NULL,
    b_start INTEGER NOT NULL,
    rule TEXT NOT NULL,
    evidence TEXT NOT NULL,
    evaluated_at_unix INTEGER NOT NULL,
    PRIMARY KEY(a, b));
CREATE TABLE IF NOT EXISTS family_override(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    op TEXT NOT NULL,
    a TEXT NOT NULL,
    b TEXT,
    active INTEGER NOT NULL,
    actor TEXT NOT NULL,
    created_at_unix INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS override_log(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at_unix INTEGER NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    detail TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS reference(
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    car TEXT NOT NULL,
    layout TEXT NOT NULL,
    version INTEGER NOT NULL,
    label TEXT NOT NULL,
    status TEXT NOT NULL,
    status_reason TEXT,
    session_id TEXT NOT NULL,
    interval_key TEXT NOT NULL,
    t0_ns INTEGER NOT NULL,
    t1_ns INTEGER NOT NULL,
    identity_json TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at_unix INTEGER NOT NULL,
    changed_at_unix INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS selection(
    slot INTEGER PRIMARY KEY,
    reference_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    updated_at_unix INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS derived_cache(
    key TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    version TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    created_at_unix INTEGER NOT NULL,
    last_use INTEGER NOT NULL);
";

/// Default derived-cache bound (ADR-0005 §6).
pub const DEFAULT_CACHE_BYTES: u64 = 256 << 20;
/// Derived file magic.
pub const DERIVED_MAGIC: &[u8; 8] = b"STDRV001";
/// Largest derived payload accepted on read (bounded allocation).
pub const MAX_DERIVED_BYTES: u64 = 64 << 20;

/// Points at which a test can make [`migrate`] fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrateFault {
    /// v2 tables created and rows copied, transaction not committed.
    BeforeCommit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MigrateReport {
    Migrated {
        from: i64,
        to: i64,
        sessions: u64,
        layout_evidence_rows: u64,
        backup: Option<PathBuf>,
    },
    AlreadyCurrent {
        version: i64,
    },
}

/// Canonical layout slug: lowercase ASCII alphanumerics separated by
/// single `-`, 1..=64 characters. `None` when nothing remains.
pub fn layout_slug(raw: &str) -> Option<String> {
    let mut s = String::new();
    let mut dash = false;
    for c in raw.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            if dash && !s.is_empty() {
                s.push('-');
            }
            dash = false;
            s.push(c);
        } else {
            dash = true;
        }
        if s.len() >= 64 {
            break;
        }
    }
    let s: String = s.trim_end_matches('-').chars().take(64).collect();
    (!s.is_empty()).then_some(s)
}

/// Is `s` a valid canonical slug (owner assignment input)?
pub fn is_slug(s: &str) -> bool {
    layout_slug(s).as_deref() == Some(s)
}

/// The import-flag evidence implied by a session's user-asserted layout.
fn flag_evidence(meta: &SessionMeta) -> Option<(String, String)> {
    let a = meta.identity.layout.as_ref()?;
    if a.origin != "user" {
        return None;
    }
    layout_slug(&a.value).map(|slug| (slug, a.value.clone()))
}

/// Folder evidence supplied by the importer: the two parent folder
/// **names** (`<car>/<layout>/file.ld`), never a path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportEvidence {
    pub car_folder: Option<String>,
    pub layout_folder: Option<String>,
}

pub(crate) fn insert_import_evidence(
    tx: &rusqlite::Transaction<'_>,
    meta: &SessionMeta,
    ev: &ImportEvidence,
) -> Result<()> {
    let now = now_unix();
    if let Some((slug, raw)) = flag_evidence(meta) {
        tx.execute(
            "INSERT INTO layout_evidence(session_id, source, layout, raw, car_folder, active, actor, created_at_unix)
             VALUES(?1,'import-flag',?2,?3,NULL,1,'import',?4)",
            params![meta.id.as_str(), slug, raw, now],
        )?;
    }
    if let Some(raw) = &ev.layout_folder
        && let Some(slug) = layout_slug(raw)
    {
        tx.execute(
            "INSERT INTO layout_evidence(session_id, source, layout, raw, car_folder, active, actor, created_at_unix)
             VALUES(?1,'import-folder',?2,?3,?4,1,'import',?5)",
            params![meta.id.as_str(), slug, raw, ev.car_folder, now],
        )?;
    }
    Ok(())
}

fn read_version(conn: &Connection) -> Result<Option<i64>> {
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM store_meta WHERE key='catalog_version'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match v {
        None => Ok(None),
        Some(s) => s
            .parse::<i64>()
            .map(Some)
            .map_err(|_| StoreError::Incompatible(format!("catalog version {s:?}"))),
    }
}

/// Migrate a v1 store to v2 (`simtel migrate`). Runs under the writer lock
/// in one transaction; idempotent. `backup` is a directory that receives a
/// consistent copy of the v1 catalog (`VACUUM INTO`, includes WAL content)
/// before anything changes.
pub fn migrate(
    root: &Path,
    lock_timeout: std::time::Duration,
    backup: Option<&Path>,
    fault: Option<MigrateFault>,
) -> Result<MigrateReport> {
    let db = root.join("catalog.sqlite");
    if !db.is_file() {
        return Err(StoreError::NoStore(root.to_path_buf()));
    }
    let lock = acquire_write_lock(root, lock_timeout)?;
    let mut conn = Connection::open(&db)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    match read_version(&conn)? {
        Some(v) if v == crate::CATALOG_VERSION => {
            return Ok(MigrateReport::AlreadyCurrent { version: v });
        }
        Some(1) => {}
        Some(v) => {
            return Err(StoreError::Incompatible(format!(
                "catalog version {v}; this build migrates 1 to {}",
                crate::CATALOG_VERSION
            )));
        }
        None => return Err(StoreError::NoStore(root.to_path_buf())),
    }
    let backup_file = match backup {
        Some(dir) => {
            fs::create_dir_all(dir).map_err(io("create backup directory"))?;
            let f = dir.join(format!("catalog-v1-{}.sqlite", now_unix()));
            if f.exists() {
                return Err(StoreError::Incompatible(format!(
                    "backup file {} already exists",
                    f.display()
                )));
            }
            let p = f
                .to_str()
                .ok_or_else(|| StoreError::Incompatible("backup path is not UTF-8".into()))?
                .to_string();
            conn.execute("VACUUM INTO ?1", [p])?;
            Some(f)
        }
        None => None,
    };
    let tx = conn.transaction()?;
    tx.execute_batch(V2_DDL)?;
    let mut sessions = 0u64;
    let mut rows = 0u64;
    {
        let mut st = tx.prepare("SELECT meta_json FROM sessions ORDER BY id")?;
        let metas: Vec<String> = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<_, _>>()?;
        for json in metas {
            let meta: SessionMeta = serde_json::from_str(&json)?;
            sessions += 1;
            if flag_evidence(&meta).is_some() {
                insert_import_evidence(&tx, &meta, &ImportEvidence::default())?;
                rows += 1;
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO store_meta(key,value) VALUES('migrated_from','1')",
        [],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO store_meta(key,value) VALUES('migrated_at_unix',?1)",
        [now_unix().to_string()],
    )?;
    tx.execute(
        "UPDATE store_meta SET value=?1 WHERE key='catalog_version'",
        [crate::CATALOG_VERSION.to_string()],
    )?;
    if fault == Some(MigrateFault::BeforeCommit) {
        return Err(StoreError::Fault("migrate-before-commit"));
    }
    tx.commit()?;
    drop(lock);
    Ok(MigrateReport::Migrated {
        from: 1,
        to: crate::CATALOG_VERSION,
        sessions,
        layout_evidence_rows: rows,
        backup: backup_file,
    })
}

// ---------------------------------------------------------------------
// Row types

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutEvidence {
    pub id: i64,
    pub session_id: String,
    /// `import-folder`, `import-flag` or `owner`.
    pub source: String,
    pub layout: String,
    pub raw: String,
    pub car_folder: Option<String>,
    pub active: bool,
    pub actor: String,
    pub created_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub session_id: String,
    pub rule: String,
    /// `indexed` or `not-evaluated`.
    pub status: String,
    pub reason: Option<String>,
    pub channel_set_hash: Option<String>,
    pub speed_samples: u64,
    pub indexed_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationRow {
    pub a: String,
    pub b: String,
    pub kind: String,
    pub run_samples: u64,
    pub a_start: u64,
    pub b_start: u64,
    pub rule: String,
    pub evidence: String,
    pub evaluated_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FamilyOverride {
    pub id: i64,
    /// `split`, `merge` or `representative`.
    pub op: String,
    pub a: String,
    pub b: Option<String>,
    pub active: bool,
    pub actor: String,
    pub created_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub id: i64,
    pub at_unix: i64,
    pub actor: String,
    pub action: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceRow {
    pub id: String,
    /// `full` or `partial-inspection`.
    pub kind: String,
    pub car: String,
    pub layout: String,
    pub version: i64,
    pub label: String,
    /// `active`, `retired` or `orphaned`.
    pub status: String,
    pub status_reason: Option<String>,
    pub session_id: String,
    pub interval_key: String,
    pub t0_ns: i64,
    pub t1_ns: i64,
    pub identity_json: String,
    pub created_by: String,
    pub created_at_unix: i64,
    pub changed_at_unix: i64,
}

/// Input of [`Store::insert_reference`] (version assigned by the store).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewReference {
    pub id: String,
    pub kind: String,
    pub car: String,
    pub layout: String,
    pub label: String,
    pub session_id: String,
    pub interval_key: String,
    pub t0_ns: i64,
    pub t1_ns: i64,
    pub identity_json: String,
    pub created_by: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionSlot {
    pub slot: u8,
    pub reference_id: String,
    pub actor: String,
    pub updated_at_unix: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub entries: u64,
    pub bytes: u64,
    pub limit_bytes: u64,
    pub evicted: u64,
}

/// Result of a cache read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheRead {
    Hit(Vec<u8>),
    Miss,
    /// File present but failed verification (treated as a miss).
    Corrupt(String),
}

#[derive(Debug, Serialize, Deserialize)]
struct DerivedHeader {
    kind: String,
    version: String,
    key: String,
    payload_len: u64,
    compressed_len: u64,
}

fn log(tx: &rusqlite::Transaction<'_>, actor: &str, action: &str, detail: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO override_log(at_unix, actor, action, detail) VALUES(?1,?2,?3,?4)",
        params![now_unix(), actor, action, detail],
    )?;
    Ok(())
}

fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Cache key: SHA-256 hex of the given parts (kind, versions, inputs).
pub fn cache_key(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    to_hex(&h.finalize())
}

impl Store {
    /// Catalog layout version of this store (1 = v0.0.2 compatibility).
    pub fn layout_version(&self) -> i64 {
        self.layout_version
    }

    fn require_v2(&self) -> Result<()> {
        if self.layout_version < 2 {
            return Err(StoreError::NotMigrated);
        }
        Ok(())
    }

    fn require_writable_v2(&self) -> Result<()> {
        if self.read_only {
            return Err(StoreError::ReadOnly);
        }
        self.require_v2()
    }

    // ---------------- layout evidence

    pub fn layout_evidence(&self, session: &str) -> Result<Vec<LayoutEvidence>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT id, session_id, source, layout, raw, car_folder, active, actor, created_at_unix
             FROM layout_evidence WHERE session_id=?1 ORDER BY id",
        )?;
        let rows = st.query_map([session], |r| {
            Ok(LayoutEvidence {
                id: r.get(0)?,
                session_id: r.get(1)?,
                source: r.get(2)?,
                layout: r.get(3)?,
                raw: r.get(4)?,
                car_folder: r.get(5)?,
                active: r.get::<_, i64>(6)? != 0,
                actor: r.get(7)?,
                created_at_unix: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// All active evidence of all sessions (one query for listings).
    pub fn all_layout_evidence(&self) -> Result<Vec<LayoutEvidence>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT id, session_id, source, layout, raw, car_folder, active, actor, created_at_unix
             FROM layout_evidence WHERE active=1 ORDER BY session_id, id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(LayoutEvidence {
                id: r.get(0)?,
                session_id: r.get(1)?,
                source: r.get(2)?,
                layout: r.get(3)?,
                raw: r.get(4)?,
                car_folder: r.get(5)?,
                active: r.get::<_, i64>(6)? != 0,
                actor: r.get(7)?,
                created_at_unix: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Add import evidence for an already imported session (re-import of
    /// the same file from a folder, or `simtel analyze --layout-from-folder`).
    /// Identical active evidence is not duplicated.
    pub fn add_import_evidence(&mut self, session: &str, ev: &ImportEvidence) -> Result<bool> {
        self.require_writable_v2()?;
        let Some(raw) = &ev.layout_folder else {
            return Ok(false);
        };
        let Some(slug) = layout_slug(raw) else {
            return Ok(false);
        };
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM layout_evidence WHERE session_id=?1 AND source='import-folder'
                 AND layout=?2 AND active=1",
                params![session, slug],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_some() {
            return Ok(false);
        }
        let known: Option<String> = tx
            .query_row("SELECT id FROM sessions WHERE id=?1", [session], |r| {
                r.get(0)
            })
            .optional()?;
        if known.is_none() {
            return Err(StoreError::NotFound(session.into()));
        }
        tx.execute(
            "INSERT INTO layout_evidence(session_id, source, layout, raw, car_folder, active, actor, created_at_unix)
             VALUES(?1,'import-folder',?2,?3,?4,1,'import',?5)",
            params![session, slug, raw, ev.car_folder, now_unix()],
        )?;
        tx.commit()?;
        drop(lock);
        Ok(true)
    }

    /// Owner layout assignment (audited, reversible). Deactivates earlier
    /// owner assignments of the session. `slug = None` removes the owner
    /// assignment (falls back to import evidence).
    pub fn assign_layout(&mut self, session: &str, slug: Option<&str>, actor: &str) -> Result<()> {
        self.require_writable_v2()?;
        if let Some(s) = slug
            && !is_slug(s)
        {
            return Err(StoreError::Incompatible(format!(
                "layout {s:?} is not a canonical slug ([a-z0-9-], 1-64)"
            )));
        }
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        let known: Option<String> = tx
            .query_row("SELECT id FROM sessions WHERE id=?1", [session], |r| {
                r.get(0)
            })
            .optional()?;
        if known.is_none() {
            return Err(StoreError::NotFound(session.into()));
        }
        tx.execute(
            "UPDATE layout_evidence SET active=0 WHERE session_id=?1 AND source='owner' AND active=1",
            [session],
        )?;
        match slug {
            Some(s) => {
                tx.execute(
                    "INSERT INTO layout_evidence(session_id, source, layout, raw, car_folder, active, actor, created_at_unix)
                     VALUES(?1,'owner',?2,?2,NULL,1,?3,?4)",
                    params![session, s, actor, now_unix()],
                )?;
                log(&tx, actor, "layout-assign", &format!("{session} -> {s}"))?;
            }
            None => log(&tx, actor, "layout-unassign", session)?,
        }
        tx.commit()?;
        drop(lock);
        Ok(())
    }

    // ---------------- relation index

    pub fn fingerprints(&self) -> Result<Vec<Fingerprint>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT session_id, rule, status, reason, channel_set_hash, speed_samples, indexed_at_unix
             FROM fingerprint ORDER BY session_id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Fingerprint {
                session_id: r.get(0)?,
                rule: r.get(1)?,
                status: r.get(2)?,
                reason: r.get(3)?,
                channel_set_hash: r.get(4)?,
                speed_samples: r.get::<_, i64>(5)? as u64,
                indexed_at_unix: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Sessions owning any of the given block hashes: `(session, block,
    /// hash)`. Bounded by `limit` rows.
    pub fn block_candidates(
        &self,
        hashes: &[u64],
        limit: usize,
    ) -> Result<Vec<(String, u32, u64)>> {
        self.require_v2()?;
        let mut st = self
            .conn
            .prepare_cached("SELECT session_id, block FROM block_hash WHERE hash=?1 LIMIT 16")?;
        let mut out = Vec::new();
        for &h in hashes {
            let rows = st.query_map([h as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u32))
            })?;
            for row in rows {
                let (s, b) = row?;
                out.push((s, b, h));
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// Stored aligned block hashes of one session.
    pub fn block_hashes(&self, session: &str) -> Result<Vec<(u32, u64)>> {
        self.require_v2()?;
        let mut st = self
            .conn
            .prepare("SELECT block, hash FROM block_hash WHERE session_id=?1 ORDER BY block")?;
        let rows = st.query_map([session], |r| {
            Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u64))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Replace one session's index entry and the relations evaluated for it
    /// (one transaction).
    pub fn put_index(
        &mut self,
        fp: &Fingerprint,
        blocks: &[(u32, u64)],
        relations: &[RelationRow],
    ) -> Result<()> {
        self.require_writable_v2()?;
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM block_hash WHERE session_id=?1",
            [&fp.session_id],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO fingerprint(session_id, rule, status, reason, channel_set_hash, speed_samples, indexed_at_unix)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                fp.session_id,
                fp.rule,
                fp.status,
                fp.reason,
                fp.channel_set_hash,
                fp.speed_samples as i64,
                fp.indexed_at_unix
            ],
        )?;
        {
            let mut st =
                tx.prepare("INSERT INTO block_hash(hash, session_id, block) VALUES(?1,?2,?3)")?;
            for (b, h) in blocks {
                st.execute(params![*h as i64, fp.session_id, *b as i64])?;
            }
            let mut st = tx.prepare(
                "INSERT OR REPLACE INTO relation(a, b, kind, run_samples, a_start, b_start, rule, evidence, evaluated_at_unix)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            )?;
            for r in relations {
                st.execute(params![
                    r.a,
                    r.b,
                    r.kind,
                    r.run_samples as i64,
                    r.a_start as i64,
                    r.b_start as i64,
                    r.rule,
                    r.evidence,
                    r.evaluated_at_unix
                ])?;
            }
        }
        tx.commit()?;
        drop(lock);
        Ok(())
    }

    pub fn relations(&self) -> Result<Vec<RelationRow>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT a, b, kind, run_samples, a_start, b_start, rule, evidence, evaluated_at_unix
             FROM relation ORDER BY a, b",
        )?;
        let rows = st.query_map([], |r| {
            Ok(RelationRow {
                a: r.get(0)?,
                b: r.get(1)?,
                kind: r.get(2)?,
                run_samples: r.get::<_, i64>(3)? as u64,
                a_start: r.get::<_, i64>(4)? as u64,
                b_start: r.get::<_, i64>(5)? as u64,
                rule: r.get(6)?,
                evidence: r.get(7)?,
                evaluated_at_unix: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ---------------- family overrides and audit log

    pub fn add_override(&mut self, op: &str, a: &str, b: Option<&str>, actor: &str) -> Result<i64> {
        self.require_writable_v2()?;
        let ok = match op {
            "split" | "merge" => b.is_some(),
            "representative" => b.is_none(),
            _ => false,
        };
        if !ok {
            return Err(StoreError::Incompatible(format!(
                "invalid family override {op}"
            )));
        }
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        for s in std::iter::once(a).chain(b) {
            let known: Option<String> = tx
                .query_row("SELECT id FROM sessions WHERE id=?1", [s], |r| r.get(0))
                .optional()?;
            if known.is_none() {
                return Err(StoreError::NotFound(s.into()));
            }
        }
        tx.execute(
            "INSERT INTO family_override(op, a, b, active, actor, created_at_unix) VALUES(?1,?2,?3,1,?4,?5)",
            params![op, a, b, actor, now_unix()],
        )?;
        let id = tx.last_insert_rowid();
        log(
            &tx,
            actor,
            &format!("family-{op}"),
            &format!("#{id} {a} {}", b.unwrap_or("")),
        )?;
        tx.commit()?;
        drop(lock);
        Ok(id)
    }

    /// Deactivate an override (undo). Returns false if it was not active.
    pub fn undo_override(&mut self, id: i64, actor: &str) -> Result<bool> {
        self.require_writable_v2()?;
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE family_override SET active=0 WHERE id=?1 AND active=1",
            [id],
        )?;
        if n > 0 {
            log(&tx, actor, "family-undo", &format!("#{id}"))?;
        }
        tx.commit()?;
        drop(lock);
        Ok(n > 0)
    }

    pub fn overrides(&self) -> Result<Vec<FamilyOverride>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT id, op, a, b, active, actor, created_at_unix FROM family_override ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(FamilyOverride {
                id: r.get(0)?,
                op: r.get(1)?,
                a: r.get(2)?,
                b: r.get(3)?,
                active: r.get::<_, i64>(4)? != 0,
                actor: r.get(5)?,
                created_at_unix: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn override_log(&self, limit: usize) -> Result<Vec<LogEntry>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT id, at_unix, actor, action, detail FROM override_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(LogEntry {
                id: r.get(0)?,
                at_unix: r.get(1)?,
                actor: r.get(2)?,
                action: r.get(3)?,
                detail: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ---------------- references and selection

    /// Insert a reference; the version is the next per (car, layout).
    /// Re-creating an existing identity is idempotent (returns the row).
    pub fn insert_reference(&mut self, r: &NewReference) -> Result<ReferenceRow> {
        self.require_writable_v2()?;
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        let existing: Option<String> = tx
            .query_row("SELECT id FROM reference WHERE id=?1", [&r.id], |x| {
                x.get(0)
            })
            .optional()?;
        if existing.is_none() {
            let version: i64 = tx.query_row(
                "SELECT COALESCE(MAX(version),0)+1 FROM reference WHERE car=?1 AND layout=?2",
                params![r.car, r.layout],
                |x| x.get(0),
            )?;
            let now = now_unix();
            tx.execute(
                "INSERT INTO reference(id, kind, car, layout, version, label, status, status_reason, session_id,
                    interval_key, t0_ns, t1_ns, identity_json, created_by, created_at_unix, changed_at_unix)
                 VALUES(?1,?2,?3,?4,?5,?6,'active',NULL,?7,?8,?9,?10,?11,?12,?13,?13)",
                params![
                    r.id,
                    r.kind,
                    r.car,
                    r.layout,
                    version,
                    r.label,
                    r.session_id,
                    r.interval_key,
                    r.t0_ns,
                    r.t1_ns,
                    r.identity_json,
                    r.created_by,
                    now
                ],
            )?;
            log(
                &tx,
                &r.created_by,
                "reference-create",
                &format!("{} v{version} {}", r.id, r.kind),
            )?;
        }
        tx.commit()?;
        drop(lock);
        self.reference(&r.id)?
            .ok_or_else(|| StoreError::NotFound(r.id.clone()))
    }

    pub fn reference(&self, id: &str) -> Result<Option<ReferenceRow>> {
        self.require_v2()?;
        Ok(self
            .references_where("WHERE id=?1", Some(id))?
            .into_iter()
            .next())
    }

    pub fn references(&self) -> Result<Vec<ReferenceRow>> {
        self.require_v2()?;
        self.references_where("", None)
    }

    fn references_where(&self, clause: &str, arg: Option<&str>) -> Result<Vec<ReferenceRow>> {
        let sql = format!(
            "SELECT id, kind, car, layout, version, label, status, status_reason, session_id, interval_key,
                t0_ns, t1_ns, identity_json, created_by, created_at_unix, changed_at_unix
             FROM reference {clause} ORDER BY car, layout, version"
        );
        let mut st = self.conn.prepare(&sql)?;
        let map = |r: &rusqlite::Row<'_>| {
            Ok(ReferenceRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                car: r.get(2)?,
                layout: r.get(3)?,
                version: r.get(4)?,
                label: r.get(5)?,
                status: r.get(6)?,
                status_reason: r.get(7)?,
                session_id: r.get(8)?,
                interval_key: r.get(9)?,
                t0_ns: r.get(10)?,
                t1_ns: r.get(11)?,
                identity_json: r.get(12)?,
                created_by: r.get(13)?,
                created_at_unix: r.get(14)?,
                changed_at_unix: r.get(15)?,
            })
        };
        let rows: Vec<ReferenceRow> = match arg {
            Some(a) => st
                .query_map([a], map)?
                .collect::<std::result::Result<_, _>>()?,
            None => st
                .query_map([], map)?
                .collect::<std::result::Result<_, _>>()?,
        };
        Ok(rows)
    }

    /// Change a reference's status (`active`, `retired`, `orphaned`).
    /// Never deletes telemetry or the row.
    pub fn set_reference_status(
        &mut self,
        id: &str,
        status: &str,
        reason: Option<&str>,
        actor: &str,
    ) -> Result<()> {
        self.require_writable_v2()?;
        if !matches!(status, "active" | "retired" | "orphaned") {
            return Err(StoreError::Incompatible(format!(
                "invalid reference status {status}"
            )));
        }
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE reference SET status=?2, status_reason=?3, changed_at_unix=?4 WHERE id=?1",
            params![id, status, reason, now_unix()],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound(id.into()));
        }
        log(
            &tx,
            actor,
            &format!("reference-{status}"),
            &format!("{id} {}", reason.unwrap_or("")),
        )?;
        if status != "active" {
            tx.execute("DELETE FROM selection WHERE reference_id=?1", [id])?;
        }
        tx.commit()?;
        drop(lock);
        Ok(())
    }

    /// Change a reference's label (audited). Identity is unaffected.
    pub fn set_reference_label(&mut self, id: &str, label: &str, actor: &str) -> Result<()> {
        self.require_writable_v2()?;
        let label: String = label.chars().filter(|c| !c.is_control()).take(80).collect();
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE reference SET label=?2, changed_at_unix=?3 WHERE id=?1",
            params![id, label, now_unix()],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound(id.into()));
        }
        log(&tx, actor, "reference-relabel", &format!("{id} {label}"))?;
        tx.commit()?;
        drop(lock);
        Ok(())
    }

    /// Replace the shared selection: slot 0 primary, 1..=3 overlays.
    pub fn set_selection(&mut self, refs: &[String], actor: &str) -> Result<()> {
        self.require_writable_v2()?;
        if refs.len() > 4 {
            return Err(StoreError::Incompatible("at most four references".into()));
        }
        let mut seen = std::collections::HashSet::new();
        if !refs.iter().all(|r| seen.insert(r)) {
            return Err(StoreError::Incompatible(
                "duplicate reference in selection".into(),
            ));
        }
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let tx = self.conn.transaction()?;
        for r in refs {
            let st: Option<String> = tx
                .query_row("SELECT status FROM reference WHERE id=?1", [r], |x| {
                    x.get(0)
                })
                .optional()?;
            match st.as_deref() {
                Some("active") => {}
                Some(s) => {
                    return Err(StoreError::Incompatible(format!("reference {r} is {s}")));
                }
                None => return Err(StoreError::NotFound(r.clone())),
            }
        }
        tx.execute("DELETE FROM selection", [])?;
        let now = now_unix();
        for (k, r) in refs.iter().enumerate() {
            tx.execute(
                "INSERT INTO selection(slot, reference_id, actor, updated_at_unix) VALUES(?1,?2,?3,?4)",
                params![k as i64, r, actor, now],
            )?;
        }
        log(&tx, actor, "selection", &refs.join(","))?;
        tx.commit()?;
        drop(lock);
        Ok(())
    }

    pub fn selection(&self) -> Result<Vec<SelectionSlot>> {
        self.require_v2()?;
        let mut st = self.conn.prepare(
            "SELECT slot, reference_id, actor, updated_at_unix FROM selection ORDER BY slot",
        )?;
        let rows = st.query_map([], |r| {
            Ok(SelectionSlot {
                slot: r.get::<_, i64>(0)? as u8,
                reference_id: r.get(1)?,
                actor: r.get(2)?,
                updated_at_unix: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ---------------- derived cache

    fn derived_path(&self, key: &str) -> PathBuf {
        self.root.join("derived").join(format!("{key}.drv"))
    }

    /// Read and verify a cached entry. Readers never modify anything; a
    /// corrupt entry is reported and treated as a miss.
    pub fn cache_get(&self, key: &str, kind: &str, version: &str) -> Result<CacheRead> {
        self.require_v2()?;
        if !valid_key(key) {
            return Err(StoreError::Incompatible("invalid cache key".into()));
        }
        let path = self.derived_path(key);
        let mut f = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CacheRead::Miss),
            Err(e) => {
                return Err(StoreError::Io {
                    context: "open derived file".into(),
                    source: e,
                });
            }
        };
        let len = f.metadata().map_err(io("stat derived file"))?.len();
        if len > MAX_DERIVED_BYTES + 4096 {
            return Ok(CacheRead::Corrupt("derived file too large".into()));
        }
        let mut buf = Vec::with_capacity(len as usize);
        f.read_to_end(&mut buf).map_err(io("read derived file"))?;
        Ok(match decode_derived(&buf, key, kind, version) {
            Ok(p) => CacheRead::Hit(p),
            Err(why) => CacheRead::Corrupt(why),
        })
    }

    /// Mark an entry used (LRU). Needs a writable handle; a busy writer
    /// lock skips the update instead of blocking.
    pub fn cache_touch(&mut self, key: &str) -> Result<()> {
        self.require_writable_v2()?;
        let Ok(lock) = acquire_write_lock(&self.root, std::time::Duration::from_millis(50)) else {
            return Ok(());
        };
        self.conn.execute(
            "UPDATE derived_cache SET last_use=?2 WHERE key=?1",
            params![key, now_nanos()],
        )?;
        drop(lock);
        Ok(())
    }

    /// Insert an entry and evict least-recently-used entries until the
    /// total is within `limit_bytes`. Returns the cache statistics.
    pub fn cache_put(
        &mut self,
        key: &str,
        kind: &str,
        version: &str,
        payload: &[u8],
        limit_bytes: u64,
    ) -> Result<CacheStats> {
        self.require_writable_v2()?;
        if !valid_key(key) {
            return Err(StoreError::Incompatible("invalid cache key".into()));
        }
        if payload.len() as u64 > MAX_DERIVED_BYTES {
            return Err(StoreError::Incompatible("derived payload too large".into()));
        }
        let bytes = encode_derived(key, kind, version, payload, self.opts.zstd_level)?;
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        fs::create_dir_all(self.root.join("derived")).map_err(io("create derived directory"))?;
        let tmp = self
            .root
            .join("tmp")
            .join(format!("{key}.{}.drv.partial", std::process::id()));
        {
            let mut f = fs::File::create(&tmp).map_err(io("create derived tmp"))?;
            f.write_all(&bytes).map_err(io("write derived tmp"))?;
            f.sync_all().map_err(io("fsync derived tmp"))?;
        }
        fs::rename(&tmp, self.derived_path(key)).map_err(io("rename derived file"))?;
        let now = now_unix();
        self.conn.execute(
            "INSERT OR REPLACE INTO derived_cache(key, kind, version, bytes, created_at_unix, last_use)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![key, kind, version, bytes.len() as i64, now, now_nanos()],
        )?;
        let evicted = self.evict_locked(limit_bytes)?;
        drop(lock);
        let mut s = self.cache_stats(limit_bytes)?;
        s.evicted = evicted;
        Ok(s)
    }

    fn evict_locked(&mut self, limit_bytes: u64) -> Result<u64> {
        let mut evicted = 0;
        loop {
            let total: i64 = self.conn.query_row(
                "SELECT COALESCE(SUM(bytes),0) FROM derived_cache",
                [],
                |r| r.get(0),
            )?;
            if total as u64 <= limit_bytes {
                return Ok(evicted);
            }
            let oldest: Option<String> = self
                .conn
                .query_row(
                    "SELECT key FROM derived_cache ORDER BY last_use, key LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(k) = oldest else { return Ok(evicted) };
            match fs::remove_file(self.derived_path(&k)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(StoreError::Io {
                        context: "remove derived file".into(),
                        source: e,
                    });
                }
            }
            self.conn
                .execute("DELETE FROM derived_cache WHERE key=?1", [&k])?;
            evicted += 1;
        }
    }

    /// Remove every cache entry (cache files only; references and
    /// selection are untouched).
    pub fn cache_clear(&mut self) -> Result<u64> {
        self.require_writable_v2()?;
        let lock = acquire_write_lock(&self.root, self.opts.lock_timeout)?;
        let n = self.evict_locked(0)?;
        drop(lock);
        Ok(n)
    }

    pub fn cache_stats(&self, limit_bytes: u64) -> Result<CacheStats> {
        self.require_v2()?;
        let (entries, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(bytes),0) FROM derived_cache",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(CacheStats {
            entries: entries as u64,
            bytes: bytes as u64,
            limit_bytes,
            evicted: 0,
        })
    }
}

fn now_nanos() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

/// `STDRV001 | header_len u32 | header JSON | sha256(32) | zstd payload`;
/// the SHA-256 covers magic, header length, header and compressed payload.
fn encode_derived(
    key: &str,
    kind: &str,
    version: &str,
    payload: &[u8],
    level: i32,
) -> Result<Vec<u8>> {
    let comp = zstd::bulk::compress(payload, level).map_err(io("compress derived payload"))?;
    let h = DerivedHeader {
        kind: kind.into(),
        version: version.into(),
        key: key.into(),
        payload_len: payload.len() as u64,
        compressed_len: comp.len() as u64,
    };
    let hj = serde_json::to_vec(&h)?;
    let mut out = Vec::with_capacity(8 + 4 + hj.len() + 32 + comp.len());
    out.extend_from_slice(DERIVED_MAGIC);
    out.extend_from_slice(&(hj.len() as u32).to_le_bytes());
    out.extend_from_slice(&hj);
    let mut sha = Sha256::new();
    sha.update(&out);
    sha.update(&comp);
    out.extend_from_slice(&sha.finalize());
    out.extend_from_slice(&comp);
    Ok(out)
}

fn decode_derived(
    buf: &[u8],
    key: &str,
    kind: &str,
    version: &str,
) -> std::result::Result<Vec<u8>, String> {
    if buf.len() < 12 || &buf[..8] != DERIVED_MAGIC {
        return Err("bad magic".into());
    }
    let hl = u32::from_le_bytes(buf[8..12].try_into().expect("4 bytes")) as usize;
    if hl > 4096 || buf.len() < 12 + hl + 32 {
        return Err("truncated header".into());
    }
    let h: DerivedHeader =
        serde_json::from_slice(&buf[12..12 + hl]).map_err(|e| format!("header: {e}"))?;
    let comp = &buf[12 + hl + 32..];
    if comp.len() as u64 != h.compressed_len || h.payload_len > MAX_DERIVED_BYTES {
        return Err("length mismatch".into());
    }
    let mut sha = Sha256::new();
    sha.update(&buf[..12 + hl]);
    sha.update(comp);
    if sha.finalize().as_slice() != &buf[12 + hl..12 + hl + 32] {
        return Err("checksum mismatch".into());
    }
    if h.key != key || h.kind != kind || h.version != version {
        return Err("entry belongs to another key, kind or version".into());
    }
    let p = zstd::bulk::decompress(comp, h.payload_len as usize)
        .map_err(|e| format!("decompress: {e}"))?;
    if p.len() as u64 != h.payload_len {
        return Err("payload length mismatch".into());
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(
            layout_slug("Nordschleife Touristenfahrten").as_deref(),
            Some("nordschleife-touristenfahrten")
        );
        assert_eq!(
            layout_slug("  GP / Strecke__2 ").as_deref(),
            Some("gp-strecke-2")
        );
        assert_eq!(layout_slug("---"), None);
        assert!(is_slug("a-b-1"));
        assert!(!is_slug("A-b"));
        assert!(!is_slug("a--b"));
        assert_eq!(layout_slug(&"x".repeat(100)).unwrap().len(), 64);
    }

    #[test]
    fn derived_roundtrip_and_corruption() {
        let key = cache_key(&["k", "v"]);
        let b = encode_derived(&key, "facts", "laps-1", b"hello world", 3).unwrap();
        assert_eq!(
            decode_derived(&b, &key, "facts", "laps-1").unwrap(),
            b"hello world"
        );
        assert!(decode_derived(&b, &key, "facts", "laps-2").is_err());
        let mut c = b.clone();
        let n = c.len();
        c[n - 1] ^= 1;
        assert_eq!(
            decode_derived(&c, &key, "facts", "laps-1").unwrap_err(),
            "checksum mismatch"
        );
        assert!(decode_derived(&b[..20], &key, "facts", "laps-1").is_err());
    }
}
