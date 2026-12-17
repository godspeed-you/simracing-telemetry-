# ADR-0005: Catalog v2, recording relations, layout identity, references and derived cache (SPEC-003B)

Status: accepted for SPEC-003B implementation, 2026-12-11. The owner
approved the SPEC-003 revision 2 contract decisions (prompt
`prompts/IMPLEMENT-003B.md`, owner decisions 1–4); this ADR records how
they are implemented. It refines ADR-0002 (storage) and `docs/STORAGE.md`.

## Context

SPEC-003 revision 2 §3 and §6 need: recording relations and families
with owner overrides; interval classification with boundary provenance;
layout identity with separate evidence; persistent references whose
identity covers every input that changes a result; a bounded derived
cache; and a versioned, transactional catalog migration. The v0.0.2
catalog (`catalog_version = 1`) has no place for any of this, and
`docs/SCHEMA.md` promised that migrations are explicit commands.

## Decisions

### 1. Catalog version 2 and explicit migration

* `CATALOG_VERSION` becomes `2`. A v1 store is migrated **only** by
  `simtel migrate [--backup DIR]`. Migration runs under the store writer
  lock, in **one SQLite transaction**: create the v2 tables, copy the
  user-asserted import layout (`identity.layout`, origin `user`) of every
  existing session into `layout_evidence` as source `import-flag`, record
  `store_meta.migrated_from = 1` and `migrated_at_unix`, and set
  `catalog_version = 2`. Either everything commits or nothing changes.
  It is idempotent: a v2 store is reported `already_current`. No raw
  chunk file, session row or chunk row is touched (tested by comparing
  chunk SHA-256s before and after, R07).
* `--backup DIR` copies `catalog.sqlite` (via the SQLite backup API, so
  WAL content is included) before migrating. Rollback = stop all
  `simtel` processes and restore that file. There is **no downgrade**
  command and nothing downgrades automatically.
* New binary on a v1 store: `Store::open` (read-write) refuses with
  `StoreError::NeedsMigration` and the message names `simtel migrate`.
  `Store::open_read_only` accepts v1 **in compatibility mode**: sessions,
  replay and catalog work; every v2 feature (relations, intervals,
  layout identity, references, cache) reports `store_not_migrated`.
* v0.0.2 binary on a v2 store: it compares `catalog_version` with `1`
  and refuses (`incompatible store: catalog version 2`). Its `open`
  first runs `CREATE TABLE IF NOT EXISTS` for v1 tables that already
  exist and sets WAL pragmas; no row or file changes. This is the
  documented "legacy executable refusal" and is verified with the
  released v0.0.2 binary (evidence R07).
* Interrupted migration (crash, kill, disk error before commit) leaves a
  v1 store; re-running migrates. Tested with an injected fault before
  commit and with a disk-error simulation.

### 2. Recording relations (`overlap-1`) and families

* Port of `docs/research/SESSION-OVERLAP.md` with the same thresholds:
  `identical-file`, `identical-data`, `prefix`, `partial-overlap`
  (≥ 600 verified SPEED samples, windows with SPEED range ≥ 0.5 m/s),
  `distinct`, plus **`not-evaluated`** with a reason (no SPEED channel,
  empty session, candidate cap reached, store not indexed). "Not
  detected" is `distinct` only when the evaluation ran.
* Bounded indexing instead of all pairs: at import each session gets a
  fingerprint row (rule version, channel-set hash, SPEED sample count)
  and block hashes of its non-overlapping 60-sample SPEED blocks that are
  dynamic (`block_hash` table, indexed by hash). A new session computes a
  rolling 64-bit polynomial hash over **every** offset of its SPEED
  channel and looks the values up in the index; any verified run of
  ≥ 600 samples contains at least nine aligned blocks of the other
  recording. Candidates are verified **sample by sample** (hash equality
  is never evidence). Prefix and identical-data candidates (same
  channel-set hash, matching first block) are verified on every channel.
  Per import at most 64 candidate sessions are verified; beyond that the
  remaining pairs are `not-evaluated: candidate cap`. Work per import is
  O(samples of the new session + verified candidates), never quadratic in
  the library.
* Relations are stored per pair with kind, verified run length and
  offset in samples, rule version and evidence text. Families are the
  union-find components of non-`distinct`, non-`not-evaluated` relations,
  computed on read. Transitivity is **not** assumed to mean "all samples
  are duplicates": statistics use each family's representative (the
  longest member) and report whether the members' covered spans are
  proven to be contained (`coverage: proven | incomplete`).
* Owner overrides (operator role or CLI) are rows in `family_override`
  (`split a b`, `merge a b`, `representative s`), each reversible (an
  `undo` deactivates it) and audited in `override_log`. They never
  change relation evidence. Any override recomputes families, and every
  derived object that depends on families (interval statistics, layout
  medians, reference eligibility) is recomputed on read.

### 3. Layout identity with separate evidence

* Effective layout identity of a session is
  `{simulator?, canonical_layout, direction?, timing_domain}` plus the
  evidence list it came from. Evidence rows (`layout_evidence`) have a
  source: `import-folder` (the parent folder names `<car>/<layout>/file`
  at import, only the two folder **names** are stored, never a path),
  `import-flag` (`simtel import --layout`), or `owner` (explicit
  assignment, audited, reversible).
* `canonical_layout` is a slug `[a-z0-9-]{1,64}`. Folder inference
  normalizes the folder name (lowercase, non-alphanumerics → `-`); the
  owner may assign any slug, including one already used by other
  sessions, so identical layouts from different sources are compatible.
* Resolution: an active owner assignment wins; otherwise `import-flag`
  and `import-folder` must agree; disagreement is `conflict` and
  **fails closed** (no reference, no comparison) until the owner
  assigns. No evidence → `unknown` (fails closed). The LD venue string is
  never used (it is identical for different layouts). An owner
  assignment never upgrades interval verification.
* Direction comes from the interval's heading change sign (clockwise /
  counter-clockwise, inferred from the ROTY sign convention); timing
  domain is `ldx-beacon-line` for LDX markers and limiter-speed edge
  crossings of the same layout (inferred to be the same line,
  `LAP-BOUNDARIES.md` §4). Comparison requires equal canonical layout,
  direction, timing domain and car; simulator must match where it is
  known on both sides; unknown-on-both is reported as an unknown
  condition.
* Car identity is the LD vehicle field (`ld.header.vehicle_id` /
  `ld.vehicle.id`); the folder car name is stored as evidence only.

### 4. Intervals (`laps-1`)

Per-session interval **facts** (boundary candidates with raw marker
value, inferred unit µs and resolution; edge speeds; reset, stop and
reverse events; cumulative odometer and heading at every candidate) are
computed from native samples and cached. Classification into
`verified | consistent | inconsistent | interrupted | partial` happens on
read because two of its inputs are layout-level: the limiter speed
(median SPEED at LDX markers of the layout's family representatives) and
the median distance of closed candidates. Both are reported with the
number of contributing intervals; with fewer than three closed
candidates the distance check is `not-evaluable` and the interval cannot
be `consistent` (fail closed). `verified` is reserved and unreachable
for this corpus. Owner overrides cannot change a class.

### 5. References

* A reference is created by an operator from a `consistent` interval
  (or, as a separate comparison type, an explicit `partial-inspection`
  span with user-selected endpoints; never offered as a full reference).
* **Identity** `r-` + 16 hex of SHA-256 over the canonical JSON of: LD
  SHA-256, LDX SHA-256 (or `none`), interval boundary identities
  (source, raw value, resolution), rule versions (`laps-1`,
  `odometer-1`, `curvature-1`, `anchors-1`), channel mapping version and
  unit interpretations of the comparison channels, canonical layout and
  car. A different sidecar, mapping or assignment yields a different
  identity; the old one stays as an `orphaned` record with the reason.
* `reference` rows hold id, a per (car, layout) monotonically increasing
  `version`, label, status (`active | retired | orphaned`), creator role,
  timestamps and the identity inputs. Retiring never deletes telemetry
  or the row. On load every reference is re-validated (interval still
  `consistent`, identity inputs unchanged); a failed check makes it
  unavailable with a reason instead of silently comparing.
* The shared comparison selection (primary + up to three overlays) is
  persisted in `selection` and re-validated on load. Browser-local
  display choices stay in the browser.

### 6. Derived cache

* Derived arrays (session facts, reference arrays) are stored in
  `<root>/derived/<key>.drv`: magic `STDRV001`, kind, algorithm version,
  input hash, payload length, SHA-256 of header+payload, zstd payload.
  Raw `sessions/*.stdata` stay immutable and are never in this
  namespace. The key is SHA-256 of (kind, algorithm versions, parameters,
  input identity as in §5).
* `derived_cache` rows record key, kind, bytes, last use. The default
  bound is **256 MiB** (`--cache-mib`), enforced by LRU eviction after
  every insert. Eviction deletes cache files only; reference identity and
  selection live in their tables and are rebuilt from raw samples on
  demand. A checksum mismatch is treated as a miss and the entry is
  replaced. Writes use tmp + rename under the writer lock; readers verify
  before use. Cache writes are optional: a busy writer lock skips caching
  rather than blocking a request.

### 7. Server write access

The server keeps read-only handles for everything it reads (S1). Owner
operations (layout assignment, family override, reference create/retire,
selection save, cache insert) open a read-write handle **per operation**
on a blocking worker, hold the writer lock only for that operation, and
report `StoreError::Locked` as `busy`.

## Consequences

* v0.0.2 and v0.0.3 binaries cannot write the same store at once after
  migration; the old one refuses. Users keep a backup to roll back.
* Families, classes and reference eligibility can change when sessions
  are imported or overrides are applied; every view shows the inputs it
  used (counts, rule versions) and references re-validate on load.
* A first `simtel analyze` (or the first import after migration) is
  needed to index sessions imported before v0.0.3; until then they are
  `not-evaluated`.
