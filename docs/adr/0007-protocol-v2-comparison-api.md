# ADR-0007: Protocol v2, comparison stream and reference API (SPEC-003B)

Status: accepted for SPEC-003B implementation, 2026-12-11. Extends
ADR-0004 and `docs/PROTOCOL-002.md` (protocol v1, unchanged). The
normative wire description is `docs/PROTOCOL-003.md`.

## Context

Comparison results (reference progress, estimated delta, quality,
heuristic scale) must reach browsers at the fan-out cadence, and
retrospective corrections must arrive reliably and in order. v1 clients
(the v0.0.2 dashboard or third-party tools) must keep working and must not
receive data they would misinterpret. All SPEC-002 security, fan-out and
shutdown properties remain.

## Decisions

### 1. Version negotiation

* The server supports protocols `[2, 1]`. The client lists what it
  supports in `hello.protocols`; the server picks the highest common
  version and states it in `welcome.protocol`. No common version →
  `unsupported_protocol` and close 4406 (unchanged).
* A **v1 session** behaves exactly as in v0.0.2: no new message types,
  binary frames with version byte 1. New optional JSON fields that v1
  already tolerates (unknown fields are ignored per PROTOCOL-002) may
  appear in channel descriptors (`unit_interpretation`); no v1 field
  changes meaning.
* A **v2 session** receives telemetry frames with version byte 2 and an
  otherwise identical layout, plus the comparison messages below when it
  opts in (`hello.comparison: true` or a later `subscribe` with
  `comparison: true`).
* HTTP: all v1 endpoints are unchanged. New endpoints live under
  `/api/v2/` and use the same guard chain (connection cap, Host, Origin,
  64 KiB body, JSON content type, auth, CSRF, role).

### 2. Comparison scope and authority

* There is one **shared comparison** bound to the hub's replay context:
  a primary reference and up to three overlays (four in total). Only an
  operator (or the local CLI) sets it (`POST /api/v2/comparison`). Every
  change increments `comparison_generation`. Viewers cannot change it.
* A viewer may hide overlays locally and may run **read-only offline
  comparisons** against any permitted reference; neither mutates shared
  state.
* Mutating identity operations (layout assignment, family override,
  reference create/retire/relabel, selection) require the operator role.
  Without `--browser-control` there is no operator code, so these
  mutations are CLI-only.

### 3. Ordering and epoch safety

* Every comparison frame, snapshot and correction carries `epoch`,
  `comparison_generation`, the slot, the reference ID/version and a
  `revision` (corrections also a per-slot `seq`). Clients discard
  anything whose epoch or generation differs from the current
  `comparison_state`, and corrections whose revision is not newer than
  the slot's.
* On a replay epoch change (seek, select, loop, restart, reconnect) the
  hub rebuilds the comparison with a bounded prefix reconstruction
  (ADR-0006 §3) on the source pump thread, then enqueues
  `comparison_state` and a `comparison_snapshot` per slot into every
  opted-in client's reliable queue **before** any comparison frame of
  the new epoch. After reconnect the client gets state + snapshots before
  frames, exactly as for telemetry schema/snapshot.
* Comparison frames go through the replaceable frame slot (coalescing;
  a sequence jump means lost display frames → gap). Snapshots and
  corrections go through the reliable queue (32 messages; overflow →
  close 4408, resync). Corrections are idempotent: applying the same
  revision twice gives the same state.

### 4. Messages (summary; details in PROTOCOL-003)

* Text: `comparison_state` (status, generation, slots with reference ID,
  version, label, status, method, reasons, horizon, rule versions),
  `comparison_snapshot` (≤ 2,048 points per slot, decimated and flagged),
  `comparison_correction` (one segment plus provisional tail, ≤ 1,024
  points, decimated and flagged).
* Binary message type 2 (comparison frame): 36-byte header (version 2,
  type 2, flags, length, epoch, comparison_generation, sequence, source
  position, block count) and up to four slot blocks (slot, flags, count
  ≤ 16, revision, reference tag) of 26-byte points (`t_ns` i64, `u` f32,
  `delta` f32, `speed_delta` f32, `h` f32, quality u8, reason u8). NaN
  encodes "no value"; decimation keeps first/last and extremes of delta
  and never interpolates. Decoders validate every field before
  allocation, as in v1.

### 5. HTTP API v2

| Method | Path | Role | Purpose |
|---|---|---|---|
| GET | `/api/v2/capabilities` | viewer | protocols, features, limits, store state (`catalog_version`, `migrated`, `indexed`) |
| GET | `/api/v2/sessions/{id}/analysis` | viewer | family and relation, layout identity with evidence, intervals with classes/reasons/boundary provenance, layout statistics |
| GET | `/api/v2/references` | viewer | references with status and eligibility |
| GET | `/api/v2/references/{id}/trace?channels=` | viewer | decimated reference traces on reference distance (≤ 8,000 points per channel) |
| POST | `/api/v2/references` | operator | create from a `consistent` interval |
| POST | `/api/v2/references/{id}/retire`, `/relabel` | operator | retire (never deletes telemetry) / relabel |
| GET/POST | `/api/v2/comparison` | viewer / operator | shared selection (POST carries `epoch`; stale → 409) |
| POST | `/api/v2/compare` | viewer | read-only offline comparison of an interval or explicit partial span |
| POST | `/api/v2/export` | viewer | versioned JSON report + CSV traces/events of an offline comparison |
| POST | `/api/v2/layouts`, `/api/v2/layouts/undo` | operator | owner layout assignment (needs `confirm: true`) and undo |
| POST | `/api/v2/families`, `/api/v2/families/undo` | operator | family override and undo |
| GET | `/api/v2/overrides` | viewer | audit log (last 200 entries) |

Responses never contain file system paths, file names, header dates or
personal fields. Errors use the v1 error body.

### 6. Limits (global, not only per client)

| Limit | Default |
|---|---|
| references per comparison | 4 (1 primary + 3 overlays) |
| loaded reference arrays in memory | 8 references, ≤ 2 MiB each (rejected above, never silently degraded) |
| concurrent offline comparisons / exports | 1 (else `busy`, 429) |
| concurrent reference builds | 1 (else `busy`) |
| v2 POST rate per auth session | shares the 20/s command limiter; `compare`/`export` 2/s |
| offline compare response | ≤ 4 MiB; traces decimated to ≤ 8,000 points per channel |
| correction history retained by the hub | last 64 per slot (for diagnostics) |

All CPU-heavy work (reference build, offline comparison, prefix
reconstruction, store writes) runs on blocking workers or the source pump
thread, never on async workers, and checks epoch and generation before
publishing.

## Consequences

The embedded dashboard negotiates v2. Third-party v1 clients are
unaffected. A v2 client that does not opt in to comparison receives only
telemetry. The comparison costs are measured separately (R05).

## Amendment 1 (2026-12-17): comparison lifecycle (CR-013, CR-012)

Review finding: prefix rebuilds ran under the hub lock (up to 153 ms on
the longest prefixes), two overlapping preparations for the same session
could complete in reverse order and install the older selection, and a
preparation for an earlier load of the same session id could be installed
after switching away and back.

* **Preparation requests are numbered.** Every reload (selection change,
  reference create/retire/relabel, session load) takes the next request
  number. Preparations run one at a time on a blocking worker; a request
  superseded before it starts is skipped, and a result is installed only
  if its request number is still the newest and the session load
  generation it was prepared for is still current.
* **Rebuilds run on one comparison worker thread**, never under the hub
  lock and never on an async worker. A job carries the prepared inputs,
  the comparison generation, the epoch and the position. A newer job
  replaces a queued one; a running job is cancelled between 2 s prefix
  chunks when it becomes obsolete or at shutdown. At most one rebuild runs
  at any time.
* While a rebuild is pending the comparison state is `preparing` (new
  `status` value): `comparison_state` with the new epoch is sent at once,
  no comparison frame of that epoch is sent, and live samples received
  meanwhile are only recorded. The result is published under the lock only
  if generation and epoch still match; the samples between the rebuild
  position and the current replay position are then absorbed (catch-up,
  bounded by the time the rebuild took) and state plus snapshots precede
  the first frame, as before. Obsolete results are dropped silently.
* Allocator trimming (ADR-0011) runs on the worker after publication,
  outside the lock.
* Protected `/api/v2` routes authenticate and authorize before any
  state-dependent check (epoch, generation, existence of sessions or
  references); unauthorized requests receive the same 401/403 regardless
  of the request content (CR-012).
