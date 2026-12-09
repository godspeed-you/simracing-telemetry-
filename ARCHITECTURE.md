# Architecture
Status: proposed target architecture; ADRs record rationale. The v0.0.1
candidate (SPEC-001, replay-only) implements the parts listed under
"Implementation status" below. Everything else in this document is still
design, not implementation.

## Components
Rust workspace: `telemetry-core` (units, samples, sessions, capabilities, source contracts), `telemetry-motec` (LD/LDX and optional CSV), `telemetry-replay` (virtual clock), `telemetry-storage` (SQLite metadata + immutable compressed chunks), `telemetry-analysis` (pure algorithms), `telemetry-server` (Axum HTTP/WS), `telemetry-acevo` (Windows adapter), `telemetry-windows` (lifecycle), `telemetry-cli` (single binary). Avoid empty crates until needed. Svelte/TypeScript frontend, Canvas/uPlot for traces; static build embedded in executable. No Node or Python runtime dependency in release. Linux supports import, replay, server and analysis; Windows adds native acquisition. Adapter dependencies must not enter core.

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

## Implementation status (v0.0.1 candidate, 2026-12-09)

Columns: **implemented** = code exists on `spec-001/foundation`; **tested** =
automated tests in CI on Linux and Windows unless noted; **cross-checked** =
compared against an independent implementation or reviewed independently;
**deferred** = explicitly not done, with the milestone it belongs to.
Evidence: `docs/evidence/SPEC-001.md`.

| Area | Implemented | Tested | Cross-checked | Deferred |
|---|---|---|---|---|
| `telemetry-core`: units (`units-2`), channel/sample/session model, capability report, `TelemetrySource` contract | yes | unit tests | no | verified canonical mapping table (built-in table is empty, `builtin-0`) |
| `telemetry-motec`: LD/LDX reader and importer, synthetic fixture generator | yes | malformed-input and mutation tests; all 66 real files decode (Linux, local) | **yes**: all 66 real files bit-identical to two independent MIT readers (f32 identity conversions only) | comparison with MoTeC i2 itself; LDX marker time unit; optional CSV import (not implemented) |
| `telemetry-storage`: SQLite catalog, checksummed zstd chunk files, crash recovery, single-writer lock, read-only handles | yes | fault injection at 3 points, killed-process recovery, 8 in-process and 3 multi-process concurrency tests | review findings CR-001 reproduced and fixed; the fix has not been re-reviewed independently | retention, disk-full during live recording (SPEC-002+), schema migrations (none needed yet), free-space precheck on Windows |
| `telemetry-replay`: merge order, real/virtual clock, pause/seek/speed/loop, fault injection, bounded output and control queues | yes | 22 tests; real-data 10x, loop and determinism runs (Linux, local) | review finding CR-002 reproduced and fixed; not re-reviewed independently | — |
| `telemetry-inventory`: archive/directory inventory, safe extraction | yes | unit and integration tests; owner archive (Linux, local) | no | `.rpy` files (none in the archive) |
| `telemetry-acevo`: configuration-driven raw shared-memory recorder | contract only, **no ABI** | synthetic tests; real Windows named mapping in CI | no | the entire native AC EVO integration (SPEC-005) |
| `telemetry-cli` (`simtel`) | yes | CLI integration tests incl. parallel processes | no | — |
| `telemetry-analysis`, `telemetry-server`, frontend, `telemetry-windows` | **no** | — | — | SPEC-002 to SPEC-005; constraints in `docs/SPEC-002-003-CONSTRAINTS.md` |

Concurrency contracts that later milestones build on: store ownership and
locking in `docs/STORAGE.md`, replay control semantics in `docs/REPLAY.md`.

## Data path
Source produces typed envelopes with monotonic acquisition time, source timestamp if available, sequence, channel validity, session identity and capabilities. Recorder subscribes before display decimation. Analysis consumes timestamped data without UI coupling. Bounded queues; acquisition never waits for a slow browser. Recorder overflow must emit explicit gap events and mark recording incomplete, not silently lose samples. Fanout coalesces stale display samples; reliable control/session events separate from replaceable samples. Disconnects invalidate data, reconnect sends fresh snapshot and schema. Use virtual clock for deterministic replay, no wall-clock dependencies in analysis.

## Transport
Default bind 127.0.0.1:8080; explicit LAN opt-in and interface selection. HTTP `/api/v1/health`, `/capabilities`, `/sessions`, `/sessions/{id}/laps`, `/laps/{id}/channels`; WS `/api/v1/stream`. JSON control messages with protocol version, schema ID, sequence, session and timestamp; binary little-endian numeric frames with length, channel validity and documented schema; reject unknown versions cleanly. Specify exact layout in implementation before coding. 30/60 Hz display selectable, source rate preserved separately. Client uses bounded ring buffers and requestAnimationFrame; no unbounded DOM updates. Same origin, no permissive CORS; validate Origin and Host, require pairing/session credential for LAN access, no anonymous mutating endpoints, no internet exposure. Remote control disabled by default; local administrator config only. Plain HTTP on trusted LAN is not encrypted; document risk and optional TLS. No UPnP.

## Persistence
SQLite WAL for catalog, schema versions, session/lap IDs, chunk index and settings; Zstd compressed immutable chunks with version, time bounds, counts, checksums and channel dictionary. Write temporary file then atomic rename and transactional index; reconcile orphans under the single-writer store lock (at open and before each import; see `docs/STORAGE.md`). Readers use read-only handles and never take the lock. Recover from truncated data without silent corruption. Retention configurable; never delete imported originals. Export portable manifest and data. Avoid storing secrets in logs. Disk full must stop recording visibly while live view remains available. Do not implement speculative custom compression before benchmark.

## Windows boundary
First use normal user-session background process; service optional after native test. Named shared memory may be session-local; verify mapping names, permissions, sizes, layout and version against installed build. Read-only mapping, no injection. If needed, service hosts storage/server and user-session collector sends framed data through ACL-restricted named pipe (authenticate user, bound payload, reject incompatible versions). Same executable subcommands; no LocalSystem unless justified; installation/firewall changes explicit. Native code isolated behind cfg(windows); fake source under Linux. Service must not claim live status until collector handshake and fresh samples.

## Observability and resource controls
Structured logs (no full raw frames), health includes source state, last sample age, update rate, gaps, queue depth, client count, disk state. CPU/RSS and disk budgets measured against named hardware and baseline. Default test concurrency conservative on think3; no long soak by default. Offline runtime; dependency fetching allowed only at build time. No external runtime CDNs.
