# Reference Engine — architecture proposal for SPEC-003B

Status: **proposal** from SPEC-003A research, 2026-12-11. Nothing here is
implemented. Contract changes (protocol, storage schema, widget registry)
need an ADR and owner approval before implementation (AGENTS.md).

Inputs: `docs/research/LAP-BOUNDARIES.md`, `SESSION-OVERLAP.md`,
`REFERENCE-ALIGNMENT.md`, `TELEMETRY-SEMANTICS.md`, evidence
`docs/evidence/SPEC-003A.md`.

## 1. Scope recommendation for SPEC-003B

In scope (supported by the research):
1. Recording relations and families (`overlap-1`), owner override,
   statistics on family representatives.
2. Interval extraction and classification (`laps-1`): markers, edge
   crossings, resets, heading/distance consistency, five confidence levels.
3. Derived odometer (`odometer-1`): gap-aware trapezoid on native SPEED with
   unknown spans.
4. Curvature anchors and anchored alignment (`align-1`) with normalized and
   distance fallbacks, per-sample provenance and uncertainty.
5. Reference store: versioned references built from `consistent` intervals,
   per car and layout identity.
6. Metrics (`metrics-1`): delta and speed delta at matched progress, segment
   times, corner events (brake onset/release, throttle reapplication, full
   throttle, minimum speed) with documented thresholds and hysteresis.
7. One engine for offline comparison and replay, driven by the existing
   replay hub.
8. Protocol v2 additions and a `reference.*` widget family.

Out of scope (not supported or not needed):
- DTW, dead reckoning and any speed- or pedal-based alignment.
- PB detection (no `verified` interval exists; keep the level, leave it
  empty until an independent source exists).
- Bridge-to-Gantry and other split timing (no markers).
- Closed-circuit specifics beyond what synthetic tests cover (no real data).
- Unit/sign corrections as verified facts (keep them as caveats; SPEC-004).

## 2. Components

All algorithms go into a new pure crate `telemetry-analysis` (already
planned in ARCHITECTURE.md): no I/O, no async, no adapter dependencies,
deterministic, bounded allocations.

```
telemetry-core        ChannelDescriptor, Provenance::Derived{algorithm, version, inputs}
telemetry-analysis    relations | intervals | odometer | anchors | align | metrics   (pure)
telemetry-storage     tables: relation, family, interval, reference, derived_cache
telemetry-server      reference service (build, select, compare) + hub integration
web                   reference.delta (activated), reference.trace, reference.events, reference.select
```

Data flow (offline and replay share it):

```
session samples (native) ──► intervals (laps-1) ──► odometer (odometer-1)
                                             │
                     reference (stored) ◄────┘
current samples ──► odometer ──► anchor map vs reference (align-1) ──► u(t)
                                                              │
                         metrics-1 (delta, speed delta, events, segment times)
```

## 3. Identity and versioning

| Object | Identity | Contents |
|---|---|---|
| Recording | SHA-256 of the LD file (existing) | unchanged |
| Family | sorted member hashes + rule version | representative, owner override |
| Layout | `layout_key` = (simulator, venue string, layout label, layout source) | `layout source` ∈ {`import-folder`, `owner`, `native`}; venue strings alone never identify a layout (TELEMETRY-SEMANTICS §7) |
| Interval | (recording, start boundary, end boundary, `laps-1`) | boundary provenance per end: `ldx` (raw value, resolution), `file-start`/`file-end` (inferred, bias note), `edge`; class and reasons |
| Reference | content hash of (interval id, odometer/anchor versions, channel set) + monotonically increasing `reference_version` per (car, layout) | derived arrays, anchors, provenance, creation time, owner label |
| Derived cache entry | (input hashes, algorithm, version, parameters) | any cached array; invalid when any key part changes |

Every derived value carries `Provenance::Derived { algorithm, version,
inputs }` (constraint D8). Changing a threshold or rule bumps the version;
the cache key changes and old results are recomputed lazily, never mixed.

## 4. Reference model

A reference is built only from an interval of level `consistent` or
`verified`, or explicitly as a `partial` reference (segment comparison
only). It stores:

| Array | Size for a 20.7 km lap | Notes |
|---|---|---|
| native samples of the comparison channels (SPEED, pedals, steer, ROTY, G, GEAR) within the interval | ≈ 0.6 MiB (f32) | no resampling; time relative to the start boundary |
| odometer at SPEED timestamps | 26 k × f64 = 0.2 MiB | monotonic, unknown spans listed |
| curvature grid (2 m) | 10.4 k × f32 = 40 KiB | for anchor matching |
| anchors (position, sign, local shape) | ≈ 100 × small | ≈ 10 KiB including ±150 m shape windows |
| metadata | car, layout_key, conditions known/unknown, fuel, air/road temperature, constant setup channels | |

Measured in research (Python): 1.6 MiB float64 arrays, 3.9 MiB peak while
building. Budget proposal: **≤ 2 MiB per loaded reference**, at most 4
loaded references per comparison (multiple overlays) → ≤ 8 MiB, plus the
existing replay ring.

Multiple references: a comparison has one primary reference (delta) and up
to three overlays (traces only). Each is aligned independently to the
current lap; overlays never chain through the primary.

## 5. Alignment engine (`align-1`)

- Offline: compute anchors of both laps, match (correlation ≥ 0.9, spacing
  check max(15 m, 2 %)), build the piecewise-linear map. 75 ms per pair in
  Python; expected well below that natively.
- Replay/live: the current lap's anchors appear only after a corner is
  complete (≈ 150 m after the apex for the shape window). Between anchors
  the map extrapolates **nothing**: it uses unit slope from the last matched
  anchor (the `distance` fallback) and marks the samples `provisional`; when
  the next anchor is matched, the provisional segment is re-mapped and the
  client receives a correction (bounded: one segment). Lookup per sample is
  two binary searches (Python 6.6 µs; budget at 60 Hz is 16.7 ms).
- Per-sample output: `u` (reference odometer), `delta`, `quality` ∈
  {`anchored`, `provisional`, `normalized`, `distance-only`, `unavailable`},
  and an uncertainty in metres (from anchor distance; research LOAO RMS 2.4
  to 4.0 m, p95 up to 8.4 m at doubled spacing).
- Refusals: reset, unbridged gap > 1 s (bridged ≤ 1 s with unknown span),
  reverse gear, different `layout_key`, interval below `consistent` unless
  partial comparison was chosen. The UI shows the reason.

## 6. Metrics (`metrics-1`)

Exactly the definitions of REFERENCE-ALIGNMENT §5.1, versioned. Temporal
and per-segment metrics are always available; spatial differences carry the
local alignment uncertainty and are reported as "within uncertainty" below
2 × that value.

## 7. Storage

New tables in the SQLite catalog (migration 1 → 2, an ADR item):
`relation(a, b, kind, overlap_s, offset_s, rule_version)`,
`family(id, representative, override)`,
`interval(id, recording, t0_ns, t1_ns, src0, src1, res0_ns, res1_ns, class, reasons_json, rule_version)`,
`reference(id, version, car, layout_key, interval_id, status, created)`,
`derived_cache(key, algorithm, version, inputs_hash, chunk_ref, bytes)`.
Derived arrays go into the existing checksummed chunk files (new chunk
kind), so the stored native samples stay immutable. Cache size bound and
LRU eviction (proposal: 256 MiB default). Import computes relations and
intervals once; references are built on demand.

## 8. Server and protocol (proposal for protocol v2)

- Catalog item gains `family {id, representative, relation}` and
  `intervals [{id, class, reasons, t0_ns, t1_ns, boundary_provenance}]`
  (replacing `laps`/`uncertain_laps`; v1 fields kept for one version).
- `GET /api/v2/references?car=&layout=`; `POST /api/v2/references`
  (operator: create from interval); `DELETE` marks a reference retired, never
  deletes samples.
- `POST /api/v2/compare {session_id, interval_id | live, reference_ids[]}`
  returns a comparison id bound to the current replay **epoch**; results
  for a stale epoch are dropped (same rule as replay commands).
- WebSocket: a new message type `comparison` (text or binary frame) carrying
  per-sample `u`, `delta`, `quality` at the fan-out cadence with real
  samples (decimation rules of SPEC-002 apply: extremes and invalid markers
  kept), and `anchor_update` corrections. Seek or select → new epoch →
  the engine resets the current-lap state.
- Same engine object for offline (whole interval at once) and replay
  (incremental); the offline result must equal the final replay result
  (gate proposal).

## 9. Widgets (registry additions)

| Type | Purpose |
|---|---|
| `reference.delta` | activated: delta number + quality + uncertainty; "unavailable" with reason when refused |
| `reference.trace` | 1 to 4 channels against reference odometer, primary + overlays, shared cursor, gaps shown, provisional segments drawn differently |
| `reference.events` | per corner segment: brake onset/release, throttle, minimum speed, segment time, differences with uncertainty |
| `reference.select` | choose primary/overlay references, shows class, provenance, conditions known/unknown |

## 10. Future native position

An adapter that provides a verified track position (SPEC-005) plugs in as a
`ProgressSource` with provenance `measured`. The engine then uses it
directly (alignment level `position`) and keeps anchored alignment only as
a cross-check. Nothing in the reference model assumes that position is
derived; `u` is "reference progress" with a source tag.

## 11. Constraints kept

No LLM, cloud service or external runtime dependency. No global resampling;
native samples are the only stored samples. Research code in `research/` is
not imported by the product; SPEC-003B re-implements the chosen algorithms
in Rust with its own tests, using the research results as reference values
(synthetic fixtures and expected tolerances).

## 12. Gate proposals for SPEC-003B (refining R01 to R05)

- R01: identical lap delta 0 (< 1 ms); synthetic time offset and phase
  recovered (< 0.5 m); sign test; anchored synthetic S07 RMS < 1 m.
- R02: synthetic gaps, resets, reverse, partial, invalid boundary: refusal
  or provisional output exactly as specified; event differences of S03
  preserved within 2 m; `dtw_speed`-style erasure impossible by design (no
  speed-based alignment).
- R03: the six consistent BMW laps: anchors ≥ 60 per pair, LOAO RMS ≤ 5 m,
  normalized-vs-anchored RMS ≤ 6 m, offline result = replay result; timing
  stays "unverified" (no independent source).
- R04: as SPEC-003 (multi-reference, shared cursor, gaps shown).
- R05: 60 Hz replay with 4 references on think3: lookup and comparison
  frames within the existing hub budget; ≤ 2 MiB per reference; cache bound
  enforced.
