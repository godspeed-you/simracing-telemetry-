# SPEC-003 — Reference Engine (v0.0.3), revision 2

Status: **accepted; released as the replay-only pre-release v0.0.3** after the independent acceptance review of candidate `c8a85dd` (2026-12-17) and the CR-019 pre-publication check (§9.5). R03 is PARTIAL under the owner-approved exception EX-001. SPEC-003A research completed at b591f7e99887f3a499d4d0178d25bf7690dba39e. SPEC-003B is the implementation milestone. Base product v0.0.2 (6099c6f); build on the research branch without discarding its history. No gaming PC is required for this milestone. Native integration remains SPEC-005. This revision supersedes the original SPEC-003, not the research evidence.

## 1. Product outcome and limits

Provide a useful, explicitly estimated comparison of recorded drives: a manual reference, current vs reference traces, estimated elapsed-time and speed delta, and event/segment comparisons. One primary and up to three independent overlays; offline inspection and causal replay. Existing widgets, profiles and local-first operation remain intact. No automatic PB, official timing, BTG timing, theoretical best lap, validated track map, setup recommendation or native integration. No promise of real-world metre-level positioning accuracy. Closed-circuit behavior is synthetic-only until validated. The owner can inspect partial intervals; no automatic pairing of ambiguous partial runs or promotion to a full lap.

Inputs: SPEC-003A evidence, the four research reports, REFERENCE-ENGINE-PROPOSAL, existing constraints D2/D5/D6/D7/D8 and SPEC-001/002 contracts. Research reports are evidence, not product contracts. Current corpus has six consistent BMW intervals, zero independently verified intervals. Preserve the distinction between estimated marker-to-marker duration and actual BTG time; do not reuse remembered driver times as ground truth.

## 2. Research disposition and decisions

- Use gap-aware trapezoidal odometry and curvature-anchored alignment with explicitly weaker fallbacks. Exclude speed-shape/pedal alignment, DTW and dead reckoning from production. SPEED remains an odometry input, not a feature to warp onto. Curvature uses speed and candidate yaw rate; this too is inferred and can be sensitive to driving line and sensor semantics.
- Allow consistent (unverified) intervals as manually selected references with persistent visible status. Never call them verified, fastest valid laps or PBs. Unknown vehicle/layout prohibits comparison. Same simulator, canonical layout, direction/timing domain and car required in this release. Different known conditions warn; unknown conditions remain unknown.
- Layout identity is a canonical ID plus separately recorded evidence/source. Folder inference and explicit owner assignment are both allowed; owner assignment wins conflicts, without upgrading verification. Identical canonical layouts from different sources remain compatible; distinct variants/directions/timing domains do not. Missing or conflicting identity fails closed until resolved. Never persist full private import paths in public artifacts or expose them in browser APIs.
- Research unit tests are added to CI using pinned Python and NumPy (isolated, synthetic-only, no private data; pin other requirements only if needed). Keep Python out of shipped/runtime dependencies. Research remains separate from production.
- MoTeC i2 and controlled native tests are not blockers to this limited milestone; preserve them as verification tasks. Collect independent timing/position, closed-circuit and additional-car data in SPEC-005.
- ADRs for storage/migration and identity, alignment/causality/uncertainty, protocol/API, widgets and profile compatibility must be committed before production implementation. Record algorithm contracts and owner approval from the accompanying prompt; unresolved material departures require owner review, not silent scope changes.

## 3. Recording relations, intervals and provenance

Port the deterministic relation rules from SESSION-OVERLAP: identical file, identical driving data, prefix, partial overlap, distinct. Include explicit unknown/not-evaluated for unsupported or bounded-out cases. Do not equate 'not detected' with proven distinct. Version the fingerprints/rules; verify candidates with sample evidence, not hash prefixes. Do not delete/modify raw recordings; do not blindly assume transitive overlap means all samples are duplicates. Family representatives plus union of covered spans where proven compatible; otherwise report incomplete coverage, no double-counted statistics. Owner overrides are reversible, audited and separate from inferred relation evidence. Recompute affected intervals/references/aggregates on override. Bound indexing and matching work for large libraries, no quadratic unbounded work on import/request; benchmark the corpus and document limits.

Port the five interval classes: verified (reserved for independent evidence, unavailable for corpus), consistent, inconsistent, interrupted, partial. Store boundary source, raw value and inferred unit, resolution, algorithm version, reasons, discontinuity evidence, start/end timestamps and explicit timing domain. Check marker units and offset against source metadata and retain original values; LAP_BEACON zero provides no timing evidence. Respawn detection must precede distance/heading plausibility. File edge inference is not verification. Show all intervals and reasons; manually select consistent only for complete reference; explicit partial inspection with user-selected matching endpoints and separate comparison type, no PB/whole-run delta, no automatic extrapolation. Do not allow owner override to manufacture independent verification or mask reset/gap invalidity.

Every derived object keys inputs by immutable sample identity AND relevant sidecar contents/metadata, rule parameters, channel mapping/unit interpretation, canonical layout and interval identity. Raw LD SHA alone is insufficient if LDX or mapping differs. Preserve native samples, units, timestamps and original import semantics; analysis is versioned, separate and reproducible. Invalidation must prevent mixing old derived data with new parameters. Changes in assignment, markers or sidecar invalidate dependent results. Existing stores may lack folder identity; support explicit assignment without requiring raw reimport, and do not infer from venue alone.

## 4. Numerical engine and causal replay

Pure Rust telemetry-analysis crate, deterministic functions, typed missing/invalid states, finite checked arithmetic, bounded allocations; no platform or I/O dependencies. Use native sample times; do not globally resample stored data. Integrate SPEED in canonical units, reject invalid timestamps/scales, preserve stopped spans and reverse/reset discontinuities. Bridge only explicitly permitted gaps <=1 s as an estimate; retain unknown spans and refuse metrics crossing them. No comparison beyond mapped domains or across unresolved discontinuities. Define monotonicity and plateau inversion (stationary spans are ambiguous; withhold time delta rather than choose arbitrary crossing).

Port research anchor extraction/matching with documented smoothing, curvature-weighted centroid, correlation >=0.9 and spacing guard max(15 m, 2%) as baseline; justify changes with predeclared tests. Guard repeated similar turns, low speed, noise, heading/sign ambiguity, hairpins, sparse anchors, missing yaw, candidate mis-association and excessive slope. Require sequence order and unambiguous matches; reject suspect matches rather than force a dense result. For complete offline intervals allow anchored piecewise-linear mapping; normalized total distance and unscaled odometry are separately labelled lower-confidence fallbacks. No normalized live mapping based on the unknown final current-run length.

Causal replay must behave like a live source: consume current samples only up to the emitted timestamp. Precomputed reference is allowed; future current samples, total length, future boundary/anchor information or retrospective classification cannot leak into live metrics. Before the first trustworthy anchor, allow only a clearly provisional distance estimate from a known comparable start, otherwise unavailable. Anchor detection includes the full right-side shape window; no claim that an anchor is confirmed at its apex. After the last confirmed anchor, permit bounded unit-slope provisional progress (within reference domain, explicit horizon based on evidence; propose 300 m max and tighten on ambiguity). On the next valid anchor, revise only the preceding bounded segment, revision-numbered; stale corrections must be rejected. Never bridge resets, ambiguous laps or unavailable spans with a correction. For seek, either bounded reconstruction from a trusted preceding checkpoint/prefix or mark comparison unavailable until causally reacquired; no future information. Replay at 0.1x/1x/10x, pause, seek, source change, reconnect and reference replacement must preserve epoch and revision semantics. Offline final result equals finalized causal replay on common supported segments within declared numeric tolerances; live provisional outputs need not equal retrospective offline outputs. Document unsupported edge intervals explicitly.

Test prefix invariance: changing any current suffix after timestamp T cannot affect live output through T, including readiness, quality, delta and correction history. Test the deliberately wrong 80 m anchor variant and similar-turn ambiguity; include held-out synthetic parameter/track variations, not just tuned fixtures. Keep research algorithms and product implementation separate; cross-check independent fixtures/results.

## 5. Quality and metrics

Keep three independent dimensions: interval/timing status; channel semantics and data validity; alignment method/quality. Alignment states: anchored estimate, provisional, normalized estimate, distance-only estimate, unavailable; future verified-position provider interface only. 'Anchored' does NOT mean verified track position. Expose reason and algorithm version, sample rate/resolution, age, source and heuristic uncertainty where defensible. Research LOAO, cycle agreement, synthetic error and method disagreement are diagnostics, NOT calibrated confidence intervals or real-data absolute error bounds. Label local uncertainty as heuristic, not statistical CI; unknown when unsupported. Do not infer universal +/-5 m precision. Include scale/systematic/line ambiguity in caveats. Thresholds for publishing directional spatial claims must be documented and tested; suppress if unknown, provisional, or below conservative significance policy (at least twice the local heuristic scale, not a statistical guarantee). Round displayed estimates appropriately. Do not use green/red definitive coaching for ambiguous estimates. Provide useful numeric range/qualifier only if justified; do not label it a bound on truth. Delta uncertainty depends on local reference speed and timing uncertainty, not a constant seconds threshold; speed delta similarly depends on local gradient. Avoid precision implying hundredth-second accuracy.

Metrics based on research definitions: elapsed-time delta = current elapsed minus reference elapsed at matched progress (positive slower); speed delta = current minus reference; segment time between matched anchors (boundary/anchor uncertainty remains); braking onset 5% rising after >=0.2 s below 2%, release below 2% at least 0.15 s after onset; throttle reapplication rising through 30% after minimum, full throttle rising through 98%; no crossing means unavailable, not zero. Minimum speed value and position, undefined edge minimum when no interior minimum is identified; distinguish value from position uncertainty. Brake duration and local temporal/value metrics need valid corresponding segments but not full pointwise alignment. No fabricated event at segment edge, no interpolation across gaps, report native rates. Version thresholds and use matched settings for both laps. Steering and G traces only with consistent channel interpretation; no unit/sign assumptions silently upgraded. No corner-name attribution without verified track mapping. Export comparison report (versioned JSON plus CSV traces/events, provenance, references, units, quality, revisions and missing reasons; no private paths by default). Reproduce same finalized result from same inputs/config; distinguish export wall-clock metadata from deterministic payload.

## 6. Storage and service contracts

Versioned catalog migration, transactional and idempotent under existing writer lock; preserve v0.0.2 native chunks and immutable raw data. Test real v1 fixture, interrupted migration, duplicate imports, concurrent reader/writer, legacy executable refusal or safe compatibility (document which; no silent old-writer mutation), recovery and disk errors. Document backup/restore and rollback; never auto-downgrade. Derived cache checksummed, separate namespace/kind, bounded default 256 MiB with LRU; references persisted independently or reproducibly rebuildable (eviction must not lose reference identity or user selection). Include algorithm/input versions, retired status, auditable owner overrides. Limit max references four per active comparison; loaded array budget <=2 MiB per representative 20.7 km reference, document rejection/down-selection strategy for larger input without silent quality degradation. Global active comparison/worker/queue/cache/request limits required, not just per client. No blocking CPU/IO on async workers; cancellable jobs, epoch and generation checks before publishing. Retire reference metadata without deleting source telemetry.

Server: keep existing authentication, LAN policy, Host/Origin checks, viewer/operator separation, rate limits, closing handshake and slow-client isolation. Mutating reference/identity/override operations operator only; read-only viewers may inspect permitted catalog/results. Explicit comparison scope (shared operator-controlled active replay context; local viewer display selection must not mutate shared state). Bound offline requests, report busy/error, reject incompatible references, no arbitrary path reads. APIs and WS version negotiation defined in ADR; protocol v2 adds comparison state/data and corrections, with explicit version mismatch or supported v1 compatibility. Do not silently reinterpret v1 frames. Keep baseline replay and catalog usable without reference. Every comparison frame/correction carries epoch, comparison generation, reference ID/version and revision/sequence; reliable control/schema before data, resync snapshot after reconnect or gap; old frames and stale jobs cannot corrupt new state. Corrections idempotent and ordered; bounded history and correction size; distinguish correction from original live output. Preserve SPEC-002 bandwidth, CPU, memory, rendering, security and shutdown budgets; measure incremental comparison cost rather than silently relaxing budgets.

## 7. UI contract

Implement reference.delta, reference.trace, reference.events, reference.select in existing registry. Use existing grid/profile editor, not parallel hardcoded dashboard. Existing profiles migrate safely and missing reference states do not break old dashboards. Drive gets opt-in estimated time/speed delta and confidence status; no PB badge; Engineer adds overlay plots; Analysis provides reference selection, interval evidence, independent overlays and event table/export. Provide one editable comparison preset and optional reference widgets on existing presets without sacrificing Drive no-scroll target. Use consistent axes/units, linked cursors, zoom/freeze, visible gap/revision states, local freeze not server pause. Reference lookahead is optional within known reference coverage; no future current samples. See design contract in this overlay. Preserve touch/keyboard support and CSS viewport/DPR matrix; real screenshots private, synthetic evidence only.

Correct known G-G unit presentation now: preserve exported raw metadata; show source unit as unverified, or an explicitly inferred g interpretation for narrowly identified AC EVO channels with documented mapping/provenance, never global conversion. No silently wrong m/s² axis. Treat observed all-zero surface-temperature channels as unavailable/ambiguous for affected source, not a universal rule that every zero temperature is invalid. No ABS/TC settings inferred from activity flags. Update SPEC-004 with research constraints and controlled test plan; no dynamics implementation here.

## 8. Acceptance gates and release policy

All gates mandatory for replay-only v0.0.3. Report PASS/FAIL/BLOCKED/DEFERRED with commands, commit, evidence and dataset identity. A successful synthetic test does not verify real position. No automatic release on completion.

| Gate | Required evidence |
|---|---|
| R01 Numerical correctness | Identical interval delta <1 ms; known synthetic elapsed-time offsets and sign, S07 aligned RMS <1 m, synthetic phase recovery within 0.5 m for the defined research fixture. Native sample interpolation and numeric precision documented. |
| R02 Failure modes | Missing/variable rates, repeated timestamps, invalid units, reverse, stationary, gaps, resets, sparse/repeated anchors, off-track/pits, partial, timing-domain and layout mismatch. S03 brake/throttle differences preserved within 2 m. Wrong 80 m match negative control; held-out scenario tests. No silent extrapolation. |
| R03 Real corpus | Re-run all 42 nonempty files with existing private data, verify classification/dedup output or explain reproducible differences. Compare all 15 pairs of six consistent BMW intervals: >=60 anchors per pair, LOAO RMS <=5 m, normalized-vs-anchored RMS <=6 m as consistency regression targets (not accuracy guarantees). Report refusals, coverage, individual outliers and reasons, not cherry-picked averages. No verified time/PB claims. |
| R04 UI and report | Manual reference, independent primary + 3 overlays, synced cursor, units, gaps, uncertainty, revisions, lookahead and event table; partial inspection and refusal reasons; export roundtrip. Legacy profile behavior; keyboard/touch; required five CSS viewports at DPR1/2, existing SPEC-002 gates retained. |
| R05 Performance | 60 Hz with four loaded refs, three healthy clients and one slow client; maintain SPEC-002 CPU <=50% of one logical core, RSS <=150 MiB under representative load, <=1 Mbit/s typical/client, p95 <=100 ms ingest-to-render and >=50 FPS, 30 min soak, <=5 s shutdown. <=2 MiB per representative loaded reference; bounded cache and work queues. Measure cold reference build, warm lookup, correction cost and offline export separately. Record any unmet threshold; no quiet relaxation. |
| R06 Causality | Prefix-invariance test including altered future suffix and future reset; first-anchor delay, bounded provisional range, anchor revisions, offline/final-replay equivalence on common domain, 0.1x/1x/10x, pause/seek/reconnect, stale correction rejection. Negative control for lookahead leakage. |
| R07 Data lifecycle | v1-to-v2 migration, abort/recovery, old-writer safety, reference/metadata identity including LDX/mapping, invalidation, cache eviction and rebuild, duplicates/overlap/override, writer-lock and read-only regression tests. Raw chunk hashes unchanged. |
| R08 Protocol/security | Version negotiation, v1 behavior explicit, schema/epoch/revision ordering, rate/size/worker limits, viewer/operator authorization, malicious payloads, stale jobs, slow clients and cross-platform shutdown. |
| R09 Semantic integrity | No false PB/BTG; no calibrated accuracy claim, uncertain G units handled, source-specific missing tyre temperatures, ABS/TC status caveat, channel provenance, independent timing absent. Test all status combinations and exports. |
| R10 Engineering | Existing Rust/web/CI/package smoke and replay trace regression tests; pinned synthetic research CI; license/privacy audit with verified tools; actual screenshots synthetic; documentation, ADRs, migration guide, release notes, STATE/HISTORY. Linux and Windows CI on exact candidate. |

Release is replay-only. Native AC EVO, MoTeC i2 timing validation, physical tablet/Wi-Fi, controlled unit/sign verification and actual game performance remain deferred; no release may imply these have passed. Do not merge/tag/publish without separate approval. Do not implement SPEC-004.

## 9. Final phase before v0.0.3 (owner authorization, 2026-12-17)

After the review of candidate `2d78642` (CI 49955561484) and documentation
commit `abd6c18` (CI 49956834592), the owner accepted the architecture,
numerical approach, causal alignment, storage migration, protocol
versioning and conservative presentation in principle and authorized a
final implementation and hardening phase on `spec-003/reference-engine`.
Publication is not authorized; merge, tag, release, SPEC-004 and native
AC EVO integration remain excluded.

### 9.1 Accepted exceptions (original results preserved)

| ID | Exception | Original requirement and result |
|---|---|---|
| EX-001 | R03 anchor count. R03 stays **PARTIAL** with an owner-approved release exception. No threshold, guard or rejection rule may be relaxed or tuned against the failing pair; no further optimization is required for it. | >= 60 accepted anchors per pair; 14 of 15 pairs meet it, one pair has 59. All 15 meet LOAO RMS <= 5 m and normalized-vs-anchored RMS <= 6 m. |
| EX-002 | Bandwidth during accelerated replay. 10x replay is a stress scenario; fidelity is not reduced to meet the typical-use budget. | <= 1 Mbit/s per client for typical subscriptions (unchanged for 1x); measured 4.384 Mbit/s per client at 10x Engineer with four references. |

Mandatory at every replay speed: bounded queues and memory, explicit
backpressure, healthy-client isolation, correct comparison revisions and
epochs, reliable cancellation, bounded shutdown, no silent loss of
reliable protocol events.

### 9.2 Review findings and additions

| ID | Priority | Requirement (summary; ADR) |
|---|---|---|
| CR-012 | Low | Authentication and authorization precede every state-dependent validation on protected routes; unauthorized requests do not reveal epochs, generations, resources, references or the active session. |
| CR-013 | Medium | Comparison preparation and prefix rebuilds never run under the hub lock or on async workers; a result prepared for an obsolete session load, selection request, epoch or generation is never published; rebuild work is bounded and cancellable; trimming runs outside the lock (ADR-0007 amendment 1). |
| CR-014 | Medium | A complete real interval at 1x with four references, 3 healthy + 1 slow clients and real retrospective corrections: average and rolling-peak bandwidth, correction frequency and sizes, CPU, RSS, cadence, browser latency and rendering, isolation, ordering, shutdown. Typical-use targets unchanged. |
| CR-015 | Medium | Bounded, reproducible Windows CI stress on synthetic data (reference preparation and replacement, four-reference comparisons, prefix rebuilds, session switches, seeks, reconnects, cancellation) with working set, private bytes and peaks. Not a substitute for native Windows validation (SPEC-005). |
| CR-016 | Low | Process-wide allocator configuration contract (ADR-0011). |
| CR-017 | P0 | Four-digit PIN pairing as the default for loopback and private LAN binds, single-use, five-minute window, bounded attempts with global lockout, deliberate local rearming; high-entropy codes optional and required for non-private or wildcard binds (ADR-0009). |
| CR-018 | P0 | Simulator-independent track geometry and vehicle-position model, provider interfaces, opt-in position stream, `track.map` widget in the Drive preset; synthetic geometry and positions for development; explicit unavailable state for real MoTeC recordings (ADR-0010). |

### 9.3 Additional gates

| Gate | Required evidence |
|---|---|
| R11 Simplified pairing and authentication security | Backend and browser tests: valid viewer and operator PIN, invalid PIN, leading zeroes, distinct role PINs, automatic role assignment, single use, concurrent consumption, expiry, per-client and global failure limits, distributed guessing, local rearm, invalidation of previous PINs, sessions surviving lockout, viewer rejection on operator routes, CSRF/authorization regressions, private/non-private/wildcard bind policy, optional high-entropy mode, touch and keyboard entry, automatic submission, reconnect without re-entry. Synthetic pairing-screen screenshots with non-production values. |
| R12 Track geometry and position visualization | Data model (serialization, identity, versioning, coordinate systems, open/closed/multiple sections, missing/invalid/stale positions, provenance, bounds, malformed input); rendering (known synthetic positions within a documented tolerance, aspect ratio, zoom, fixed and heading-relative orientation, up to 60 vehicles, own vehicle, bounded trails, no interpolation across discontinuities, no stale marker shown as current); replay and protocol (seek, pause, source switch, epochs, geometry change, reconnect, stale rejection, compatibility, slow clients, shutdown); UI (palette, editor, Drive preset, profile compatibility, persistence, export/import, cursor synchronization where a valid mapping exists, real-MoTeC unavailable state, no synthetic positions in real sessions, viewports at DPR 1/2, keyboard and touch); synthetic screenshots; performance for 1, 10 and 60 vehicles, multiple clients, active comparisons and slow clients. |

R05 additionally requires the CR-014 benchmark and a final 30-minute Linux
soak on the final implementation (real replay with four references,
reference replacement, seeks, session switches, reconnects, dashboard
interaction, pairing and session lifecycle, slow client, explicitly
synthetic map activity with geometry switching and position
discontinuities, client cancellation). Synthetic positions are never
injected into a real MoTeC session.

### 9.4 Accepted limitations of the replay-only v0.0.3

No independently verified real lap boundaries, lap times or track
position; no verified Bridge-to-Gantry timing; about 34-38 % causal live
availability on the real pairs before correction; curvature alignment is
an estimate; no automatic PB or theoretical best; no validated native AC
EVO integration or opponent positions; no learned real track geometry;
existing MoTeC recordings carry no verified world coordinates; MoTeC i2
cross-check outstanding; physical tablet, Wi-Fi latency, Windows Service
and full native Windows resource validation deferred; no vehicle-balance
classification or setup recommendations. The provisional horizon is not
increased to raise availability.

### 9.5 Final acceptance decisions (2026-12-17)

* The independent acceptance review approved the final candidate
  (`c8a85dd`, CI 50024309144) subject to CR-019; CR-012 to CR-018 are
  accepted in principle; publication of v0.0.3 as a replay-only
  pre-release is authorized.
* **CR-014 accepted:** 0.759 Mbit/s per client on average over a complete
  real lap at 1x, 1-s rolling peak 2.45 Mbit/s, 5-s peak 1.12 Mbit/s, 258
  ordered corrections, browser p95 about 33 ms. The temporary correction
  bursts are accepted for v0.0.3; correction fidelity, protocol semantics,
  causality and ordering stay unchanged.
* **Future optimization (not in v0.0.3):** a binary correction encoding;
  re-evaluate the need after validated native position integration.
* **CR-019 (pre-publication, small scope):** owner-only protection of the
  local pairing token file on Windows (explicit protected DACL), a strict
  Host check on the loopback admin listener, and a corrected cookie
  statement (port-specific cookie names avoid collisions; cookies are
  not isolated by port). ADR-0009 amendment 1.
