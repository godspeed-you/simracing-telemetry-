# Architecture
Status: proposed target architecture; ADRs record rationale. The v0.0.1
release (SPEC-001, replay-only), the v0.0.2 release (SPEC-002,
replay-only server and dashboard) and the v0.0.3 release (SPEC-003B,
replay-only reference engine, PIN pairing and track map) implement the
parts listed under "Implementation status" below. The v0.0.4 candidate
(SPEC-005A, native AC EVO acquisition) is implemented on its branch and
marked as such in the table; it is not released and not validated on the
real game.
Everything else in this document is still design, not implementation.

## Components
Rust workspace: `telemetry-core` (units, samples, sessions, capabilities, source contracts), `telemetry-motec` (LD/LDX and optional CSV), `telemetry-replay` (virtual clock), `telemetry-storage` (SQLite metadata + immutable compressed chunks), `telemetry-analysis` (pure algorithms), `telemetry-reference` (reference service over the store, shared by CLI and server), `telemetry-track` (pure track geometry and vehicle-position model, providers and the position wire format; ADR-0010), `telemetry-server` (Axum HTTP/WS), `telemetry-acevo` (Windows adapter), `telemetry-windows` (lifecycle), `telemetry-cli` (single binary). Avoid empty crates until needed. Svelte/TypeScript frontend, project-owned Canvas 2D plot renderer (uPlot rejected because it needs one shared x-array; ADR-0004); static build embedded in executable. No Node or Python runtime dependency in release. Linux supports import, replay, server and analysis; Windows adds native acquisition. Adapter dependencies must not enter core.

Research code (`research/`, SPEC-003A) is outside the workspace and the release: a Python study library and an LD dump tool used to evaluate algorithms. The product never imports it; algorithms adopted for SPEC-003B are re-implemented in Rust (`docs/design/REFERENCE-ENGINE-PROPOSAL.md`).

```mermaid
flowchart LR
  M[MoTeC import] --> N[Normalized stream]
  R[Replay] --> N
  W[ACE Windows collector] --> N
  N --> S[Storage]
  N --> A[Analysis and reference]
  N --> F[Fanout latest frames]
  A --> F
  S --> H[HTTP API]
  F --> B[WebSocket]
  H --> U[Tablet / desktop browser]
  B --> U
```

## Implementation status (v0.0.3, 2026-12-17)

Columns: **implemented** = code exists on `main` (v0.0.2); **tested** =
automated tests in CI on Linux and Windows unless noted; **cross-checked** =
compared against an independent implementation or reviewed independently;
**deferred** = explicitly not done, with the milestone it belongs to.
Evidence: `docs/evidence/SPEC-001.md` and `docs/evidence/SPEC-002.md`.

| Area | Implemented | Tested | Cross-checked | Deferred |
|---|---|---|---|---|
| `telemetry-core`: units (`units-2`), channel/sample/session model, capability report, `TelemetrySource` contract | yes | unit tests | no | verified canonical mapping table (built-in table is empty, `builtin-0`) |
| `telemetry-motec`: LD/LDX reader and importer, synthetic fixture generator | yes | malformed-input and mutation tests; all 66 real files decode (Linux, local) | **yes**: all 66 real files bit-identical to two independent MIT readers (f32 identity conversions only) | comparison with MoTeC i2 itself; LDX marker time unit; optional CSV import (not implemented) |
| `telemetry-storage`: SQLite catalog, checksummed zstd chunk files, crash recovery, single-writer lock, read-only handles | yes | fault injection at 3 points, killed-process recovery, 8 in-process and 3 multi-process concurrency tests | review findings CR-001 reproduced and fixed; the fix has not been re-reviewed independently | retention, disk-full during live recording (SPEC-002+), schema migrations (none needed yet), free-space precheck on Windows |
| `telemetry-replay`: merge order, real/virtual clock, pause/seek/speed/loop, fault injection, bounded output and control queues | yes | 22 tests; real-data 10x, loop and determinism runs (Linux, local) | review finding CR-002 reproduced and fixed; not re-reviewed independently | — |
| `telemetry-inventory`: archive/directory inventory, safe extraction | yes | unit and integration tests; owner archive (Linux, local) | no | `.rpy` files (none in the archive) |
| `telemetry-acevo` (SPEC-005A candidate, v0.0.4): ABI ledger, versioned decoder, read-only acquisition with reconnect, raw format version 2 and concurrent recorder, live source, raw replay import, synthetic game (ADR-0012 to ADR-0014, `docs/NATIVE-SOURCE.md`) | yes (candidate); ledger-1 is evidence-based for game build 0.10.2 | 30 synthetic tests on Linux and Windows CI (decoder, acquisition, recorder, live == raw replay, real-time synthetic game through real named mappings on Windows); a private regression on the owner's four real captures (local) | **yes for the decoder**: 25 channels cross-checked against the MoTeC export of the same run on pedal-event alignment (`docs/evidence/SPEC-005A.md` §3). **No** for the candidate's acquisition on the rig | the candidate's run against the real game, HUD and controlled tests, Windows measurements (A-N01, A-N03 to A-N05); position, timing, map (SPEC-005B); Windows lifecycle, tablet, gaming impact (SPEC-005C) |
| `telemetry-server` live source (SPEC-005A candidate, v0.0.4): hub live mode, source states, epochs per connection, channel resolution by canonical role, command rejection (ADR-0014, `docs/PROTOCOL-005A.md`) | yes (candidate) | 5 integration tests incl. the native adapter end to end with recording and restart; Playwright live spec with the synthetic game | no | physical tablet and WLAN (SPEC-005C) |
| `telemetry-cli` (`simtel`) | yes | CLI integration tests incl. parallel processes | no | — |
| `telemetry-server`: Axum/hyper HTTP + WebSocket, one shared replay hub (30/60 Hz ticks, per-client replaceable frame slot + bounded reliable queue, epochs), catalog over read-only store handles, pairing/roles/CSRF/Host-Origin policy, optional rustls TLS, embedded assets (ADR-0004, `docs/PROTOCOL-002.md`) | yes | unit tests, Rust/TS golden vectors, 17 integration tests (security, fanout and slow clients, control path, epochs, source switch under load, shutdown bound, CLI import while serving); release smoke and real-data benchmarks and 30-min soak (Linux, local) | internal review only (`docs/evidence/SPEC-002.md` §review); no independent review yet | native live source (SPEC-005); reverse-proxy deployment |
| Frontend (`web/`): Svelte 5 + TypeScript, telemetry store with bounded rings, typed widget registry (13 widgets), layout schema/profiles/editor, Canvas plots (`docs/WIDGETS-002.md`) | yes | vitest unit tests; Playwright Chromium e2e at 800×480 to 2560×1440, DPR 1/2, touch and keyboard; WebKit smoke in CI only | no | physical tablet (SPEC-005); reference/delta widgets (SPEC-003) |
| `telemetry-analysis` (SPEC-003B, v0.0.3): versioned odometer, curvature grid, anchors, causal comparator with bounded corrections, reference laps, interval facts/classes, relations, metrics, synthetic model (ADR-0006) | yes (v0.0.3) | R01/R02/R06 synthetic gates incl. negative controls, generated-track sweeps | Python research cross-check (CI research job) | verified position provider (SPEC-005) |
| `telemetry-reference` (SPEC-003B, v0.0.3): session analysis, relation index, families, layout identity, classification, references (identity, validation, cache), offline comparison and reports (ADR-0005) | yes (v0.0.3) | service tests; R03 real-corpus regression (local, private) | real corpus against SPEC-003A research outputs | — |
| `telemetry-storage` catalog v2 (SPEC-003B, v0.0.3): explicit migration, evidence/relations/overrides/references/selection tables, derived cache | yes (v0.0.3) | R07 migration tests on a real v1 store written by the released v0.0.2 binary | legacy-binary refusal with the released v0.0.2 binary (local) | — |
| `telemetry-server` protocol 2 and `/api/v2` (SPEC-003B, v0.0.3): shared comparison on the replay pump, comparison frames/corrections/snapshots, offline compare/export (ADR-0007, `docs/PROTOCOL-003.md`) | yes (v0.0.3) | integration tests incl. replay/offline equivalence, epoch ordering, roles, limits, v1 compatibility; Rust/TS v2 golden vectors | independent acceptance review (v0.0.3) | — |
| Frontend reference widgets (SPEC-003B, v0.0.3): `reference.delta` v2, `reference.trace`, `reference.events`, `reference.select`, Compare preset, G-G unit correction (ADR-0008) | yes (v0.0.3) | vitest; Playwright at 5 viewports × DPR 1/2 | no | physical tablet (SPEC-005) |
| `telemetry-track` and the track map (SPEC-003B, v0.0.3): geometry/position model, providers, `track-1` stream, `track.map` widget (ADR-0010) | yes (v0.0.3), **synthetic positions only** | model, accuracy, protocol, vitest and Playwright tests; map performance matrix | independent acceptance review (v0.0.3) | native position provider and learned geometry (SPEC-005) |
| PIN pairing and local admin (SPEC-003B, v0.0.3; ADR-0009) | yes (v0.0.3) | unit, integration, Windows DACL and Playwright tests; soak pairing cycles | independent acceptance review and CR-019 (v0.0.3) | Windows Service operation (SPEC-005) |
| `telemetry-windows` | **no** | — | — | SPEC-005 |

Concurrency contracts that later milestones build on: store ownership and
locking in `docs/STORAGE.md`, replay control semantics in `docs/REPLAY.md`.

## Reference comparison (SPEC-003B)

`telemetry-analysis` is pure (no I/O, no async). One causal comparator
consumes current samples in time order; the server drives it from the
stored session with the replay position as the clock, so the finalized
replay result is bit-identical to the offline comparison (the fold of the
same events). The reference side is a precomputed past interval. Anchors
are confirmed only after their full right-side window; between anchors
the output is provisional for at most 300 m, then unavailable; accepted
anchors issue revision-numbered, bounded corrections. Seeks rebuild by
bounded prefix replay. `telemetry-reference` keeps every store-facing
rule (identity, eligibility, compatibility, caching) in one place for the
CLI and the server. See ADR-0005 to ADR-0008 and `docs/PROTOCOL-003.md`.

### Comparison lifecycle (ADR-0007 amendment 1)

Preparations are numbered and run one at a time on a blocking worker;
only the newest request for the current session load is installed.
Prefix rebuilds run on one comparison worker thread (latest job wins,
cancellation between 2 s chunks, at most one at a time); the hub lock is
held only to publish a current result and absorb the samples delivered
meanwhile. Clients see `preparing` until then.

## Track map (SPEC-003B CR-018, ADR-0010)

Static geometry (`simtel-geometry-1`, local files in `<store>/tracks/`),
dynamic vehicle positions, track/layout identity and quality/provenance
are separate. Positions come only from explicit per-source channel maps;
only the synthetic map exists, so real MoTeC recordings are reported as
unavailable (no dead reckoning, no distance or alignment as position).
The server matches geometry by layout identity and coordinate system,
computes one position frame per rate (20/10 Hz) from the replay position
(newest sample at or before it) and delivers it through a one-frame slot
per opted-in v2 client; `track_state` precedes frames of every epoch. The
geometry itself is fetched once per content id. The dashboard's
`track.map` widget renders on a canvas, never interpolates across
discontinuities and links to the shared plot cursor. Native AC EVO
positions and learned geometry plug into the provider interfaces later
(SPEC-005).

## Pairing (SPEC-003B CR-017, ADR-0009)

Default pairing uses two single-use four-digit PINs per 5-minute window
with per-client and global failure limits and a lockout that only a local
rearm (server terminal or loopback admin listener with a token file)
clears; high-entropy codes remain available and are required for
wildcard and non-private binds. Sessions after pairing are unchanged
(256-bit tokens, CSRF, roles).

## Native live source (SPEC-005A candidate, ADR-0014)

`simtel serve --source acevo` attaches one live source to the hub instead
of a replay. An acquisition thread polls the three named mappings
read-only, hands every observation to a recorder queue (writer thread,
raw format version 2) and to the decoder, and pushes decoded events into
a bounded queue that the hub's pump thread drains. No stage waits for the
next: a full recorder queue becomes a `RecorderGap` in the file, a full
event queue becomes dropped samples with an explicit overflow gap, a slow
browser is handled by the unchanged per-client slots. Decoding never runs
under the hub lock. Every (re)connection, producer reset or identity
change is a new epoch. Details: `docs/NATIVE-SOURCE.md`.

## Data path
Source produces typed envelopes with monotonic acquisition time, source timestamp if available, sequence, channel validity, session identity and capabilities. Recorder subscribes before display decimation. Analysis consumes timestamped data without UI coupling. Bounded queues; acquisition never waits for a slow browser. Recorder overflow must emit explicit gap events and mark recording incomplete, not silently lose samples. Fanout coalesces stale display samples; reliable control/session events separate from replaceable samples. Disconnects invalidate data, reconnect sends fresh snapshot and schema. Use virtual clock for deterministic replay, no wall-clock dependencies in analysis.

## Transport
Implemented in SPEC-002; the normative contract is `docs/PROTOCOL-002.md`, the decisions are in ADR-0004, and operation is in `docs/OPERATIONS.md`. Default bind 127.0.0.1:8080; LAN mode is an explicit opt-in with a specific interface address, pairing codes, server-side sessions in HttpOnly SameSite=Strict cookies, CSRF tokens and exact Host/Origin checks (no CORS, no forwarded-header trust, no UPnP/firewall changes). HTTP under `/api/v1/` (health, capabilities, auth, paginated sessions with channels and laps, replay state and commands, diagnostics); WebSocket `/api/v1/stream` with a JSON handshake (protocol version, 30/60 Hz, bounded channel subscription), JSON state/schema/snapshot/heartbeat messages and binary little-endian frames (48-byte header with version, type, epoch, sequence, timing; per-channel blocks of timestamped samples with validity). Display decimation happens only in the hub (timestamped min/max picks, flagged); native samples stay unchanged. Browser control is disabled unless `--browser-control` and an operator pairing. Plain HTTP on a LAN is not encrypted and warns; direct TLS (rustls) is supported. The client keeps bounded ring buffers and renders with requestAnimationFrame without per-sample DOM.

## Persistence
SQLite WAL for catalog, schema versions, session/lap IDs, chunk index and settings; Zstd compressed immutable chunks with version, time bounds, counts, checksums and channel dictionary. Write temporary file then atomic rename and transactional index; reconcile orphans under the single-writer store lock (at open and before each import; see `docs/STORAGE.md`). Readers use read-only handles and never take the lock. Recover from truncated data without silent corruption. Retention configurable; never delete imported originals. Export portable manifest and data. Avoid storing secrets in logs. Disk full must stop recording visibly while live view remains available. Do not implement speculative custom compression before benchmark.

## Windows boundary
First use normal user-session background process; service optional after native test. Named shared memory may be session-local; verify mapping names, permissions, sizes, layout and version against installed build. Read-only mapping, no injection. If needed, service hosts storage/server and user-session collector sends framed data through ACL-restricted named pipe (authenticate user, bound payload, reject incompatible versions). Same executable subcommands; no LocalSystem unless justified; installation/firewall changes explicit. Native code isolated behind cfg(windows); fake source under Linux. Service must not claim live status until collector handshake and fresh samples.

## Observability and resource controls
Structured logs (no full raw frames), health includes source state, last sample age, update rate, gaps, queue depth, client count, disk state. CPU/RSS and disk budgets measured against named hardware and baseline. Default test concurrency conservative on think3; no long soak by default. Offline runtime; dependency fetching allowed only at build time. No external runtime CDNs.
