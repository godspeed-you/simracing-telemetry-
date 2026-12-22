# SPEC-003B evidence — reference engine and comparison (v0.0.3)

Status: **accepted.** The owner accepted CR-012 – CR-018, EX-001 (R03
PARTIAL), EX-002 and the 1x correction bursts (CR-014) on 2026-12-17 and
approved publication of the replay-only pre-release v0.0.3 after the CR-019
pre-publication check (§13). §1-§11 record the first candidate (`2d78642`)
as reviewed; §12 the final phase; §13 CR-019 and the final verification.
Release facts (merge, tag, assets) are recorded in `STATE.md` and
`HISTORY.md`.

Branch: `spec-003/reference-engine`, created from the reviewed SPEC-003A
research commit `b591f7e`. The owner accepted SPEC-003A (A01-A08 as
completed research; "this acceptance does not imply validation of
real-world track position, lap boundaries or timing") and authorized
SPEC-003B with the revision-2 overlay (owner decisions 1-6 in
`prompts/IMPLEMENT-003B.md`). Candidate commit and CI run: §10.

Legend: **PASS** verified by the named test or command with the recorded
result; **FAIL** does not meet the requirement (stated, not relaxed);
**PARTIAL** part verified, rest listed; **DEFERRED** out of scope with the
owner's approval; **BLOCKED** cannot be verified here. A green CI run alone
is not counted.

Synthetic results are accuracy against exact ground truth on a synthetic
model; they do not verify real track position. Real-data results are
consistency checks without ground truth.

## 1. Host, inputs, rule versions

| Item | Value |
|---|---|
| Host | think3: Intel i7-6600U (2 cores / 4 threads), 19 GiB RAM, Linux 7.0.0-44 |
| Toolchain | rustc 1.94.0; Node 22.24.0; Playwright 1.65.2 Chromium headless shell |
| Build | `SIMTEL_REQUIRE_WEB=1 cargo build --release -p telemetry-cli -j4` |
| Resource policy | at most 4 build jobs; private SPEC-003B data (stores, logs, bench, soak) 1.3 GiB outside the repository; no sudo, no system changes |
| Rule versions | `odometer-1`, `curvature-1`, `anchors-1` (incl. amendment 1, §3.1), `align-1`, `laps-1`, `overlap-1`, `metrics-1`, `roles-1`; reference identity `ref-identity-1`; report `simtel-comparison-1`; catalog 2; protocol 2 + 1 |

Synthetic fixtures (public, deterministic): `simtel synth-ld --profile
laps` (four laps of a 5,217.5 m synthetic circuit with LDX markers, the
research perturbations in lap 2, slower corners in lap 3, a respawn in lap
4; session `s-942a377b70c34a33`) and `--profile laps-alt` (four further
laps, other lines and noise). Research tracks: `make_track(true, 2, 12,
300)` (5,217.5 m) and `make_track(true, 7, 40, 330)` (17,127.5 m); the
Rust port of the research model generates different tracks than the
Python model (6.7 / 22.4 km), so numbers are not compared one to one.

Real inputs (private, never committed or uploaded): the owner's 66 MoTeC
files (42 non-empty) from `MoTec.7z`, imported with folder layout evidence
into a private store. Only session IDs (hash prefixes) and aggregates
appear here; file names, paths and personal metadata are withheld.

## 2. Commands (candidate)

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | clean |
| `cargo test --workspace --locked` | all passed (§10 counts) |
| `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps --locked` | clean |
| `cargo deny check` (local, offline) | bans, licenses, sources ok; no new third-party crate |
| `npm run check`, `npm run lint`, `npm test`, `npm run build` (web) | clean; 79 vitest tests |
| `npx playwright test --project chromium` | §8 |
| `research: python -m unittest discover -s tests` (numpy 2.4.6, venv) | 28 tests OK (CI job `research`) |
| `SIMTEL_V002_BIN=<released v0.0.2 binary> cargo test -p telemetry-storage --test migration` | 9 passed incl. legacy refusal |
| `SIMTEL_R03_STORE=<private store> cargo test --release -p telemetry-reference --test r03_real -- --nocapture` | §5 |

## 3. Design deviations recorded for the review

### 3.1 ADR-0006 amendment 1: localization guard

A generated-track sweep (199 closed tracks, S07 settings) found anchored
errors of 17.7 m and 24.4 m with the accepted parameters: on a long
constant-radius arc (about 570 m) the ±150 m correlation window is
featureless and the refinement slid 38 m. A refinement whose correlation
peak is flat (any shift >= 10 m away within 0.002 of the best) or at the
edge of the ±40 m range is now rejected. After the guard the worst
anchored error over the 199 tracks is 3.10 m (worst RMS 1.18 m); the R01
fixture results are unchanged. An evaluated alternative (keep the centroid
pair for flat peaks, `loc_centroid_fallback`, default off) gave 3.45 m /
1.26 m on the sweep and no change on the real pairs (the flat windows also
fail the 0.9 correlation at zero shift). Details: ADR-0006 amendment 1.

### 3.2 Offline fold per run

On the real corpus an interval ending at a boundary that coincides with a
SPEED sample (file-end boundaries) lost its final point to the next run's
start point in the fold, so the offline interval delta read 0. Offline
results now fold only the interval's run; a regression test covers it.

### 3.3 Relation and statistics pool

Layout statistics (limiter speed, median closed distance) use family
representatives (ADR-0005 §4); the research pooled every closed candidate
including duplicates. On the corpus the median is 20,705.8 m (research
20,710.4 m); no class changes.

### 3.4 Prefix rebuild memory (found by the first 30-minute soak)

The first soak (fixed build in §7) failed its RSS criterion: 148.8 MiB at
the end of the warm-up, 377.1 MiB after 30 minutes, stepping up at seeks,
selection changes and session switches. Cause: the prefix rebuild
collected every emitted point and correction of up to 1,200 s of replay
for four references (several hundred MB transiently) before folding it,
and the allocator kept the high-water mark. Fixed: the prefix is streamed
in 2 s chunks straight into the bounded history, history points are
stored compactly (48 instead of about 120 bytes) and the history buffers
are reused across rebuilds. A targeted stress run (seek every 5 s,
selection change every 15 s, 60 rebuilds in 4 min, real session, 4
references): peak RSS 205.6 MiB before, 148.3 MiB after chunking, 131.2
MiB after the compact history (plateau 121-128 MiB). A rebuild holds the
hub lock for up to 153 ms on the longest prefixes (seeks only).

### 3.5 Allocator retention (found by the second 30-minute soak)

The second soak (chunked rebuild, compact history) still failed: 149.8
MiB after the warm-up, 236.0 MiB final, 259.0 MiB maximum (limit 172.3).
RSS stepped up at selection changes and session switches and levelled off
at 230-255 MiB after about 15 minutes. Targeted stress runs did not show
growth in the live data: API polling (references and analysis every 2 s,
3 min) +3 MiB; session switch every 15 s for 4 min oscillating between 66
and 117 MiB. The cause is glibc retaining freed memory: large, short-lived
buffers (reference preparation, prefix rebuilds) are freed on different
blocking workers, so they stay in per-thread arenas, and glibc raises its
mmap threshold after large frees. Same harness, 13 minutes, same store and
4 references:

| Allocator setting | start | after 5 min warm-up | final | max after warm-up |
|---|---|---|---|---|
| glibc default (second soak, values up to 13 min) | 106.4 | 149.8 | 232.9 | 232.9 |
| `MALLOC_MMAP_THRESHOLD_=131072` | 103.4 | 125.0 | 154.4 | 157.0 |
| `MALLOC_ARENA_MAX=2` + `MALLOC_MMAP_THRESHOLD_=131072` | 104.6 | 123.9 | 131.4 | 140.1 |
| mimalloc 0.1.52 as global allocator | 152.9 | 161.5 | 182.9 | 220.4 |

(MiB.) mimalloc was rejected (higher baseline and peaks). With the two
glibc parameters alone, the third 30-minute soak still missed the target
narrowly (warm-up 117.4, final 143.0, limit 137.4 MiB): RSS no longer
stepped up for good but drifted between 127 and 143 MiB, consistent with
freed chunks inside the arenas not being returned (the trim below removed
the drift). Fix in the candidate
(`crates/telemetry-server/src/memory.rs`, Linux glibc only, reviewed FFI):
`simtel serve` sets `M_MMAP_THRESHOLD` = 128 KiB and `M_ARENA_MAX` = 2 with
`mallopt` before its runtime starts (operator environment variables of the
same name take precedence), and calls `malloc_trim(0)` on the blocking
worker after every comparison reload (selection change, session switch),
outside the hub lock. The fourth soak (§7) met the target. Windows keeps its
system heap; its retention behaviour was not measured (§11).

Two further changes from the same investigation: the
comparison installation after a session switch runs on a blocking worker
together with the preparation (it rebuilds the prefix), and reference
validation for the server and `/api/v2/references` reads catalog metadata
once for all references instead of loading the session data per reference
(API latency median 727 to 241 ms in the polling stress run).

## 4. Gates R01-R10

| Gate | Disposition | Evidence |
|---|---|---|
| R01 Numerical correctness | **PASS** | §4.1 |
| R02 Failure modes | **PASS** | §4.2 |
| R03 Real corpus | **PARTIAL** (anchor-count sub-target FAIL on 1 of 15 pairs) | §5 |
| R04 UI and report | **PASS** (Chromium; WebKit smoke in CI) | §8 |
| R05 Performance | **PASS** with one recorded exceedance at 10x (bandwidth) | §6, §7 |
| R06 Causality | **PASS** | §4.3 |
| R07 Data lifecycle | **PASS** | §4.4 |
| R08 Protocol/security | **PASS** | §4.5 |
| R09 Semantic integrity | **PASS** | §4.6 |
| R10 Engineering | **PASS** (Linux and Windows CI green, CI run 49955561484; final candidate §12.13) | §9, §10, §12.11 |
| R11 Simplified pairing | **PASS** | §12.7 |
| R12 Track geometry and positions | **PASS** (synthetic scope) | §12.8 |

### 4.1 R01 numerical correctness (`crates/telemetry-analysis/tests/r01_numerical.rs`)

| Check | Result |
|---|---|
| Identical interval: max |delta| over anchored points | 7.1e-15 s (6,014 points, 5.2 km track); 2.7e-15 s (19,566 points, 17.1 km) — limit 1 ms |
| Known offsets and sign (slower corners): final delta vs true lap-time difference | 0.7428 vs 0.7428 s; 0.9096 vs 0.9096 s; delta error along the lap RMS < 0.0001 s, max <= 0.0001 s; swapped roles give the negated value |
| S07 combined realistic, anchored RMS / max | 0.610 / 1.520 m (11/12 anchors); 0.629 / 1.424 m (39/40) — limit RMS < 1 m |
| S02 phase recovery, max error (three offset/phase pairs) | <= 0.0017 m — limit 0.5 m |
| Native interpolation and precision | odometer: trapezoid between native SPEED samples (step <= 0.1 s, bridge <= 1 s flagged); reference lookups linear between native reference samples; arithmetic in f64, results checked finite; wire floats f32 (documented in PROTOCOL-003) |

### 4.2 R02 failure modes (`tests/r02_failure_modes.rs`, `tests/intervals.rs`, service and server tests)

| Case | Result |
|---|---|
| Different/variable rates (50/10 Hz vs 60/20 Hz) | S07 anchored RMS 0.604 / 0.645 m, coverage 1.0 |
| Missing yaw | no anchors; live provisional output never beyond the 300 m horizon; beyond it unavailable |
| Repeated (conflicting) timestamps | rejected and counted; final result bit-identical to the clean run |
| Invalid units | roles refuse unaccepted source units with a reason (`roles::resolve`); the comparison then refuses (no SPEED) |
| Reverse gear, fuel reset (respawn) | run breaks with `reverse` / `reset`; nothing after the break is available until the next comparable boundary; no end pair |
| Stationary current (15 s stop) | final delta 15.000 s; anchored RMS 0.128 m |
| Stationary reference (10 s stop) | `time_at` on the plateau returns `reference_stationary` (delta withheld); delta across the plateau drops by 10.000 s |
| Gaps | 3 s gap: run break `gap`, then unavailable; 0.8 s gap: bridged, flagged on 1 point, anchored RMS 0.020 m |
| Sparse anchors (2.4 km straight) | 3,493 live points unavailable beyond the horizon; max provisional scale 12.0 m; corrections <= 2,678 points; final RMS 0.398 m |
| Repeated identical corners | max error 1.855 m (no wrong association) |
| Off-track / pit-lane-like detour (+60 m) | 5 rejections; worst anchored error 0.00 m |
| Partial recording (60 %), invalid end 60 m early | no end pair; nothing anchored beyond the horizon after the last pair |
| Timing-domain, layout, car, direction, simulator mismatch | each refused with its reason (`compatibility_refuses_…`); layout re-assignment orphans references (`import_index_classify_reference_compare_report`) |
| S03 event differences | worst error 0.001 m (5.2 km) and 0.002 m (17.1 km) over 55 / 185 compared events; all perturbed events (> 10 m) directional — limit 2 m |
| Wrong 80 m association, negative control | research negative-control parameters (plateau locator, correlation 0.8, no guards) on generated tracks 66 and 152: max 93.0 / 81.9 m; accepted parameters 1.87 / 2.79 m |
| Held-out tracks (never used for tuning) | 9.2 km: RMS 0.549 m; 10.2 km: 0.726 m; 8.4 km point-to-point: 0.744 m; sweep of 30 tracks (seeds 200-229): worst RMS 1.170 m, worst max 2.937 m |
| Interval classes | consistent laps, interrupted respawn lap, partial/inconsistent edges, reverse, gaps, < 3 closed candidates fail closed; `verified` never produced |

### 4.3 R06 causality (`tests/r06_causality.rs`, server `tests/comparison.rs`)

| Check | Result |
|---|---|
| Prefix invariance: altered future (speed x1.07, mirrored yaw, fuel reset 2 s later, end boundary moved) at 11 cut points, two references | every event emitted up to the cut identical; no point beyond the cut |
| Leaky-driver negative control (0.5 s lookahead) | detected at 11/11 cuts |
| First-anchor / confirmation delay | 194.1-201.9 m after the anchor (never at the apex) |
| Provisional range | live provisional scale <= 3 + 0.03 x 300 m |
| Revisions | strictly +1 per slot and run, <= 4,096 points, inside their run; never across a reset |
| Offline = final replay | final points equal an independent recomputation from the final pairs (max |du| 0.0); server engine advanced in 16.7 ms, 333 ms and 1.7 s clock steps gives bit-identical u and delta to the offline comparison on the common domain |
| 0.1x / 1x / 10x, pause | chunking the stream at 1.67 ms, 16.7 ms and 167 ms of source time per tick with empty pause calls: identical events |
| Seek | rebuild from the run start (prefix) gives the continuous run's later events exactly; server: after a seek, `comparison_state` then `comparison_snapshot` (> 100 prefix points, none after the target) then frames of the new epoch, nothing stale after the new state |
| Stale / duplicate / reordered corrections | ignored by the fold (Rust) and the client store (TypeScript) |
| Overlays independent | 4-reference comparator slot k equals the single-reference run |
| Reconnect | a (re)connecting v2 client receives state + snapshots before frames (`negotiation_v1_unchanged_and_v2_comparison_stream`) |

### 4.4 R07 data lifecycle (`crates/telemetry-storage/tests/migration.rs`, service tests)

Fixture: a real catalog-1 store written by the **released v0.0.2
binary** (sha256 `b99127d4…`) from synthetic data (two-file exception in
`.gitignore`; provenance in the fixture README).

| Check | Result |
|---|---|
| v1 refused for writing, compatibility reads | `NeedsMigration` naming `simtel migrate`; list/load/verify work read-only; v2 calls `NotMigrated`; no row or file changes |
| Interrupted migration | fault before commit: still v1, no v2 table; re-run migrates |
| Idempotence, backup, raw data | `already_current`; backup restores as v1 with identical rows; v1 rows and the data file SHA-256 unchanged |
| Writer lock / readers | migration waits for the lock (`Locked` after the timeout); an open compatibility reader keeps reading |
| Old writer | released v0.0.2 `import` and `list` refuse ("catalog version 2"), catalog SHA-256 unchanged |
| Identity, invalidation | deterministic reference IDs; re-creation idempotent; layout re-assignment orphans with "identity inputs changed: layout"; per car/layout versions |
| Cache | checksummed, version/key checked, LRU bound respected, corruption detected and replaced, clear removes cache files only; offline payload identical cold vs warm (real data) |
| Duplicates, overlap, overrides | partial overlap found (12,201 samples), family representative = longest member, split/undo audited; re-import from a folder adds folder evidence once |

### 4.5 R08 protocol and security (server `tests/comparison.rs`, existing SPEC-002 suite)

Negotiation [2, 1]; v1 client unchanged (version-1 frames, no comparison
messages); comparison on protocol 1 closes 4400; v2 frames version 2;
comparison frames <= 16 points per slot and of the announced generation;
correction revisions increase. LAN: anonymous v2 access 401; viewer reads,
no mutations (403); operator needs CSRF; stale selection epoch 409; layout
assignment needs `confirm`; malformed/malicious bodies (path-like IDs,
bad interval keys, empty or > 4 references, unknown fields) 400;
concurrent offline comparisons limited (`[429, 429, 200, 429]`); responses
contain no paths or file names; retire and selection appear in the audit
log. Golden v2 vectors decode identically in Rust and TypeScript, invalid
vectors are rejected with the same error codes. All SPEC-002 server tests
pass unchanged (security, slow clients, shutdown bound, closing
handshake); Windows CI runs them.

### 4.6 R09 semantic integrity

No PB, valid-lap or Bridge-to-Gantry wording (formatter test and e2e text
checks); `verified` never produced; every report carries caveats
("anchored … not a verified track position", "timing is unverified",
heuristic scales are not confidence intervals); G units: no conversion,
rule `acevo-motec-g-1` only for a user-asserted AC EVO simulator (server
test, e2e labels); all-zero surface temperatures flagged per channel and
session, not globally (server test); ABS/TC remain "intervention active"
(unchanged SPEC-002 labels); channel provenance and rule versions in every
report; formatter tests cover unselected, unavailable, stale, provisional,
anchored, normalized and distance-only states.

## 5. R03 real corpus (private data; aggregates only)

**Classification and deduplication — PASS (reproduces SPEC-003A).** All
66 files imported (42 non-empty indexed, 24 header-only `not-evaluated`).
Relations: 38 prefix and 2 identical-data pairs; 6 families with members
identical to the research; 27 unique-driving recordings. Over the 27
family representatives: 45 intervals — 6 consistent, 3 inconsistent, 21
interrupted, 15 partial — identical counts to the research, and the same
six consistent BMW intervals with identical distances (20,693.7-20,717.5
m) and durations (436.74-453.31 s). LAP_BEACON all zero. Layout evidence
from folder names: two layouts, agreed.

**15 pairs of the six consistent intervals** (`r03_real.rs`; targets are
consistency regression targets, not accuracy):

| Metric | Result | Target | Disposition |
|---|---|---|---|
| matched anchors per pair | 59-72 (median 65); **one pair 59** | >= 60 | **FAIL** (1/15) |
| leave-one-anchor-out RMS | 2.68-3.98 m (max of maxima 17.9 m) | <= 5 m | PASS (15/15) |
| normalized vs anchored RMS | 2.82-5.19 m | <= 6 m | PASS (15/15) |
| end pair / anchored coverage | accepted / 1.0000 in all pairs | — | — |
| interval delta = duration difference | all pairs within 0.05 s | — | PASS |
| loaded reference arrays (6 references: time, distance, speed, curvature, anchors, unknown spans, 5 role traces; `ReferenceLap::bytes`) | 1,337,400-1,386,528 B (1.28-1.32 MiB) | <= 2 MiB | PASS |

Research reference (`d_align_real.json`): anchors 63-77 (median 71), LOAO
RMS max 3.98 m, normalized-vs-anchored max 5.18 m. The causal engine
matches fewer anchors: candidate search at scale 1.0 (causal; research
used the offline length ratio), confirmation constraints, and the
localization guard rejecting 7-20 flat-peak matches per pair that the
research accepted. The failing pair (reference `6e572d0a…`, current
`6690a7b5…`) rejected 35 candidates (17 flat, 12 low correlation, 2
spacing, 4 window). The target is not relaxed; the rejected matches are
not accepted to reach it.

Live (causal) availability on the real pairs before correction: 33.6-38.1
% of the lap's points; engine cost 1.0-1.8 µs per current sample for a
full lap including corrections (max correction 3,115 points; none
truncated).

## 6. R05 performance (private real session `s-8f5e94f2564d4b48`, 2,293 s, 78 channels; release build)

### Server fan-out, 3 healthy + 1 slow client, 60 s after 3 s warm-up

Final candidate binary (allocator settings of §3.5), 2026-12-17 02:05-02:11.
The first measurement on the pre-fix binary is kept privately; it differed
only in memory (RSS max 92.3 / 103.9 / 103.8 / 103.8 / 121.2 MiB) and by up
to 2.6 percentage points CPU.

| Run | Server CPU (one core) | RSS max | fps / client | interval p95 | ingest→receive p95 | Mbit/s / client |
|---|---|---|---|---|---|---|
| baseline, no selection, v1 clients, Drive 60 Hz | 10.71 % | 86.0 MiB | 60.0 | 17.9 ms | 17.3 ms | 0.086 |
| 4 references, v2 + comparison, Drive 60 Hz | 12.09 % | 98.2 MiB | 60.02 | 18.1 ms | 17.3 ms | 0.177 (comparison 0.091) |
| 4 references, Engineer 60 Hz | 12.36 % | 98.3 MiB | 60.0 | 18.2 ms | 18.5 ms | 0.577 |
| 4 references, Drive 30 Hz | 10.66 % | 98.1 MiB | 30.01 | 34.7 ms | 34.0 ms | 0.133 |
| 4 references, Engineer 60 Hz, **10x** | 29.62 % | 105.3 MiB | 60.0 | 18.2 ms | 19.0 ms | **4.384** (comparison 1.93) |

Idle server 0.5 % CPU, 8.0 MiB. Slow clients isolated (no error);
shutdown 0.015-0.032 s, exit 0. Comparison engine at 10x: 249
corrections in 60 s (largest 3,116 points, thinned to <= 1,024 on the
wire), 1.36 s engine time over 50,578 advances; rebuilds <= 22 µs.

Assessment: CPU <= 50 % of one core, RSS <= 150 MiB, p95 latency <= 100
ms and >= 50 fps hold in every run. The incremental cost of four
references at 1x is +1.4 % CPU, +12.2 MiB RSS, +0.091 Mbit/s per client.
**Recorded exceedance:** at 10x the per-client bandwidth is 4.4 Mbit/s
(above the SPEC-002 "typical" 1 Mbit/s, which refers to 1x; SPEC-002's own
10x Engineer run was also above it); the comparison share at 10x is 1.93
Mbit/s, dominated by corrections. Caveat: the first 60 s of this session
contain no accepted anchor at 1x, so the 1x runs carry no corrections; the
10x runs and the soak (seeks across the session) do.

### Browser (headless Chromium, 60 Hz subscription, 60 s after 5 s warm-up)

Final candidate build (dashboard and release binary of the commit in §10),
4 references selected, `scripts/bench-browser.mjs`, 2026-12-17.

| Run | fps | frame p95 | long frames (> 50 ms) | ingest→render p50 / p95 | JS heap at end |
|---|---|---|---|---|---|
| Compare 1280×800, 1x | 60.0 | 16.7 ms | 0 | 27.5 / 29.7 ms | 25.5 MB |
| Compare 1920×1080, 1x | 60.0 | 16.7 ms | 0 | 29.1 / 32.4 ms | 5.3 MB |
| Compare 1920×1080, 10x | 58.4 | 16.8 ms | 0 | 17.7 / 34.6 ms | 33.6 MB |
| Drive 1280×800, 10x | 60.0 | 16.8 ms | 0 | 24.2 / 25.2 ms | 32.8 MB |

All runs: 0 sequence gaps, 0 reconnects, 0 page errors. Targets (>= 50
fps, p95 ingest→render <= 100 ms) are met.

The first 10x Compare run reached only 29.5 fps (89 long frames): the
trace widget scanned the whole run history, copied it per revised span
and stroked every segment separately each frame. Fixed (window-bounded
scan, binary search, one path per style run); the first measurement after
the fix was 58.9 fps.

### Offline and reference timings (CLI, release, real data)

| Operation | Time |
|---|---|
| reference create (cache cold, incl. classification of the layout's representatives) | 0.49 s |
| reference create (facts cached) | 0.14 s |
| offline comparison + export of a 453 s interval against 4 references, cache cold / warm | 1.68 / 1.19 s (payloads identical); outputs 0.69 MB JSON, 11.9 MB CSV traces, 0.14 MB CSV events |
| `intervals` (all 66 sessions, warm) | 0.40 s |
| `reference validate` (6 references) | 0.86 s |
| `analyze` (index + facts, all 66 sessions) | 42.4 s |
| reference arrays per ~20.7 km lap | 1.28-1.32 MiB (§5) |

## 7. Soak (30 min)

**Build:** release binary of the candidate code with the allocator settings
of §3.5 and the dashboard rebuilt from the candidate sources
(`SIMTEL_REQUIRE_WEB=1`). Local, think3, 2026-12-17 01:34-02:05, 30.5 min.
Real session `s-8f5e94f2564d4b48`, private v2 store with four selected
references (the R05 set).

```text
python3 scripts/soak-serve.py --bin target/release/simtel --store <private store> \
    --session s-8f5e94f2564d4b48 --minutes 30 --warmup-minutes 5 \
    --import-ld <second real LD> --comparison --refs <4 reference ids> \
    --json <private>/soak-serve.json --url-file <private>
node scripts/soak-browser.mjs --url-file <private> --minutes 29 --json <private>/soak-browser.json
```

Both exit 0. Load during the run: 2 healthy WebSocket clients at 60 Hz (28
and 5 channels) with the comparison stream for the whole run; 1 slow
client (2 KiB receive buffer, never reads); 1 headless Chromium dashboard
at 1280×800 cycling Engineer → Analysis → Compare → a user copy every 30 s
and editing the user copy every 2 min; a churn client every minute (10 s,
alternately clean and abrupt close), 29 clients; a seek every 2 min (15);
a reference selection change every 3 min, alternating 4 and 3 references
(10); a CLI import of a second real recording while serving at 151 s; a
switch to that session and back every 5 min (6 pairs).

**Server** (sampled every second from `/proc`):

| Metric | Result | Target |
|---|---|---|
| RSS start / end of 5-min warm-up / final / max after warm-up | 103.4 / 119.9 / 123.9 / 128.3 MiB | final ≤ warm-up + max(20 MiB, 15 %) = 139.9 MiB: **met**; ≤ 150 MiB (R05): **met** |
| CPU, mean over the run | 7.55 % of one core | ≤ 50 %: **met** |
| Healthy clients | 109,361 and 109,363 frames, 59.68 fps, 0 frames replaced, reliable high-water 8, no error; comparison stream active, 495 corrections, 777/778 reliable messages | ≥ 90 % of 60 Hz: **met** |
| Slow client | dropped by the 5 s write timeout: `write_timeouts` 1, `slow_disconnects` 0 | counted |
| Churn clients | 29, 0 errors, ≥ 552 frames each | — |
| Seeks / selections / switches | 15 seeks accepted; 10 selections HTTP 200; 6 switches and 6 switch-backs, every request HTTP 200 | — |
| CLI import while serving | exit 0, 0.5 s; second session found by the running server | — |
| Control rejects / clients rejected / source reconnects / stop timeouts / incoming throttled | 0 / 0 / 0 / 0 / 0 | — |
| Shutdown | 0.067 s, exit 0 | ≤ 5 s: **met** |

**Browser** (headless Chromium, sampled every 30 s, 58 samples):

| Metric | Result |
|---|---|
| JS heap | 17.0 MB at warm-up end, max 36.2 MB after warm-up, 12.1 MB final; oscillates 8.9-36.2 MB with garbage collection, no upward trend |
| DOM nodes per profile (min-max) | Engineer 291, Analysis 269-458, Compare 146-173, user copy 298-306 |
| Rings / ring samples | at most 28 rings and 91,975 samples |
| Frames received | 104,047 in 1,743 s (59.7/s) |
| Layout edits | 14 of 14 saved; user profiles stayed at 1 |
| Reconnects / page errors / long frames (> 50 ms) | 0 / 0 / 6 |

Result: **PASS** (fourth run). Earlier runs on earlier candidate builds,
kept privately and summarised here because each changed the code:

| Run | Build difference | Warm-up / final / max (MiB) | Limit | Result |
|---|---|---|---|---|
| 1 | prefix rebuild collected the whole prefix | 148.8 / 377.1 / 377.1 | 171.1 | FAIL (§3.4) |
| 2 | chunked rebuild, compact history | 149.8 / 236.0 / 259.0 | 172.3 | FAIL (§3.5) |
| 3 | + glibc `mallopt` parameters | 117.4 / 143.0 / 143.1 | 137.4 | FAIL (§3.5) |
| 4 | + `malloc_trim` after comparison reloads | 119.9 / 123.9 / 128.3 | 139.9 | PASS |

The soak harness was corrected between run 3 and run 4: no churn client
starts in the last 15 s, and churn clients are joined before the server is
stopped (a 13-minute diagnostic run had reported one churn error from a
client still connected at shutdown).

## 8. Browser tests and screenshots

| Command (from `web/`) | Result |
|---|---|
| `npm run check` | 0 errors, 0 warnings (357 files) |
| `npm run lint` | exit 0 |
| `npx vitest run` | 79 passed (7 files) |
| `npm run build` | exit 0 |
| `npx playwright test --project=chromium --trace off` (debug binary, `SIMTEL_REQUIRE_WEB=1`) | 70 passed, 1 skipped (the private real-data spec without `SIMTEL_REAL_STORE`) |
| same, `tests/e2e/reference.spec.ts` only | 16 passed |
| `SIMTEL_REAL_STORE=<copy of the private R05 store> SIMTEL_REAL_SHOTS=<private> npx playwright test --project=chromium tests/e2e/real.spec.ts` | 1 passed (66 real sessions: catalog paging, operator controls, independent viewer, seek, freeze, presets, source switch) |

WebKit smoke runs in CI. The reference spec covers: the Compare preset
with a primary and three overlays (delta, traces, state badges, keyboard
access to the state details, the linked trace cursor), the offline event
table and its export round trip (JSON format, 4 slots, caveats, CSV
header, no paths or file names in the exports), partial inspection as a
separate comparison type with refusal reasons, migration of a legacy
profile with the v1 delta placeholder, an operator selection followed by
a viewer, G-G without the simulator assertion (source unit unconverted),
and Compare and Drive screenshots at 800×480, 1280×800, 1920×1080,
2560×1440 and 480×800 portrait, DPR 1 and 2.

Found by reviewing the screenshots and the private real-data run, fixed
before the numbers above:
* The delta widget let its overlay rows be pushed out of the widget by the
  primary value (third overlay cut at 1280×800 in Compare and at 800×480
  in Drive with the control strip open). Overlay rows now keep their
  height, the primary value scales down, and short widgets show the
  overlays on one line (provisional values italic, unavailable ones a dash).
* The interval table's "Why" column was squeezed out of the narrow
  References sidebar; the reason is now a full-width line under each
  interval.
* The private real-data spec assumed every session fits on one catalog page
  (SPEC-002 store: 2 sessions; now 66, paged at 50) and selected "the first
  other session". It now pages through the catalog and selects sessions by
  id (`data-session-id` on catalog items).

Screenshots: `docs/evidence/screenshots/spec-003b/` (21 PNG, synthetic
`laps` / `laps-alt` sessions, Chromium, curated losslessly with
`scripts/curate-screenshots.py`). Real-data screenshots stay private.

## 9. Privacy, license and security review

**Privacy audit** (private script, real `/usr/bin/grep -a`, private pattern
list of the owner's names, file-name fragments, dates and paths; prints
counts and hit locations only), run on `91da78d` before the push:

| Scope | Result |
|---|---|
| full patch history `b591f7e..HEAD`, binary included, with commit metadata | 26 matching lines: commit author/committer lines (owner identity, as on every commit since SPEC-001) and two lines naming the archive `MoTec.7z` (public since SPEC-001) |
| raw bytes of every tracked file at HEAD | 20 matching lines, all `MoTec.7z` or the private input directory name `.simracing-inputs` (both public since SPEC-001/SPEC-003A) |
| tracked file names | 0 |
| absolute home paths in tracked files | 0 |
| tracked files > 1 MiB added on the branch | 0 |
| diff of the last two commits against LD file-name fragments, dates, user and e-mail strings | 0 |
| PNG metadata of the 21 curated screenshots | no text chunks |

No LD/LDX file, real-data screenshot, private store or benchmark output is
tracked. Exports and API responses carry no paths or source file names
(tests in §4.5 and the e2e export check).

**Licenses:** `cargo deny check` passes locally (offline) and in CI; no
new third-party crate (libc was already a dependency; the server now uses
it on Linux glibc). mimalloc was evaluated and not adopted (§3.5). The web
license check runs in the CI `web` job; lightningcss stays a build-only
MPL exception (unchanged).

**Security review** of `b591f7e..HEAD` (read-only, independent pass over
the code, not the design documents): no finding met the reporting bar.
Checked: every mutating `/api/v2` route goes through the same operator
check as v1 commands (control enabled, session cookie + CSRF, operator
role, command token); read routes use the viewer check; the offline
compare/export POSTs need session + CSRF when pairing is required; all SQL
in catalog v2 is parameterized (the one formatted statement takes a fixed
clause); derived-cache file names are 64-hex SHA-256 keys validated on
read and write; request ids, interval keys, layout slugs and family
operations are validated before use and no user value reaches a
filesystem path; exports have no `Content-Disposition` (file names are
chosen in the browser); store errors are redacted; the new widgets use no
raw-HTML sinks. Noted, not exploitable: body validation and the stale-epoch
check of `POST /api/v2/comparison` run before the operator check, so an
unauthenticated client can learn whether a guessed epoch is current
(no state is read or changed). The two glibc calls in
`telemetry-server::memory` are listed in the unsafe inventory
(`docs/DEPENDENCIES.md`).

## 10. Candidate commit and CI

**Candidate code commit:** `2d7864253a69d017da62b4e3ef4d22f553b1f6ae` on
`spec-003/reference-engine` (from `b591f7e`); the commit after it only
records this section. Not merged, not tagged, not released.

**CI run 49955561484** (2026-12-17 02:00-02:08 UTC) on `2d78642`: all 9 jobs
passed.

| Job | Result |
|---|---|
| linux (fmt, clippy, test) | pass; 219 tests passed, 0 failed, 3 ignored (evidence sweeps); synthetic reference smoke (migrate, folder layout, reference, offline comparison) |
| windows (clippy, test) | pass; 218 passed, 0 failed, 3 ignored |
| research (pinned synthetic tests) | pass |
| web (check, lint, unit, build, licenses) | pass |
| e2e (Playwright chromium + webkit smoke) | pass; 71 passed, 1 skipped (private real-data spec) |
| cargo-deny | pass |
| package x86_64-unknown-linux-gnu / x86_64-pc-windows-msvc | pass; release smoke on both: replay trace `510476702e36413b…` (identical on both platforms and unchanged since SPEC-001), embedded dashboard, CSP, Host check, capabilities `[2,1]`, `/api/v2/capabilities`, WebSocket smoke with protocol 1 and protocol 2 |

Earlier CI runs on this branch: `4e68e0b` all green (run 49890719363). The
runs on `19f20eb`, `2310370`, `deedec3`, `7ddd29e` passed every code job
but failed cargo-deny on a Docker Hub pull limit (HTTP 429 in the action's
image build; infrastructure), so packaging was skipped. The run on
`91da78d` (49954344426) then reached packaging for the first time since
protocol 2 and failed its release smoke, which still expected
`"protocols":[1]`; fixed in `2d78642` (§9 commit message).

**Local** (think3, final code): `cargo fmt --all --check` clean;
`cargo clippy --workspace --all-targets -- -D warnings` clean;
`cargo test --workspace` 219 passed, 0 failed, 3 ignored; `cargo doc
--workspace --no-deps` 0 warnings; `cargo deny --offline check` ok;
migration tests with the released v0.0.2 binary 9 passed;
`scripts/smoke-release.sh target/release/simtel 0.0.2` PASS; web and
browser results in §8; R03 in §5.

**Disposition R10 (engineering): PASS.**

## 11. Known limitations

* No real-data accuracy claim: no position or timing ground truth exists.
  "Anchored" is a consistency notion.
* Live availability before correction: about 25 % of synthetic laps and
  34-38 % of real laps carry a live value; the horizon stays at the
  specified 300 m (ADR-0006 amendment 1 records the measured provisional
  error for an owner decision).
* R03 anchor-count sub-target missed on one pair (59 < 60).
* 10x bandwidth above the 1x "typical" figure.
* The soak and the server benchmarks ran on Linux (glibc, with the
  allocator settings of §3.5). Server memory behaviour on Windows (system
  heap, no tuning) was not measured; Windows CI runs the test suites only.
* Partial-inspection references are offline only (refused in the live
  comparison by design).
* Native AC EVO, MoTeC i2 timing validation, physical tablet/Wi-Fi tests,
  controlled unit/sign verification and in-game performance remain
  deferred (SPEC-005); no claim is made about them.


## 12. Final phase (owner authorization 2026-12-17)

Scope: SPEC-003 §9 (EX-001, EX-002, CR-012 to CR-018, gates R11/R12),
ADR-0007 amendment 1, ADR-0009, ADR-0010, ADR-0011. Starting point:
`abd6c18` (reviewed), branch `spec-003/reference-engine`; repository,
remote and CI state were verified before any change. All numbers below are
from think3 (i7-6600U, 4 threads, 19 GiB) unless marked CI.

### 12.1 Accepted exceptions

| ID | Disposition | Original result preserved |
|---|---|---|
| EX-001 | Accepted by the owner. **R03 stays PARTIAL**; no threshold, guard or rejection rule was changed; the real-corpus regression reproduces the earlier numbers (§5). | 14/15 pairs >= 60 anchors, one pair 59; LOAO <= 3.98 m and normalized-vs-anchored <= 5.19 m on all 15 |
| EX-002 | Accepted by the owner. Fidelity unchanged at 10x. | 4.384 Mbit/s per client at 10x Engineer with four references (§6); bounded queues, isolation, revisions, epochs, cancellation and shutdown hold at every speed (§12.3-§12.6, §12.9) |

### 12.2 CR-012 authorization before state-dependent validation

`mutate` requires an `Authorized` proof that every mutating `/api/v2`
handler obtains first (control enabled, session + CSRF, operator role,
command token); the geometry endpoint checks viewer access before
validating its id. Test `unauthorized_requests_reveal_no_state`
(anonymous, viewer and CSRF-less operator callers; current, stale and
invalid epochs; unknown and malformed reference, session and layout ids):
identical answers, state unchanged. Negative control: on the previous code
an anonymous caller received `409 stale_epoch`. **PASS.**

### 12.3 CR-013 comparison lifecycle

Reproduced defects: prefix rebuilds under the hub lock (153 ms on the
longest real prefixes, §3.4); preparations for the same session could
complete in reverse order and install the older selection; a preparation
for an earlier load of the same session id could be installed after
switching away and back. Fixes (ADR-0007 amendment 1): numbered
preparations, one at a time, installed only for the newest request and the
current load; one comparison worker thread (latest job wins, cancellation
between 2 s chunks, at most one rebuild); `preparing` state until the
result is published under the lock with a bounded catch-up; trim outside
the lock.

Deterministic tests (`tests/lifecycle.rs`, 8): reverse completion; two
concurrent selection requests (end state = stored selection); selection
change plus five seeks while the worker is held (one publication, >= 5
superseded jobs); switch away and back; retirement during preparation;
stop/play during a rebuild; shutdown during the longest prefix rebuild;
telemetry delivery while a rebuild waits (> 60 frames in 2 s, state
`preparing`). Negative control: without the request/load check the
reverse-order, switch and retirement tests fail. Updated: state ordering
after a seek (`preparing`, then `active` + snapshots before frames).

| Measurement | Result |
|---|---|
| hub-lock hold while publishing | max 16.4 ms (30-min soak, real data, 4 references; includes building four snapshots), 2.1 ms in the 1x real-data benchmark; previously the whole rebuild (up to 153 ms) |
| rebuild duration (off the lock) | max 142.6 ms (soak), 69 ms (1x benchmark) |
| catch-up under the lock | max 2 µs (1x benchmark) |
| cancellation latency | max 1.5 ms (soak, 7 cancellations); CI stress: Linux 1.0 ms (298), Windows 1.7 ms (134) |
| concurrent rebuilds | max 1 everywhere |
| shutdown during a long rebuild | 7 ms (test, debug build); soak shutdown 0.016 s |
| client delivery | healthy clients 59.75 fps over the 30-min soak with 10 selection changes, 15 seeks and 6 switch pairs; a seek shows `preparing` for the duration of its rebuild |

**PASS.**

### 12.4 CR-014 representative 1x benchmark with corrections

Real session `s-8f5e94f2564d4b48`, consistent interval 5 (1,075.05-1,528.36
s, 453 s) from 1,072 s, 458 s at 1x, four references, Engineer
subscription, 3 healthy 60 Hz clients + 1 slow client, release build of
the final code (`scripts/bench-serve.py --start-s 1072 --seconds 458
--channels engineer --comparison`). A first run had a wrong per-second
comparison split in the script (sorted JSON keys); totals were identical
in the rerun shown here.

| Metric | Result | Target |
|---|---|---|
| telemetry cadence | 60.0 fps per client, interval p95 18.2 ms | >= 50 fps |
| ingest-to-receive | p95 17.1-17.6 ms | <= 100 ms (browser: below) |
| bandwidth per client, average | **0.759 Mbit/s** (comparison 0.268) | <= 1 Mbit/s typical: **met** |
| bandwidth, rolling peaks | 1 s: 2.45 Mbit/s (comparison 1.96); 5 s: 1.12 (0.63); 71-72 of 458 seconds above 1 Mbit/s, p95 of seconds 1.86 | — (recorded) |
| corrections | 258 (33.8/min), JSON 38.6 KB median, 54.9 KB p95, 67.1 KB max; 584 points median, 1,017 max (thinned at 1,024); 10.1 MB in total; 0 out-of-order revisions | — |
| server | CPU 12.2 % of one core, RSS 100.6-107.0 MiB, shutdown 0.064 s, slow client isolated | <= 50 %, <= 150 MiB, <= 5 s |
| browser, Compare 1280×800, same interval | 59.9 fps, frame p95 16.8 ms, 0 long frames, ingest-to-render p50 29.9 / p95 32.9 ms, heap 23.4 MB, 0 page errors | >= 50 fps, p95 <= 100 ms |

Interpretation: sustained traffic is within the typical-use budget;
**temporary bursts exceed 1 Mbit/s** in 1-second windows (up to 2.45
Mbit/s, about 16 % of the seconds) when a correction rewrites up to ~1,000
history points of four slots as JSON. Their cause is the correction
payload (already rounded to 1e-4 and thinned to 1,024 points); a binary
correction encoding would shrink it but is a protocol change, left as an
owner decision for a later version. **PASS** (typical average) with the
burst behaviour recorded.

### 12.5 CR-015 Windows memory and reload stress

`scripts/stress-memory.py`, run by the packaging job on both targets (CI
run of `d19a1a3`, release binaries): synthetic store (two multi-lap
sessions, synthetic geometry, six references), 10x replay with
comparison, positions and a 20-vehicle synthetic field, 120 cycles of
selection change (4/3/4 other references) + three seeks (the first
cancels the running rebuild), a session switch and back every 5th cycle,
and a reconnecting v2 client (clean/abrupt).

| | Windows (working set / peak / private MiB) | Linux (RSS / VmHWM / RssAnon MiB) |
|---|---|---|
| start | 12.2 / 12.2 / 3.9 | 12.1 / 12.1 / 2.0 |
| end of warm-up (cycle 24) | 19.1 / 20.5 / 10.3 | 18.3 / 19.6 / 7.5 |
| after 120 cycles of reloads | 16.7 / 22.1 / 9.6 | 17.0 / 20.2 / 6.2 |
| after 5 s idle (cancelled, paused) | 16.9 / 22.1 / 9.6 | 17.0 / 20.2 / 6.2 |
| limit / within | 39.1 / yes | 38.3 / yes |
| operations | 120 selections, 360 seeks, 24 switches, 120 reconnects, 0 client errors | same |
| worker | 576 jobs, 134 cancelled, 438 published, max 1 concurrent | 574 jobs, 298 cancelled, 252 published, max 1 |

Private bytes fall after the reloads, so there is no sign of retained live
objects, unbounded queues or leaks; the Windows system heap needed no
tuning (allocator `system-default`). Differences to the private Linux
soak: synthetic sessions of 406 s with ~16 channels instead of a 2,293 s
real session with 78 channels, 2.4 minutes instead of 30, no browser.
On Windows the harness stops the server with `TerminateProcess` (exit 1),
so its shutdown time is not a graceful-shutdown measurement. A short
synthetic CI test does not replace native Windows resource validation
(SPEC-005). **PASS** for the CI scope.

### 12.6 CR-016 allocator contract

`telemetry-server::memory`: `tune_process` is the first action of `simtel
serve`; `MALLOC_*` and `GLIBC_TUNABLES` (`glibc.malloc.mmap_threshold`,
`glibc.malloc.arena_max`) overrides are respected; `mallopt` results are
recorded and reported (`/api/v1/diagnostics` → `allocator`), a rejection
warns once; `malloc_trim` runs only on the comparison worker after
publication. Verified end to end: default `applied/applied`,
`GLIBC_TUNABLES=glibc.malloc.arena_max=4` → `operator_override` for
`arena_max`, `MALLOC_MMAP_THRESHOLD_` → `operator_override`; Windows CI
reports `unsupported_target`. The SPEC-001 replay trace hash is unchanged
with the tuned binary (CI smoke on both platforms). mimalloc was not
reintroduced. **PASS.**

### 12.7 CR-017 / R11 PIN pairing

Implemented per ADR-0009: PIN mode default for loopback and private LAN
binds; two distinct CSPRNG PINs (uniform, leading zeroes), single use,
5-minute window, 3 failures per client, 5 per window globally, then
locked; one critical section for check, consumption, accounting and
session creation; local rearm from the server terminal (`pair`) or
`simtel pairing rearm` (loopback admin listener, 256-bit token in an
owner-only file, Origin/Cookie refused); high-entropy codes optional and
mandatory for wildcard and non-private binds; sessions, cookies, CSRF,
Host/Origin and TLS unchanged.

| R11 requirement | Evidence |
|---|---|
| valid viewer/operator PIN, automatic role, distinct PINs, leading zero | unit tests `pin_selects_the_role_and_is_single_use`, `pins_are_four_digits_uniform_and_distinct`, `leading_zero_pin_pairs`; integration `pin_pairing_roles_single_use_limits_and_local_rearm` (private LAN bind) |
| invalid PIN, single use, concurrent consumption | unit tests; 16 concurrent attempts consume a PIN once |
| expiry; per-client and global limits; distributed guessing | `expired_window_refuses_valid_pins`, `per_client_limit_then_global_lockout_across_addresses` (lock after 5 failures from 3 addresses) |
| local rearm, invalidation of previous PINs, sessions surviving lockout | `rearm_issues_new_pins_and_keeps_sessions`; admin listener tests (no token, wrong token, Origin, Cookie: 403; loopback only; file 0600; removed at shutdown); soak: 7 cycles of rearm, wrong PIN 401, new operator 200, PIN reuse 403, old session 200 |
| viewer refused on operator routes; CSRF/authorization regressions | integration test; existing SPEC-002/003 suites (code mode) |
| bind policy; optional high-entropy mode | `bind_policy_for_pins`; `high_entropy_mode_is_kept_and_rearm_refused` |
| touch/keyboard entry, automatic submission, reconnection | e2e `pairing.spec.ts` (8 tests): keypad with correction and clear, wrong PIN, operator PIN, reload without PIN; keyboard, per-device limit, rearm via CLI; locked/expired states; LAN gate at 800×480, 1280×800, 1920×1080, 480×800 at DPR 1 and 2 (keypad fully visible); single use across devices |
| no PINs in storage, URLs, diagnostics | integration test (diagnostics), code review (PIN only in the pair request body), security review |

Guessing resistance: at most 5 guesses against 2 valid PINs per window
(≤ 0.1 %); trade-off: a device on the network can lock pairing until a
local rearm (existing sessions keep working). Screenshots (masked digits
only): `docs/evidence/screenshots/spec-003b-final/pairing-*`. **R11
PASS.**

### 12.8 CR-018 / R12 track geometry and positions

Implemented per ADR-0010: crate `telemetry-track` (identity, geometry
`simtel-geometry-1`, positions, binary frame type 3, providers,
continuity, synthetic field, overlay interfaces); server track
preparation, opt-in `track-1` stream, geometry endpoint, `simtel track
import|list`, `synth-ld --geometry-out`, `serve --synthetic-field`;
dashboard `track.map` in the registry, editor and Drive preset.

| R12 area | Evidence |
|---|---|
| data model | `telemetry-track/tests/model.rs` (7): roundtrip, content identity and versioning, layout identity separation, bounds, malformed/invalid input (12 cases, unknown fields, 8 MiB limit), open vs closed sections, multiple sections, 60-vehicle frame roundtrip, missing values, strict decoder rejections, continuity (first sample, teleport, gap, missing, time going back, reset), synthetic field only on synthetic geometry; shared golden vectors with the TypeScript decoder (`tests/vectors.rs`, `posframe.test.ts`) |
| synthetic position accuracy | `track_synth.rs`: every 50 ms over four laps the position lies within **0.082 m** of the stored geometry (tolerance 0.5 m); the respawn teleport and the end of the 3 s dropout are the only discontinuities; stale inside the dropout with heading withheld; nothing before the first sample; no source for a non-synthetic session |
| replay and protocol | `telemetry-server/tests/track.rs` (3): `track_state` before frames, reset frame and no old-epoch frame after a seek, pause keeps the position, geometry endpoint (immutable, 400/404), unavailable state without synthetic opponents, switch to a synthetic session, 60 vehicles (1,476-byte frames), v1 refused with 4400, no frames without opt-in, healthy 20 Hz client next to a slow one, bounded shutdown |
| client rules | vitest `track.test.ts` (5): epoch/geometry filtering, interpolation only between continuous valid samples, teleport/stale/missing handling, bounded trails, cursor lookup without bridging gaps |
| UI | e2e `track.spec.ts` (10): own marker at the independently computed full-track position within 1 px and drawn there (pixel colour) at DPR 1 and 2, on the synthetic line; follow view centred, zoom, keyboard toolbar; heading-up arrow pointing up; stale during the dropout; plot hover marks the map, map click pins the plot cursor; palette and editor; Drive at 800×480, 1920×1080, 2560×1440 and 480×800 without overlap; 60 vehicles; partial geometry; unavailable state without synthetic markers. Presets/editor/layout tests updated for the new Drive layout (8 widgets). Private real-data spec: real MoTeC session shows "Position data unavailable", 0 vehicles, no SYNTHETIC badge |
| profiles | existing user profiles unchanged (legacy profile and corrupt-profile tests pass); `track.map` defaults validate; presets are templates |

Performance matrix (synthetic store, release build, 3 healthy + 1 slow
client, Drive, comparison with four references, 60 s):

| Server run | CPU | RSS | position cadence / interval p95 | position bytes per frame | positions Mbit/s per client |
|---|---|---|---|---|---|
| no positions | 6.36 % | 16.3 MiB | — | — | — |
| 1 vehicle, 20 Hz | 7.14 % | 16.2 MiB | 20.0/s / 51 ms | 60 | 0.010 |
| 10 vehicles, 20 Hz | 7.19 % | 16.1 MiB | 20.0/s / 52 ms | 276 | 0.045 |
| 60 vehicles, 20 Hz | 7.21 % | 16.2 MiB | 20.0/s / 51 ms | 1,476 | 0.236 |
| 60 vehicles, 10 Hz | 6.86 % | 16.8 MiB | 10.0/s / 101 ms | 1,476 | 0.118 |
| 60 vehicles, 20 Hz, 10x | 12.87 % | 17.2 MiB | 20.0/s / 52 ms | 1,476 | 0.237 |

All healthy clients kept 60 fps of telemetry while data flowed; slow
clients isolated; shutdown <= 4 ms. The 10x 60-s window outlasted the
406-s synthetic session (ended after ~37 s), so its 37.6 fps average is
not a cadence measurement; 40-s A/B runs give the same 56.3 fps with no,
1 and 60 vehicles (positions do not reduce telemetry cadence). Geometry
transfer: 25,100 bytes once per geometry id (11,619 gzip-compressed;
1,090 points).

| Browser run (Drive 1280×800) | fps | frame p95 | long frames | ingest→render p95 | heap |
|---|---|---|---|---|---|
| 1 vehicle | 59.9 | 16.7 ms | 0 | 30.1 ms | 27.8 MB |
| 10 vehicles | 60.0 | 16.8 ms | 0 | 30.8 ms | 21.1 MB |
| 60 vehicles | 59.9 | 16.7 ms | 0 | 5.7 ms | 30.1 MB |
| 60 vehicles, 10x | 59.9 | 16.7 ms | 0 | 26.3 ms | 20.5 MB |
| 60 vehicles, 3 browser pages | 53.2 | 33.3 ms | 6 (others 12, 17) | 23.4 ms | 40.4 MB |

The three-page run puts three Chromium renderers and the server on a
4-thread laptop; it stays >= 50 fps on the measured page but shows long
frames, so multi-client rendering cost is host-dependent. Physical tablet
and Wi-Fi validation remain SPEC-005. Typical single-player use (1
vehicle) adds < 1 percentage point of server CPU and 0.01 Mbit/s per
client. Screenshots: `docs/evidence/screenshots/spec-003b-final/map-*`.
**R12 PASS** (synthetic scope; no native map support is claimed).

### 12.9 R05 final soak (30 min, final binary)

Release binary of `b4c545e` (sha256 prefix `b3dca00c406e3ac4`; later
commits change tests and documentation only), private copy of the R05
store plus an explicitly synthetic map session and its geometry, 2026-12-17.
Load: real replay with four references and the comparison stream, 2
healthy clients with comparison and positions, 1 slow client, 29 churn
clients, 15 seeks, 10 selection changes (4/3 references), CLI import while
serving, 6 switches to the **synthetic** map session and back (geometry
available ↔ unavailable, synthetic positions with a 20-vehicle field,
respawn/dropout discontinuities), 7 PIN lifecycle cycles, and the browser
soak (Engineer → Analysis → Compare → user copy every 30 s, layout edits
every 2 min).

| Metric | Result | Target |
|---|---|---|
| RSS start / warm-up / final / max after warm-up | 105.2 / 106.1 / 110.7 / 129.3 MiB | final <= 126.1: **met**; <= 150: **met** |
| CPU mean | 7.15 % | <= 50 % |
| healthy clients | 109,448 frames, 59.75 fps, 497 corrections, 3,643 position frames (synthetic periods only), no error | >= 90 % of 60 Hz |
| pairing cycles | 7/7: rearm 0, wrong PIN 401, new operator 200, PIN reuse 403, old session 200 | — |
| churn / slow client | 29, 0 errors / isolated | — |
| browser | heap 20.1 → 25.7 MB (max 40.8), 0 reconnects, 6 long frames, 14/14 edits saved, no page errors | — |
| shutdown | 0.016 s, exit 0 | <= 5 s |

Real positions were never shown: the map state was `unavailable` on the
real session (end of run) and position frames flowed only on the
synthetic session. **R05 PASS** (with EX-002 recorded).

### 12.10 Security and privacy review

Independent read-only security review of `abd6c18..HEAD`: no finding met
the reporting bar. Checked: PIN generation, atomic accounting, lockout
bypass by address or code path, constant-time comparison without role
disclosure, admin listener reachability (loopback bind, token, Origin and
Cookie refusal, file creation with O_EXCL and 0600), PINs absent from
logs/URLs/diagnostics, session fixation, authorization order of all v2
routes, comparison publication checks, geometry id validation and path
handling, bounded decoders and per-client position state, v1 isolation,
no raw-HTML sinks. Below the bar (recorded): the admin listener has no
Host check (the token makes rebinding useless); in a store directory
writable by other local users the admin file can be replaced (denial of
service or fake PINs, no token disclosure); a correct PIN while the session
table is full is not consumed.

Privacy audit (real `/usr/bin/grep -a`, private pattern list): full patch
history `b591f7e..HEAD` 66 matching lines (author/committer lines and the
public names `MoTec.7z` / `.simracing-inputs`); tracked bytes 22 lines
(same names); file names 0; home paths 0; no tracked file > 1 MiB added;
new diff `abd6c18..HEAD` against LD name fragments, dates and personal
strings 0; PNG metadata of the 26 new screenshots: none. Release archives
of CI run 50012996118 (both targets): README mentions `MoTec.7z` (public);
binaries contain no owner path or name (the Windows binary contains the CI
runner's cargo registry paths). No raw telemetry, real screenshots, PINs
or tokens are committed. License check: `cargo deny check` ok; no new
third-party dependency.

### 12.11 Final regression matrix (local, final code)

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | clean |
| `cargo test --workspace --locked` | 256 passed, 0 failed, 3 ignored (evidence sweeps) |
| `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps --locked` | clean |
| `cargo deny --offline check` | advisories, bans, licenses, sources ok |
| migration tests with the released v0.0.2 binary | 9 passed |
| R03 real corpus (`SIMTEL_R03_STORE=<copy> cargo test --release -p telemetry-reference --test r03_real`) | output identical to the §5 run (all references, all 15 pairs, worst case); exits 101 on the one pair with 59 anchors (original sub-target, EX-001); all RMS targets met |
| web check / lint / vitest / build | clean / clean / 93 passed / ok |
| Playwright Chromium (debug binary, embedded dashboard) | 88 passed, 1 skipped (private real-data spec) |
| private real-data spec (copy of the R05 store) | 1 passed (incl. the unavailable map) |
| WebKit smoke (local, user-extracted libraries) | 1 passed (Drive with the map) |
| `scripts/smoke-release.sh target/release/simtel 0.0.3` | PASS, trace `510476702e36413b…` unchanged since SPEC-001, protocols 1 and 2 |

Failed and invalid intermediate runs (all investigated, none hidden by
retries): CR-012 and CR-013 negative controls (intended failures); three
lifecycle test assumptions (409 for stale epochs, 429 busy, retired
references leave the selection); one lifecycle test race (epoch read
before the engine applied a seek); two e2e races (PIN keystrokes during a
pending submission; COOP warning on the plain-HTTP LAN origin); an
effect self-dependency in the map widget (`effect_update_depth_exceeded`,
fixed); a CRLF comparison and a pause race in Windows CI; a rustdoc link
and a fmt check in Linux CI; the CR-014 comparison split and the 10x
window artifact described above.

### 12.12 Dispositions

| Gate / item | Disposition |
|---|---|
| R01-R02, R04, R06-R09 | PASS (re-run, unchanged) |
| R03 | **PARTIAL** with owner-approved exception EX-001 |
| R05 | PASS; EX-002 (10x bandwidth) and 1x correction bursts recorded |
| R10 | PASS on the final candidate (§12.13) |
| R11 | PASS |
| R12 | PASS (synthetic positions; real recordings unavailable by design) |
| EX-001, EX-002 | accepted, recorded |
| CR-012, CR-013, CR-014, CR-016, CR-017, CR-018 | PASS |
| CR-015 | PASS for the CI scope; native Windows resource validation DEFERRED (SPEC-005) |

### 12.13 Final candidate and CI

**Final candidate:** `fb587ffcb7b46c5af8edc12bd6d1721bf294fdc8` on
`spec-003/reference-engine` (version 0.0.3); the commit after it only
records this section. Not merged, not tagged, not released.

**CI run 50022276829** (2026-12-17 09:36-09:46 UTC) on `fb587ff`: all 9
jobs passed.

| Job | Result |
|---|---|
| linux (fmt, clippy, test) | pass; 256 passed, 0 failed, 3 ignored; rustdoc -D warnings; synthetic reference smoke |
| windows (clippy, test) | pass; 255 passed, 0 failed, 3 ignored (one test is Unix-only) |
| research | pass |
| web (check, lint, unit, build, licenses) | pass |
| e2e (Chromium + WebKit smoke) | pass; 89 passed, 1 skipped (private real-data spec) |
| cargo-deny | pass |
| package Linux / Windows | pass; release smoke on both (trace `510476702e36413b…` unchanged since SPEC-001, protocols 1 and 2, embedded dashboard, CSP, Host check); memory stress PASS on both (Windows working set 19.2 → 16.7 MiB, private 10.8 → 9.8 MiB, 137 cancelled rebuilds; Linux RSS 19.0 → 17.3 MiB, 285 cancelled; 0 client errors) |

Earlier runs of this phase that failed (all fixed, §12.11): 50000781950
(rustdoc link), 50006875588 (CRLF in the position vectors on Windows),
50009876396 (fmt check; pause race in the Windows track test). Runs
superseded by a newer push were cancelled by the CI concurrency rule.

**Disposition R10: PASS** on the final candidate.

## 13. CR-019 and final verification (2026-12-17)

### 13.1 CR-019 — local pairing administration

Scope: a narrow review of the local rearm path (ADR-0009 §4), not an
authentication redesign. No new dependency: `windows-sys` was already a
workspace dependency (acevo); the server crate now uses it on Windows with
the features `Win32_Security`, `Win32_Security_Authorization` and
`Win32_Storage_FileSystem` added. Contract: ADR-0009 amendment 1.

| Item | Disposition | Evidence |
|---|---|---|
| Windows token file not readable by unrelated local users | **Fixed.** `serve-admin.json` is created with `CreateFileW(CREATE_NEW)` and an explicit security descriptor `D:P(A;;FA;;;OW)(A;;FA;;;SY)`: protected DACL (no inheritance from the store folder), full access for the file owner and SYSTEM only. If the file cannot be created this way, the server starts without the admin listener and logs that local rearm is unavailable (the terminal `pair` command still works). | `windows_admin_file_has_owner_only_protected_dacl` (Windows CI): grants Everyone read inheritance on the temporary folder, shows that a plainly created control file inherits `;;;WD)`, then reads the admin file's descriptor natively (`GetNamedSecurityInfoW`, SDDL conversion): starts with `D:P`, no `WD`, `BU`, `AU`, `IU`, `AN` entry, no inherited (`ID`) entry, `SY` present; `read_file` reads it back. |
| No reliance on the inherited ACL of a shared folder | **Fixed** (protected DACL above). | same test, negative control |
| No owner-only claim from a write test alone | The Windows test reads and checks the ACL; it does not infer permissions from a successful write. | same test |
| Unix | Created with `create_new` and mode 0600; the CLI refuses a token file that is not a regular file or is group/world accessible. | `unix_admin_file_must_be_owner_only` (0600 accepted; 0644 and a symlink refused) |
| Loopback-only listener, 256-bit token, Origin/Cookie rejection, local-only rearm, role isolation | Unchanged; still covered. | `admin_listener_requires_the_local_token` (`tests/pairing.rs`: missing/wrong token, browser Origin, Cookie) and the existing role/rearm tests |
| Strict Host check on the admin listener | **Added.** `Host` must equal the listener's own `127.0.0.1:<port>`; `localhost:<port>` and foreign hosts get 403. Negative control: with the check disabled, the "foreign host" case of the admin listener test failed; restored. | admin listener test cases "foreign host", "localhost alias" |
| OPERATIONS cookie statement | **Corrected.** Port-specific cookie names avoid collisions between instances; they do not make a port confidential. Other services on the same host name are inside the trust model; HttpOnly, SameSite, the session/role checks, CSRF, Host and Origin checks still apply. | `docs/OPERATIONS.md` |
| Trusted local filesystem assumptions | Documented: the local administrator and SYSTEM are trusted, other local users are not; a user who can write to the store folder can delete or replace the announced file (the CLI then fails or learns nothing), so such a store location should not be shared. | ADR-0009 amendment 1, `docs/OPERATIONS.md` |

CR-019 touches only server start-up and the admin path; the streaming,
comparison and map paths measured in §6, §7 and §12 are unchanged, so the
performance, soak and memory-stress runs were not repeated.

Blocker check: neither a substantial authentication redesign nor a new
security-critical dependency was needed.

### 13.2 Test fix found during the final runs

`fanout_slow_client_does_not_stall_healthy_clients` failed once in a full
local run (the sixth client was not closed with 4429): the test connected
the sixth client before the server had registered the first five. The
test now waits until five clients are registered. Product code unchanged.
The Windows DACL test first used PowerShell `Get-Acl`, which could not load
its module on the runner (CI run 50040468606); it now reads the descriptor
natively. CI run 50045157438 on the documentation commit `deb9231` failed
in `seek_during_preparation_and_overlapping_seeks` (published epoch 8, test
expected 6): the seeks are applied by the replay source asynchronously and
the test took an epoch that stayed unchanged for two polls as final while
two seeks were still queued. The comparison was published for the newest
epoch, so the product behaved correctly; the test now waits until the last
seek target is applied (25/25 locally, the lifecycle suite 15/15 under CPU
load). All three are recorded with the other failed intermediate runs.

### 13.3 Final local verification (think3, final code `c1cc538` plus docs)

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | 0 |
| `cargo clippy -j4 --workspace --all-targets --locked -- -D warnings` | 0 |
| `cargo test -j4 --workspace --locked` | 257 passed, 0 failed, 3 ignored |
| `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` | 0 |
| `cargo deny check` | advisories, bans, licenses, sources ok |
| migration with the released v0.0.2 binary (`SIMTEL_V002_BIN`) | 9 passed |
| R03 rerun on a fresh copy of the private store | exit 101 (the EX-001 pair, as in §12); output identical to the first run |
| web check / lint / vitest / build | 0 / 0 / 93 passed / 0 |
| Playwright Chromium (debug build) | 88 passed, 1 skipped (private spec) |
| private real-data spec (release build, copy of the r05 store, deleted afterwards) | 1 passed |
| WebKit smoke | 1 passed locally (with the user-extracted libraries of §12 preloaded, as in the earlier local run); passed in CI. *Corrected 2026-12-22: this line originally read "BLOCKED locally (the host lacks `libavif.so.16`)". That was wrong: the smoke only needs the documented private library setup (`LD_PRELOAD` of libavif, libgav1 and libyuv; `LD_LIBRARY_PATH` alone is not enough), and it passed on `main` = `f23594a` after publication and again on 2026-12-22 on the same code (`npx playwright test --project=webkit-smoke`: 1 passed).* |
| `scripts/smoke-release.sh target/release/simtel 0.0.3` | PASS: trace `510476702e36413b…` (unchanged since SPEC-001), protocols 1 and 2, embedded UI, API, Host check |

### 13.4 CI on the final code

**CI run 50041451575** (2026-12-17 11:23-11:33 UTC) on `c1cc538`: all 9
jobs passed.

| Job | Result |
|---|---|
| linux (fmt, clippy, test) | pass; 257 passed, 0 failed, 3 ignored |
| windows (clippy, test) | pass; 256 passed, 0 failed, 3 ignored (`windows_admin_file_has_owner_only_protected_dacl` ok; the Unix-only test is not built) |
| research, web, cargo-deny | pass |
| e2e (Chromium + WebKit smoke) | pass; 89 passed, 1 skipped |
| package Linux / Windows | pass (release smoke and memory stress on both) |

The documentation-only release commit and the merge commit are verified
by their own CI runs (`STATE.md`, `HISTORY.md`, release record).

### 13.5 Final gate matrix

| Gate | Result |
|---|---|
| R01, R02, R04-R12 | PASS (§4, §12) |
| R03 | PARTIAL (EX-001: one pair with 59 anchors; accepted) |
| EX-002 (10x bandwidth ~4.384 Mbit/s) | accepted |
| CR-012 – CR-018 | PASS (CR-015 native Windows resource validation DEFERRED to SPEC-005) |
| CR-019 | PASS (§13.1) |

Binary correction encoding is recorded as a possible future optimization
(SPEC-003 §9.5), to be re-evaluated after validated native position
integration; it is not part of v0.0.3.
