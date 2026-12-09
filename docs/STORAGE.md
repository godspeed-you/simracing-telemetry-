# Local storage (SPEC-001 req. 4, ADR-0002)

Crate `telemetry-storage`. Default location: `--store DIR`, else
`$SIMTEL_STORE`, else `%LOCALAPPDATA%\simracing-telemetry` (Windows), else
`$XDG_DATA_HOME/simracing-telemetry`, else `~/.local/share/simracing-telemetry`.

```text
<root>/catalog.sqlite        SQLite (WAL, synchronous=FULL): store_meta, sessions, channels, chunks, laps
<root>/sessions/<id>.stdata  immutable chunk file per session
<root>/tmp/                  in-progress writes; emptied on open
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
  transaction. On open, stale tmp files and uncatalogued data files are
  removed. Catalogued sessions whose data file is missing or has the wrong size
  are reported as **damaged** and are never silently dropped. Tested with fault
  injection at three points (`tests/storage.rs`).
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

## Measured (real data, think3)

A 75,977,148-byte LD (78 channels, 18,989,035 samples) is stored as a
39,654,698-byte `.stdata` file with 317 chunks, plus a 168 KiB catalog. Import
takes 1.24 s wall with 152 MiB peak RSS.
