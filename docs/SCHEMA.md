# Telemetry schema and compatibility policy (SPEC-001 req. 3)

The normalized model implements `TELEMETRY.md` in `crates/telemetry-core`.

## Versions

| Identifier | Current | Where | Changes when |
|---|---|---|---|
| `SchemaVersion` | `1.0` | `telemetry-core` (`SCHEMA_VERSION`) | **major**: a field changes meaning or is removed. **minor**: an optional field is added. |
| Unit table | `units-2` | `telemetry-core::units` | any entry is added or changed; the version is stored with every resolved unit |
| Mapping table | `builtin-0` (no rules) | `telemetry-core::canonical` | rules are added or changed; the version is stored per mapped channel |
| LD reader | `ld-reader-1` | `telemetry-motec` | decoding behaviour changes |
| Catalog | `1` | `telemetry-storage` (`store_meta.catalog_version`) | the SQLite schema changes |
| Chunk file | `STDATA01`, format 1 | `telemetry-storage::chunk` | the binary layout changes |
| Raw recorder | `STRAW001`, version 1 | `telemetry-acevo::raw` | the binary layout changes |

## Rules

* Readers reject an unknown schema **major** version
  (`SchemaVersion::is_readable`). They accept any minor version of a known
  major and ignore unknown fields.
* A store with a different catalog version is refused (`StoreError::Incompatible`),
  never migrated silently. Migrations will be explicit commands once a second
  version exists.
* Unit, mapping and reader versions are provenance. They do not gate reading,
  but they are shown by `inspect` and kept in exports.

## Model summary

* **Channel descriptor:** stable id (`motec.<name>`), display name, source name
  and short name, source unit, resolved SI unit with table version and caveat,
  scalar type, source conversion, scope, cadence (`Uniform{hz}` or
  `Irregular`), provenance (`Measured` or `Derived{algorithm, version, inputs}`),
  status (`Available` or `Unsupported{reason}`), optional canonical mapping
  (`verified` flag), quality flags, sample count, source fields.
* **Samples:** raw values in their native scalar type plus conversion
  parameters (lossless round trip), uniform or explicit timestamps (integer ns,
  `t_i = start + floor(i·1e9/hz)`), and per-sample validity
  (`Valid`/`Invalid`/`Stale`) when not all valid. NaN and ±Inf are never
  passed on as values.
* **Missing, unsupported, invalid and zero are distinct.** A missing canonical
  channel is `Missing` in the capability report. A channel whose datatype
  cannot be decoded is `Unsupported`. A non-evaluable sample is `Invalid`.
  Zero is a value.
* **Session:** id (`s-` + the first 16 hex digits of the source SHA-256),
  identity fields as `Attributed{value, source}` or unknown, source files with
  hashes, laps with `certainty` (`Uncertain` for everything derived from LDX
  today) and `complete` (`Yes`/`No`/`Unknown`), plus notes.
* **Source contract:** `TelemetrySource::next_event` yields `Header`,
  `Samples`, `Gap{reason}`, `Disconnected`, `Reconnected`/new `Header`, and
  `Ended{reason}`. Replay and live adapters implement the same trait.
