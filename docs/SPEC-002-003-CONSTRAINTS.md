# Constraints for SPEC-002 and SPEC-003 (from SPEC-001 findings)

Status: **SPEC-002 resolution recorded below (v0.0.2); SPEC-003 items
open.** These constraints come from the owner's real
MoTeC data (`docs/data/MOTEC-INVENTORY.md`) and from the SPEC-001 review
(`docs/evidence/SPEC-001.md`). SPEC-002 and SPEC-003 must address each one or
record an explicit decision against it.

## Data facts

| # | Fact (verified on the owner archive) | Consequence |
|---|---|---|
| D1 | **42 of 66 LD files contain samples.** 24 are header-only (channel headers, no samples) and import as empty sessions with a note. | Catalog views, reference selection and statistics must exclude or label empty sessions. They are not zero-length laps and not errors. |
| D2 | **Overlapping recordings.** Several BMW recordings share identical leading lap sequences with growing durations. They look like successive exports of one session (unverified). | Session, lap and driving-time totals, PB candidates and reference lists must not count the same driving twice. Detecting overlap needs a documented rule (e.g. identical leading samples or lap sequences) plus an owner override. Files must not be merged or deleted. |
| D3 | **Mixed native rates: 20, 60, 100 and 200 Hz** within one file. The same channel can have different rates in different files (`WHEEL_SPEED_*`: 100 or 200 Hz). | Every channel keeps its own timebase. Cross-channel views and calculations must state how they align (sample-and-hold, interpolation) and at which rate. No global resampling of stored data. |
| D4 | **The display rate is independent of the native rate.** SPEC-002 shows 30 or 60 Hz. | Display decimation and coalescing happen only in the fan-out to clients. Recording, storage, replay and analysis use the native samples. A 200 Hz channel is not reduced to 60 Hz anywhere but on screen, and a 20 Hz channel is not shown as if it were measured at 60 Hz (no invented intermediate samples). |
| D5 | **No position or distance channel.** No GPS, lap distance or track position exists in any file. | Distance-indexed traces and position-based deltas cannot use a measured position. Views that need position show it as unavailable. |
| D6 | **Every lap boundary is uncertain.** Laps come from LDX beacon markers in 15 of 42 sidecars. The marker time unit (µs) is inferred, not verified. Derived "laps" on Touristenfahrten range from about 43 s to 530 s, so not every interval is a full lap. The other 27 sidecars have no timed markers. | No lap is a PB candidate until its boundaries are verified. UI and reports label laps `Uncertain`. Touristenfahrten is treated as point-to-point until verified (TELEMETRY.md). |
| D7 | **`LAP_BEACON` semantics are unknown.** Every file has it (100 Hz, unit `..`). It is not used today. | Before it is used for lap boundaries, its meaning must be established against the LDX markers and, if possible, MoTeC i2 or in-game timing. Record the method and result as evidence. |
| D8 | **Integrated speed is only an approximate distance.** Integrating `SPEED` (60 Hz, m/s) gives a distance estimate that drifts (wheel slip, pit lane, off-track, start offset) and is not a verified track position. | Any integrated distance is a `Derived` channel with algorithm, version and inputs, carries a confidence or error estimate, and is never labelled as a measured position. Deltas built on it carry the same label. SPEC-003 R01 to R03 must quantify the error before comparisons are presented as reliable. |
| D9 | **Native AC EVO is deferred.** No shared-memory ABI has been verified and no native recording exists (`docs/ACEVO-ABI.md`, SPEC-005). | SPEC-002 runs on replayed MoTeC data only. Nothing may claim live AC EVO support or show invented native channels. |

## Runtime constraints for the SPEC-002 server

| # | Constraint | Source |
|---|---|---|
| S1 | The server is a long-running store user. It opens read-only handles for catalog queries and replays, and a read-write handle only to import. It must not hold the store write lock between operations. The store lock is per operation, so CLI imports continue to work while the server runs. | CR-001, `docs/STORAGE.md` |
| S2 | Imports from the server and CLI are serialized by the store lock. A request must handle `StoreError::Locked` (report it, retry later) instead of waiting forever. | CR-001 |
| S3 | A server holding a read-write handle recovers stale import leftovers automatically before each import, so it does not need a restart after a crashed CLI import. | CR-001 |
| S4 | Browser or WebSocket replay controls go through `ReplayController::try_send`. `ControlError::Full` is reported to the client as an explicit "busy, retry" answer. If seeks should be coalesced (e.g. scrubbing), the server does it explicitly and documents it. | CR-002, `docs/REPLAY.md` |
| S5 | Stopping a replay (client disconnect, session switch, shutdown) uses `cancel()` or `shutdown()`, which work even when the queues are saturated. | CR-002 |
| S6 | A slow or disconnected client must not stall a replay that other clients watch. Client fan-out needs its own bounded, coalescing buffer per client in front of the replay's output queue. | ARCHITECTURE.md, SPEC-002 S02 |
| S7 | The store must be on a local file system. | `docs/STORAGE.md` |

## SPEC-002 resolution (v0.0.2)

Evidence: `docs/evidence/SPEC-002.md` §5. Test names refer to
`crates/telemetry-server` (Rust) and `web/tests/e2e` (Playwright).

| # | SPEC-002 handling | Evidence | Status |
|---|---|---|---|
| D1 | The catalog marks header-only sessions as empty ("empty (header only)"); they cannot be selected or played. | `catalog_refreshes_after_cli_import_and_empty_session_is_not_playable`; e2e `empty sessions are listed as empty and cannot be selected` | addressed |
| D2 | Records stay independent. The catalog flags a *possible* overlap when sessions share car and lap-0 boundaries and names the rule; nothing is merged, deleted, summed or ranked. Robust deduplication and owner override: SPEC-003. | `catalog.rs` `mark_overlaps`; e2e catalog rendering test | addressed for SPEC-002; dedup deferred to SPEC-003 |
| D3 | Every channel keeps its native timestamps on the wire and in the browser ring. Widgets show the nominal rate and cadence kind. Plots state that lines join samples; G-G pairs samples within a documented tolerance (default 25 ms) without interpolation. No stored data is resampled. | `stream_handshake_and_native_samples_unchanged`; `docs/WIDGETS-002.md`; e2e `invalid (NaN) is distinct from a valid zero …` | addressed |
| D4 | 30/60 Hz is a fan-out cadence only. Decimation happens per client in the hub, keeps real min/max samples and every invalid/gap marker, and is flagged in the frame. Store, replay and native timestamps are unchanged. | `decimation_keeps_extremes_markers_and_order`, `decimation_never_bridges_markers`, `ten_x_replay_is_decimated_with_real_samples_and_counts` | addressed |
| D5 | No distance or position view exists. The delta widget is a disabled placeholder ("unavailable … arrive with SPEC-003"). | e2e preset/evidence screenshots | addressed (no position claims) |
| D6 | Lap intervals are shown as "intervals · uncertain" in the catalog and "Uncertain" in the timeline. There are no PB candidates or lap comparison. | `SessionCatalog.svelte`, `SessionTimeline.svelte`; real-data e2e | addressed |
| D7 | `LAP_BEACON` is not used by the server or dashboard. | code search | deferred to SPEC-003 (unchanged) |
| D8 | No integrated distance is computed. | code search | deferred to SPEC-003 (unchanged) |
| D9 | Replay only. The UI shows a REPLAY badge with "stored MoTeC replay (not a live simulator)"; no native channels are invented. | release notes; e2e screenshots | addressed |
| S1 | The server opens the store with `Store::open_read_only` for catalog and replay and never takes the writer lock. | `catalog.rs`; `catalog_refreshes_after_cli_import_and_empty_session_is_not_playable`; soak CLI import while serving | addressed |
| S2 | The server never imports (no browser import). CLI imports run concurrently. | as S1 | addressed (not applicable to the server) |
| S3 | Not applicable: the server holds no read-write handle. Stale import leftovers are recovered by the next CLI import, as in SPEC-001. | as S1 | not applicable |
| S4 | Browser commands go through `ReplayController::try_send`. `ControlError::Full` becomes a `busy` rejection (HTTP 429) the client can retry. Seeks are not coalesced. | `replay_controls_epochs_and_staleness`, `source_switch_and_shutdown_under_load_with_stuck_clients` | addressed |
| S5 | Stop, session switch and server shutdown use `cancel()`/`shutdown()`. Shutdown with saturated client queues finishes in under 5 s. | `shutdown_with_clients_is_bounded`, `source_switch_and_shutdown_under_load_with_stuck_clients` | addressed |
| S6 | Each client has a replaceable frame slot (2) and a bounded reliable queue (32). A client that overflows the reliable queue is closed (4408) and must resync. Other clients keep their cadence. | `fanout_slow_client_does_not_stall_healthy_clients`; bench and soak slow client | addressed |
| S7 | Documented in `docs/OPERATIONS.md` §5 and `docs/STORAGE.md`. | docs | addressed (documented) |


## SPEC-003A research findings (2026-12-11)

Research only; nothing is implemented. Evidence: `docs/evidence/SPEC-003A.md`.

| # | Finding | Document |
|---|---|---|
| D2 | Exact relation model (identical-file, identical-data, prefix, partial-overlap, distinct): 38 prefix and 2 identical-data pairs, 6 families, 27 unique-driving recordings of 42. Proposed for SPEC-003B with an owner override | `docs/research/SESSION-OVERLAP.md` |
| D5 | Confirmed: no position channel. Alignment can only use reconstructed distance and curvature anchors; accuracy is not verifiable on real data | `docs/research/REFERENCE-ALIGNMENT.md` |
| D6 | Marker unit µs with zero offset (inferred, 38 coincidences); one beacon line at ≈ 59 km/h; 6 consistent-complete laps, 0 verified; reset (respawn) rule; layout identity not in the LD header | `docs/research/LAP-BOUNDARIES.md` |
| D7 | `LAP_BEACON` is zero in all 42 non-empty recordings; unusable | `docs/research/LAP-BOUNDARIES.md` |
| D8 | Integrated SPEED: trapezoid error ≤ 3 mm per 22 km at 60 Hz (synthetic); real lap distances agree within 0.115 %; SPEED scale error dominates and is bounded only to about ±2 % | `docs/research/REFERENCE-ALIGNMENT.md` |

## SPEC-003B handling (candidate, 2026-12-16)

| # | SPEC-003B handling | Evidence | Status |
|---|---|---|---|
| D2 | Relation model `overlap-1` (identical-data, prefix, partial-overlap, distinct, not-evaluated) indexed at import with sample-by-sample verification; families by union-find; owner split/merge/representative overrides (audited, reversible); statistics and layout medians use family representatives; duplicates are labelled, never merged or deleted. The SPEC-002 catalog flag (`mark_overlaps`) is unchanged for v1 clients | `index.rs`, `tests/service.rs` (`overlapping_recordings_form_a_family`); R03 real corpus: 38 prefix + 2 identical-data pairs, 6 families, 27 unique recordings, identical to the research | addressed |
| D5 | Distance views exist only against the reference's own odometer and are labelled estimated ("anchored" = matched curvature features, not a verified position) | `docs/WIDGETS-002.md` §8 | addressed |
| D6 | Intervals are classified (`laps-1`); "consistent (unverified)" is the best class; no PB, no lap comparison claim, marker-to-marker durations are not lap times | `intervals.rs`, formatter tests, e2e | addressed |
| D7 | `LAP_BEACON` is read only to report "all zero (no timing evidence)"; it never defines a boundary | `intervals::facts`; R03 (all zero in the corpus) | addressed (not used for timing) |
| D8 | Integrated distance is the versioned rule `odometer-1` (gap-aware trapezoid, bridged gaps flagged as estimates), stored with every result; comparisons carry quality, heuristic scale and rule versions; R01-R03 quantify synthetic error and real-data consistency (`docs/evidence/SPEC-003B.md`) | `odometer.rs`, R01-R03 | addressed (estimate, not a measured position) |
