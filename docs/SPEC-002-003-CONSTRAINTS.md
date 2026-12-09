# Constraints for SPEC-002 and SPEC-003 (from SPEC-001 findings)

Status: **input for later milestones, nothing here is implemented.** These
constraints come from the owner's real MoTeC data (`docs/data/MOTEC-INVENTORY.md`)
and from the SPEC-001 review (`docs/evidence/SPEC-001.md`). SPEC-002 and
SPEC-003 must address each one or record an explicit decision against it.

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
