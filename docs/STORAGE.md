# Local storage (SPEC-001 req. 4, ADR-0002)

Crate `telemetry-storage`. Default location: `--store DIR`, else
`$SIMTEL_STORE`, else `%LOCALAPPDATA%\simracing-telemetry` (Windows), else
`$XDG_DATA_HOME/simracing-telemetry`, else `~/.local/share/simracing-telemetry`.

```text
<root>/catalog.sqlite        SQLite (WAL, synchronous=FULL): store_meta, sessions, channels, chunks, laps
<root>/sessions/<id>.stdata  immutable chunk file per session
<root>/tmp/                  in-progress writes; stale leftovers removed by recovery
<root>/store.lock            empty file; its exclusive OS lock marks the active writer
```

## Chunk file `STDATA01`

```text
file   := "STDATA01" format_version(u16) flags(u16) reserved(u32) chunk*
chunk  := header(84 bytes) zstd(payload)
header := "STCK" channel(u32) seq(u32) scalar(u8) codec(u8) validity(u8) timestamps(u8)
          first_sample(u64) count(u32) payload_len(u32) compressed_len(u32)
          t_first(i64) t_last(i64) sha256[32]
payload:= values(LE) [validity bytes] [timestamps i64 LE]
```

The SHA-256 covers the header (with the hash field zeroed) plus the
uncompressed payload, so corruption of either is detected. The uncompressed
payload is capped at 64 MiB per chunk. The whole data file also has a SHA-256
in the catalog.

## Guarantees

* **Idempotent import.** A session is identified by the SHA-256 of the source
  LD file (UNIQUE). Re-importing the same file returns `already_present`.
* **Crash safety.** Data is written to `tmp/`, fsynced, renamed into
  `sessions/`, the directory is fsynced, and then all catalog rows go in one
  transaction. Recovery removes stale tmp files and uncatalogued data files;
  it runs when a read-write handle is opened and again before every import,
  always under the writer lock (see below). Catalogued sessions whose data
  file is missing or has the wrong size are reported as **damaged** and are
  never silently dropped. Tested with fault injection at three points
  (`tests/storage.rs`) and with a killed import process
  (`crates/telemetry-cli/tests/cli_concurrency.rs`).
* **Lossless round trip.** Raw values are stored in their native scalar type,
  and the reloaded session is compared bit-for-bit, including `-0.0`, NaN with
  payload, ±Inf and subnormals.
* **Verification.** `simtel verify` checks the file hash and every chunk hash.
  `load` verifies every chunk it reads.
* **Free-space precheck.** Import refuses to start when free space is below the
  expected size plus headroom (statvfs on Unix; not checked on Windows yet).
* **Export.** `manifest.json` plus `data.stdata`. Driver and comment are
  redacted unless `--include-personal` is given.
* **Originals are never modified.**

## Concurrency and ownership

The store belongs to the local user who runs `simtel`. Several processes may
use it at once: CLI commands, tests and, from SPEC-002 on, the long-running
server.

| Rule | Mechanism |
|---|---|
| **One writer at a time.** Schema initialisation, recovery and `insert_session` each hold an exclusive lock on `store.lock` for their whole duration. | `std::fs::File::try_lock` (`flock` on Unix, `LockFileEx` on Windows), polled with back-off from 2 ms to 100 ms until `StoreOptions::lock_timeout` (CLI `--lock-timeout`, default 30 s), then `StoreError::Locked`. |
| **The lock is per operation, not per handle.** A long-lived read-write handle (the future server) holds the lock only while it writes, so CLI imports are not blocked between its writes. | lock acquired and dropped inside each operation |
| **Recovery only deletes what no live writer owns.** It runs only under the lock, so every tmp file or uncatalogued data file it sees belongs to an import that has already ended (finished, failed or killed). | recovery takes the lock; the import keeps the lock from tmp write to commit |
| **A long-lived handle also recovers, visibly.** Recovery runs before every insert, so a server cleans up after a crashed CLI import without restarting. What it removed is reported by `Store::take_recovery_report` (`simtel import` prints it), never dropped silently. | `insert_session` calls recovery under the lock |
| **Duplicate imports are serialized.** The duplicate check runs under the lock: two concurrent imports of one file give `Imported` and `AlreadyPresent`. | check inside the locked section |
| **Readers never write.** `Store::open_read_only` (CLI `list`, `inspect <session>`, `verify`, `export`, `replay`) takes no lock, runs no recovery and refuses `insert_session` (`StoreError::ReadOnly`). It sees committed sessions only (SQLite WAL snapshot), and their data files always exist because the rename happens before the commit and nothing deletes catalogued files. A missing store is `StoreError::NoStore`; nothing is created. | `SQLITE_OPEN_READ_ONLY` connection |
| **Crashed writers release the lock.** The OS drops the lock when the process exits or is killed; a panicking thread releases it on unwind. | OS lock semantics; tested |

SQLite's own locking and `busy_timeout` stay in place for the catalog, but
the design does not rely on them: the file-level protocol (tmp, rename,
recovery) is protected by the store lock.

Limits:

* Local file systems only. Network shares (NFS, SMB) have inconsistent
  advisory-lock semantics and are not supported.
* The lock is advisory: tools that modify the store directory without
  `simtel` bypass it.
* Writers wait for each other. A large import blocks other imports for its
  duration (1.3 s for the largest real recording on think3); the default
  timeout is 30 s.

Tests: `crates/telemetry-storage/tests/concurrency.rs` (8 tests: an import
paused after the tmp write or after the rename while another handle opens;
concurrent duplicate and distinct imports from 6 threads; readers during
writes; read-only handles; recovery by a long-lived handle; lock release on
panic) and `crates/telemetry-cli/tests/cli_concurrency.rs` (8 parallel
import processes; an import process killed while holding the lock after
the rename, then recovered; `list` on a missing store). They run on Linux
and Windows in CI.

## Measured (real data, think3)

A 75,977,148-byte LD (78 channels, 18,989,035 samples) is stored as a
39,654,698-byte `.stdata` file with 317 chunks, plus a 168 KiB catalog. Import
takes 1.24 s wall with 152 MiB peak RSS.
