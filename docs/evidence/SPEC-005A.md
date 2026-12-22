# Evidence: SPEC-005A — native AC EVO acquisition (v0.0.4 candidate)

Branch `spec-005/native-acquisition` from `main` = `f23594a` (v0.0.3).
Host for everything below unless stated: think3 (i7-6600U, 4 threads,
19 GiB RAM, Linux, glibc 2.39), 2026-12-22. No real capture data, private
path, recording name, player name or real screenshot is in this document
or in the repository. Captures are named A to D with the SHA-256 prefix
of the file.

**Reading guide.** Four kinds of statement are kept apart: *implemented*
(code exists), *tested synthetically* (project tests with the synthetic
game), *tested with real recordings* (the owner's captures, analysed on
think3), *tested on the gaming PC* (owner-operated, with the candidate).
The first three exist. The fourth exists only as the owner's captures
made with the released v0.0.3 recorder; the candidate itself has not run
against the game yet.

## 1. Gate status

| Gate | Status | Why |
|---|---|---|
| A-N01 ABI report from the rig, three mappings, ordinary-user read-only access | **PARTIAL** | Versioned ABI report from real rig captures exists (ledger-1, §2, §3); all three mappings observed with their sizes. Missing: the Windows version, and a statement by the owner that the recorder ran in a non-elevated shell (the capture guide prescribes it; it is recorded here as owner-operated, not verified by the project). |
| A-N02 verified real captures, complete/partial evidence, bounded capture, deterministic raw replay; tests for truncation, corruption, counters, gaps, stale data, reconnect | **PASS** | Four real captures verified frame by frame with the project's format implementation, complete and ordered (§2.1); bitwise identical decoding on repetition and identical stored-replay trace hashes (§2.6); truncation and corruption reported on private copies of a real capture; the synthetic test set covers the listed failure modes (§4). Remark: the real captures are format version 1 from the v0.0.3 recorder; a version 2 capture made by the candidate on the rig belongs to A-N04/A-N05. |
| A-N03 core channels validated by HUD/controlled tests and MoTeC cross-check; unavailable channels and compatibility policy documented | **PARTIAL** | MoTeC cross-check done for speed, engine speed, gear, throttle, brake and 20 further channels on pedal-event alignment (§3); steering defined as a normalized input; unavailable channels and the compatibility policy documented (`docs/ACEVO-ABI.md`). Missing: HUD comparison and controlled tests (reverse/neutral, brake bias change, TC/ABS levels), one car and one build only. |
| A-N04 live core telemetry in the existing dashboard on the gaming PC | **BLOCKED** | Needs the owner to run the Windows candidate (runbook step 1). Real captures replay through the dashboard on think3 and the live path works on the synthetic game (§6); neither is live rig evidence. |
| A-N05 preliminary Windows resource and capture measurements | **BLOCKED** | Needs the owner (runbook steps 5, 7, 8). Linux numbers on the synthetic game are in §7 and do not count. From the real captures only the v0.0.3 recorder's tick intervals are known (§2.1). |
| A-N06 full regression, privacy, licensing, candidate engineering checks | **PARTIAL** | Local gates pass on the candidate code (§8, §9); native support is restricted to the validated build and to fields the ledger supports. The CI run and the artifact of the candidate commit are given with the handoff and recorded here with the next change (§10). No tag, merge or release. |

## 2. Real captures: what was reproduced

Inputs: the SPEC-005A overlay archive (sha256 `be9c3d350d8a…e835fd`), the
capture archive (sha256 `3e43ee408186…064ba670`, 11 entries: four raw
recordings, three inspect reports, one MoTeC LD/LDX pair, one game replay
file) and the SPEC-001 MoTeC archive (`c9cdbe3c…`, unchanged). The capture
archive was inventoried before extraction and extracted once into the
private input directory; the originals are kept.

### 2.1 Integrity and capture completeness

`simtel raw-inspect` / `raw-decode` (release build of the candidate) and
the private test `real_captures` (§4):

| Capture | sha256 prefix | Layout | Span (s) | Snapshots | Overruns (longest) | Tick interval p50 / p95 / p99 / max (ms) | Integrity |
|---|---|---|---|---|---|---|---|
| A | `213f867c2fea9fce` | GP | 30.0 | 9,000 | 0 | 10.00 / 10.04 / 10.15 / 12.8 | every frame verified, complete, ordered |
| B | `a1770bd324e92826` | GP | 180.0 | 54,000 | 3 (13.2 ms late) | 10.00 / 10.05 / 10.14 / 20.1 | same |
| C | `d404c3356f72d8fa` | GP | 900.2 | 270,000 | 4 (142.6 ms late) | 10.00 / 10.05 / 10.14 / 152.0 | same |
| D | `6d72b562c35c1a40` | Touristenfahrten | 1,500.1 | 450,000 | 9 (18.9 ms late) | 10.00 / 10.05 / 10.12 / 28.5 | same |

The three hashes the owner expected (A, B, C) match; D was computed here.
Format version 1, producer `telemetry-acevo 0.0.3`, requested 100 Hz, no
counter configured (consistency `unchecked`), captured sizes 4096 / 8192 /
4096 bytes, no unavailable region. The three inspect reports supplied by
the owner (B, C, D: frame counts, kinds, spans, no issue) agree with this
verification. The longest physics sampling interval is 152 ms (capture
C), as the owner reported.

Static region: interface `1.0`, game build `0.10.2`; the car, track and
layout texts read as what the owner drove. Compatibility result of the
decoder: `supported` on all four.

### 2.2 Producer cadence (not the capture rate)

| | Physics counter | Graphics counter |
|---|---|---|
| updates per second while updating | 333.33 (A, B), 333.32 (C); D 333.6 including the respawn intervals | 58.9 (A), 59.6 (B), 59.7 (C), 59.8 (D) |
| advance per 10 ms observation | 3 (two thirds of the observations) or 4 | 1 for 99.99 %; 40 % of the polls saw no new graphics data |
| backward steps | 0 | 0 |

At 100 Hz polling, 67 to 70 % of the physics updates were not captured
(for example 210,051 skipped updates against 89,994 unique observations
in capture C). The captures are a polled subset and are not lossless.
Unique observations: physics 99.9 to 100 per second, graphics 58.9 to
59.8 per second.

### 2.3 The owner's preliminary findings

| Finding | Result |
|---|---|
| three readable regions, sizes 4096/8192/4096 | **reproduced** |
| snapshot counts and overruns (0 / 3 / 4 / 9) | **reproduced** |
| physics about 333 Hz, graphics about 59–60 Hz | **reproduced** (§2.2) |
| field offsets 0 to 656 of the physics region | **reproduced** for every field examined (§3) |
| steering about −258° per unit against MoTeC | **reproduced**: −258.00° per unit (r −0.999998); additionally the graphics degrees field is +336° per unit, so neither is taken as the wheel angle |
| suspension travel in metres, G channels in g | **reproduced** (suspension ×1000 = MoTeC mm; lateral g slope 0.995) |
| brake bias 0.57, MoTeC front torque fraction about 57 % | **reproduced**: 0.57 natively; MoTeC fraction 0.5707 (p05 0.570, p95 0.573; 13,027 samples) |
| TC/ABS flags at 672/676 constant zero while MoTeC shows interventions | **reproduced**, and **resolved**: the intervention indicators are at physics 204 and 252 (and graphics 45/46). The fields at 672/676 are `contradicted` |
| position candidate at graphics 3124; path lengths 2145.79 m and 34,062.84 m against speed integrals 2145.77 m and 34,063.66 m; median distance to the contact-point mean 0.38 to 0.45 m | **reproduced**: 2,145.79 m / 34,062.85 m against 2,145.77 m / 34,063.66 m; median distance 0.379 m (B), 0.398 m (C), 0.396 m (D) |
| two position jumps of about 3,537 m and 2,431 m | **reproduced**: 3,537.1 m and 2,431.2 m, at the two respawns |
| lap timing candidates; 444,345 ms and 403,089 ms on Touristenfahrten | **reproduced** (§2.5) |
| MoTeC offsets about −50.358, −50.008, −48.2, −46.268 s, not constant | **reproduced** (−50.359, −50.009, −48.180, −46.267 s) and **explained** (§2.4) |
| brake bias "transient abnormal or zero values near respawns" | **reproduced** and characterized (§2.5); the decoder no longer lets them through |

Nothing the owner reported was contradicted.

### 2.4 Synchronization with the MoTeC export, and why the offset changes

Capture D and the MoTeC export of the same run (66 channels at 20 to
200 Hz, 1,271.4 s) were aligned on **throttle minus brake** only (20 s
windows every 5 s, full-range correlation at least 0.98, refined at
1 ms). Speed was not used, so the speed comparison in §3 is independent
of the alignment.

On the capture clock the offset (capture minus export time) forms four
plateaus: −50.359 s, −50.009 s, −48.180 s, −46.267 s (spread within a
plateau at most 13 ms). The export started about 50 s before the capture
and ended about 275 s before it.

The cause of the changes is established:

1. **The export's clock is simulation time** (the physics step count,
   3 ms per step), not wall time. On that clock the offset is constant
   for the whole stretch before the first respawn (−50.358 s over 123
   windows, spread 11.7 ms). The 0.35 s change on the capture clock
   happens where the simulation ran slower than real time: 331.0 steps
   per second instead of 333.3 around 280 to 300 s, with observation
   gaps of up to 70 ms (game hitches).
2. **The export records nothing during a respawn.** Its clock skips the
   whole transition: 1.83 s and 1.91 s of capture time, the two intervals
   in which the graphics status field is 3 (1.78 s and 1.87 s by the
   capture) plus a few frames. On the step clock the skips are 3.66 s and
   3.83 s, because the counter runs at about twice its rate while the
   region is zero-filled (1,221 steps the first time).

An earlier version of this analysis used a step length biased by those
double-rate intervals (2.98 ms instead of 3.00 ms), saw the offset drift
on the step clock and wrongly concluded that the export does not follow
it; the step length is now the reciprocal of the median rate over 10 s
windows.

Synchronization uncertainty: at most 12 ms of spread within a plateau;
the sampling periods are 10 ms (capture) and 16.7 ms (export). Three
seconds around each respawn are excluded from every comparison.
19.9 minutes are compared.

MoTeC beacons and the native lap timer mark different places: the four
beacons map to capture times 16.4, 509.1, 668.2 and 775.1 s, the native
timer restarts at 33.9, 526.5, 685.8 and 792.5 s, 17.3 to 17.5 s later
each time.

### 2.5 Respawns, timing and position (diagnostic only)

A respawn in capture D (two of them, at about 652 s and 762 s) looks like
this in the physics region: one last observation with a single counter
step and a slightly lower brake bias; about 1 s with a stopped counter
while the brake bias ramps to zero; about 0.8 s zero-filled with the
counter running at twice its rate; about 2 s with a stopped counter while
the bias ramps back to 0.57; then normal data. In the graphics region the
status field is 3 for the first 1.8 s, the vehicle coordinates jump, and
the pit flags are set. 594 observations changed without a counter
advance, 177 were zero-filled; none of them is decoded, and the brake
bias is taken from the electronics block of the graphics region, which
shows 0.57 in all 153,000 observations.

Timing candidates (not used): on the GP layout the timer restarts at one
place (within 1 m) and the capture time between restarts equals the next
last-lap value within 5 ms for all five laps (127.296 to 139.986 s); the
best-lap field stays 0 because every lap was invalidated. On
Touristenfahrten the timer ran 492.6 s and 450.1 s between restarts
while the last-lap field shows 444.345 s and 403.089 s, about 47 to 48 s
less: the two fields describe different stretches. None of this is an
official lap time before the HUD comparison of SPEC-005B.

Geometry candidates (not used): contact points give a wheelbase of
2.917 m and a track of 1.80 m; the published wheelbase of the car is
2,917 mm. Rolling radius from speed and wheel angular speed: 0.336 m
front, 0.344 m rear.

### 2.6 Deterministic raw replay on the real captures

* `raw-decode` twice on each capture: bitwise identical samples
  (`real_captures` test; NaN-safe comparison).
* `simtel import` of B, C and D into a private store: `native_raw`
  sessions with 28 channels and 0.50, 2.48 and 4.12 million samples in
  2.7, 12.0 and 19.9 s (peak RSS 20, 51 and 79 MiB);
  `simtel verify` clean; `simtel replay --virtual-clock` twice per
  session: identical trace hashes.
* The stored real sessions replay through `simtel serve` and the stock
  Drive and Engineer layouts (private screenshots, not committed): the
  layouts' `motec.*` ids resolve to the native channels; the steering
  plot says "not in session".
* Private copies of capture B: cut at 15 MB, the reader reports
  `truncated tail` and decodes the 112.9 s before it (exit 1); with one
  flipped byte it reports `checksum mismatch` at that frame (exit 1).

## 3. Field validation against MoTeC (capture D) and internal checks

Comparison on the alignment of §2.4; 71,464 samples for 60 Hz channels,
23,822 for 20 Hz channels. "Internal" means a check inside the captures
(B, C, D) without MoTeC.

| Quantity | Native field | Result | Class |
|---|---|---|---|
| Speed | physics 28, km/h | MoTeC slope 1.00000, RMS 0.006 m/s, p99 0.015 m/s. Internal: equals the velocity vector magnitude (RMS 0.015 m/s); its integral equals the contact-point path within 0.005 % over 34 km | cross-checked |
| Engine speed | physics 20 | slope 1.0001, RMS 12 rpm, r 0.99993 | cross-checked |
| Gear | physics 16, index | MoTeC gear = index − 1 in 23,288 of 23,822 samples (forward 1 to 6, reverse −1 in 140 samples); the rest are shifts (index 1). Internal: one rpm/speed ratio per index 2 to 7, decreasing | cross-checked |
| Throttle, brake | physics 4, 8 | slopes 1.005 and 0.997, RMS 1.1 % and 0.5 % (MoTeC stores whole percent), r 0.9997 and 0.9998. Used for the alignment (offset only) | cross-checked |
| Fuel | physics 12, L | slope 1.00001, RMS 0.0008 L | cross-checked |
| Tyre pressure ×4 | physics 88, psi | r 1.0000, RMS 0.0002 to 0.0004 psi on the own wheel; other wheels r at most 0.95 | cross-checked, order LF RF LR RR |
| Tyre air temperature ×4 | physics 152, °C | equals MoTeC TYRE_TAIR: r 1.0000, RMS 0.002 to 0.004 K | cross-checked |
| Suspension travel ×4 | physics 184, m | ×1000 = MoTeC mm: r 0.994 to 0.996, RMS 0.7 to 0.9 mm; other wheels r at most 0.71 | cross-checked |
| Slip ratio ×4 | physics 640 | r 0.993 to 0.9998, RMS 0.004 to 0.010 | cross-checked |
| Wheel angular speed ×4 | physics 104, rad/s | × rolling radius = MoTeC wheel speed, r 1.000 | corroborated (not decoded) |
| Lateral acceleration | physics 44, g | MoTeC G_LAT slope 0.995, r 0.980. Internal: speed × heading rate = −9.8 m/s² per unit | cross-checked |
| Longitudinal acceleration | physics 52, g | Internal: d(speed)/dt = 9.73 m/s² per unit, r 0.98 to 0.99. MoTeC G_LON (20 Hz): same sign, slope 0.77, r 0.84 | corroborated |
| TC intervening | physics 204 (0.0/1.0) | all 231 MoTeC "on" samples covered; 34 further native pulses | cross-checked |
| ABS intervening | physics 252 (0.0/1.0) | all 74 MoTeC "on" samples covered; 130 further native pulses | cross-checked |
| Fields at 672 / 676 | i32 | zero in all 258,000 unique observations | contradicted |
| Brake bias | graphics 1880 (and physics 564) | 0.57 in every observation; MoTeC front torque fraction 0.5707 | corroborated (one setting) |
| Steering | physics 24 | MoTeC STEERANGLE = −258.00° × value, r −0.999998; graphics degrees = +336.3° × value | corroborated as a normalized input |
| Clutch | physics 364 | 1 − MoTeC pedal, r −0.9997 | corroborated (not decoded) |
| Ride height ×2 | physics 268, mm | MoTeC AERO_HEIGHT0/3: slope 1.001, r 0.9996, RMS 0.3 mm | corroborated (not decoded) |
| Heading | physics 208, rad | rate = −0.999 × MoTeC yaw rate, r −0.996 | corroborated (not decoded) |
| Field at 716 ×4 | described as brake torque | proportional to the MoTeC torques (r 0.997) but dimensionless (0 to 0.56) | candidate, renamed |

The MoTeC channels sampled at 20 Hz miss short pulses; the additional
native TC/ABS pulses are expected and were not examined one by one.

Supported for decoding: interface version `1.0` with game build `0.10.2`
only (any other build: `untested_build`, decoded only on request and
unverified; any other interface: `unsupported`). Channel support matrix
with classes: `docs/ACEVO-ABI.md` and the generated ledger.

### What was implemented

Commits on the branch: `a9e70bd` (specification overlay, roadmap, v0.0.3
record), `a8dfc12` (ADR-0012 to ADR-0014), `1c7c8ce`, `6744f3f`,
`e64180b` (adapter), `c6ef8e6` (server), `2abc87e`, `5ffa9a1` (CLI),
`7214032` (dashboard), then the evidence-based ledger and this document.

| Area | Implemented |
|---|---|
| ABI ledger | 68 fields of interface 1.0 with offset, type, unit, convention, sentinel behaviour, cadence, provenance, validation, uncertainty, confidence, personal flag; generated document `docs/abi/` kept identical by a test |
| Decoder `acevo-decoder-2` | identity and compatibility from the static region; 28 channels from the physics and graphics regions, each with its own observation time; duplicates, skipped updates, wrap, reset, stopped counter, zero-filled, short, inconsistent and out-of-range handling; stale detection; epochs |
| Acquisition | read-only polling with open retry, stale reopen, explicit unavailable/overrun observations, tick-interval statistics; Windows provider over `OpenFileMappingW(FILE_MAP_READ)` |
| Raw format | version 2 (regions that open late, recorder gaps, exact unchanged markers), streaming verifying reader for versions 1 and 2 |
| Recorder | bounded queue and writer thread, size limit, free-space floor, close bounded by progress |
| Live source and hub | bounded event queue; hub live mode with source states, epochs, snapshots, command rejection, channel resolution by canonical role |
| Raw replay | `raw-inspect`, `raw-decode`, `import FILE.straw` into `native_raw` sessions through the same decoder |
| CLI | `raw-record` on the new engine, `acevo-abi`, `serve --source acevo [--record]`, research export `raw-decode --dump-fields` |
| Dashboard | LIVE/REC indicators, source states and banners, value states for a non-delivering source, aliases, gear labels |
| Research | `research/acevo/analyze.py` (internal consistency and MoTeC comparison on private exports) |
| Owner material | runbook `docs/capture/RUNBOOK-005A.de.md` |

## 4. Automated tests

| Suite | Tests | Covers |
|---|---|---|
| `telemetry-acevo` unit | 6 | ledger well-formedness (alignment, no overlaps, personal fields never decodable), synthetic producer determinism, script parsing, region contract |
| `telemetry-acevo/tests/native.rs` | 18 | literal-offset decoding; a session that starts without a readable car model text; personal markers never leave the decoder; unsupported interface, untested build, malformed and empty static region; truncated, zero-filled, inconsistent, NaN and out-of-range observations with a valid zero kept; duplicates, skipped updates, 32-bit wrap, reset; stale, gap on resume, disconnect, reconnect, identity change; acquisition waiting, connect, overrun, torn copies, exit detection through stale reopen, reconnect; version 2 roundtrip, dedup == unchecked after decoding, report rates; truncation, corruption, missing End, unknown version, bounded sizes, sample limit; stalled disk never blocks acquisition and every lost observation is in a gap frame; bounded close on a dead disk; limits and write errors; version 1 files of the v0.0.3 recorder; **live decoding equals raw replay of its own recording sample for sample**; slow consumer; real-time synthetic game (on Windows through real named mappings) |
| `telemetry-acevo/tests/recorder.rs` | 5 | the version 1 discovery recorder (unchanged) |
| `telemetry-acevo/tests/real_captures.rs` | 1 (**private data**; reports a skip without `SIMTEL_ACEVO_CAPTURES`, so it passes trivially in CI) | on the four real captures: every frame verified, complete, ordered; producer cadence; `supported`; one session; value ranges of the cross-checked channels; constant brake bias (no respawn transient reaches the output); bitwise identical second decode. Result on think3: passed, 56 s (release) |
| `telemetry-server/tests/live.rs` | 5 | lifecycle, epochs, aliases, snapshots; command rejection, capabilities; unsupported and dead sources; stalled client isolation; native adapter end to end with recording, exit, restart, bounded shutdown, no personal data in client-visible output |
| `telemetry-server` unit | +1 | alias table against the canonical catalog |
| `telemetry-cli` unit | 2 | generated ledger document identical to the table; file-name time stamp |
| vitest | +3 (96) | value states incl. live source reasons, valid zero |
| Playwright | +1 (90 passed, 1 skipped private) | live dashboard on the synthetic game: waiting, live values through the stock Drive layout, disconnect, reconnect |

Negative controls and what they caught during the work:

* The synthetic producer writes at literal offsets, independent of the
  ledger; decoding tests compare against those literals.
* `closing_a_recorder_on_a_dead_disk_is_bounded`: before the fix a recorder
  whose disk never returned blocked shutdown forever. The defect showed up
  as a hung test binary (20 min) in the first full-suite run, after a too
  strict assertion (queue high-water 16 instead of 17) failed under load
  and the unwinding test deadlocked in `Drop`. That run is invalid and was
  killed; both the assertion and the defect were fixed, and the full suite
  was run again from the start.
* First recorded synthetic capture reported non-monotonic capture times
  (control frames were stamped with the tick time, data frames later):
  fixed in the acquisition loop; `raw-inspect` reports `monotonic`.
* The producer-rate estimate was wrong for a producer slower than the
  polling rate (60 Hz graphics reported as 200/s): fixed, with a test.
* The Windows type-check of the adapter (cross target with a stubbed
  compression crate, no C toolchain needed) found two Windows-only lint
  errors before CI did.
* The private real-capture test failed twice before it passed, both
  times usefully: it found a brake-bias transient at a respawn that the
  first evidence-based decoder still let through (one observation with an
  advancing counter; the bias is now taken from the electronics block),
  and it exposed that its own determinism check compared NaN values with
  `==` (now bitwise).
* A full-suite run failed in `live_source_equals_raw_replay_of_its_own_recording`
  under load: closing the recorder gave up on a healthy writer that was
  still draining a large queue after 3 s, so the recording had no End
  frame. Closing is now bounded by progress (3 s without progress, 30 s
  in total). Four repetitions of the suite under full CPU contention
  passed afterwards; the failed run is not counted.

## 5. Raw replay determinism and integrity (synthetic; real data in §2.6)

`scripts/smoke-release.sh target/release/simtel 0.0.4` (also run in CI on
Linux and Windows on the exact packaged binary): SPEC-001 trace hash
`510476702e36413bd5d4d2a0f164cb571b79782df45b6c098f4804a8f0118834`
unchanged; a 5 s synthetic recording at 200 Hz verifies (`version 2`,
complete, monotonic, no issue), decodes to the same trace hash twice, an
untested build is refused and decodes only with
`--accept-untested-build`, the imported `native_raw` session replays to
the same hash twice; the live server goes `waiting` → `live`, serves
protocol 1 and 2 clients and leaves a recording whose frames all verify.

## 6. Live dashboard (synthetic game, not the rig)

Playwright Chromium 1280×800: before the game `LIVE · waiting · REC`,
banner, values `—` "waiting for game", no playback controls; with the
game speed between 55 and 245 km/h through the stock `motec.SPEED`
widget (resolved to `acevo.speed`, canonical `vehicle.speed`, verified
per the ledger), gear 1–6 without a caveat, map "not validated"; after
exit `disconnected`, banner, values held and labelled; after restart a
higher epoch and current values; no console error, no off-origin request.
Screenshots are synthetic test artifacts (CI artifact, not committed).

Real data in the dashboard exists as stored replay only (§2.6).

## 7. Preliminary measurements — Linux, synthetic game (NOT Windows)

`python3 scripts/bench-live.py --bin target/release/simtel --seconds 30`,
release build of the candidate, polling 200 Hz, 28 channels. The
synthetic producer (1 kHz thread writing three regions) runs inside the
measured process, so CPU is an upper bound for the reader. These numbers
say nothing about Windows, the real game or its frame rate.

| Configuration | CPU (% of one core) | RSS max (MiB) | Tick interval p50 / p95 / p99 / max (ms) | Overruns | New physics obs./s | Recorder | Clients: frames/s, interval p95 / p99 (ms), Mbit/s | Shutdown (s) |
|---|---|---|---|---|---|---|---|---|
| waiting (no game) | 2.1 | 9.3 | 5.00 / 5.27 / 5.46 / 7.5 | 1 | 0 | — | — | 0.07 |
| acquisition | 3.3 | 9.8 | 5.00 / 5.28 / 5.37 / 10.7 | 2 | 199.9 | — | — | 0.02 |
| acquisition + recording | 5.6 | 10.5 | 5.00 / 5.33 / 5.38 / 7.2 | 0 | 199.8 | 82.1 kB/s, 0 lost, queue high-water 9 | — | 0.02 |
| acquisition + 1 client | 3.9 | 10.5 | 5.00 / 5.35 / 5.42 / 8.7 | 0 | 199.8 | — | 60.02; 17.6 / 17.9; 0.93 | 0.02 |
| acquisition + 3 clients | 4.8 | 11.0 | 5.00 / 5.36 / 5.39 / 7.1 | 1 | 199.7 | — | 60.02 each; 17.7 / 18.0; 0.93 | 0.02 |
| recording + 3 clients | 7.0 | 11.6 | 5.00 / 5.35 / 5.38 / 11.7 | 2 | 199.8 | 82.0 kB/s, 0 lost, queue high-water 6 | 59.99 each; 17.7 / 18.1; 0.93 | 0.02 |

Event-queue drops: 0 in every run. RSS was flat within each 30 s run.
0.93 Mbit/s is a client subscribed to all 28 channels. The synthetic
producer updates physics 333 times per second; at 200 Hz polling about
40 % of its updates are not observed, as designed and reported.

Real captures made by the v0.0.3 recorder on the gaming PC (the only
Windows numbers so far, for that recorder, not the candidate): tick
interval p50 10.00 ms, p95 10.05 ms, p99 10.12 to 10.15 ms, 0 to 9
overruns per capture, longest late tick 142.6 ms (§2.1).

Replay regression (private MoTeC session, release build of the first
candidate, 45 s, 3 Engineer clients and 1 slow client, fresh copy of the
store, deleted afterwards): frame interval p95 17.7 ms, 0 sequence gaps,
0.49 Mbit/s per client, server 4.8 % of one core, RSS 97.9 → 98.6 MiB
(four references selected). Consistent with the SPEC-002/003B
measurements; the replay path was not changed afterwards.

## 8. Local regression (candidate code, evidence-based ledger)

| Check | Result |
|---|---|
| `cargo fmt --all --check` | 0 |
| `cargo clippy -j4 --workspace --all-targets --locked -- -D warnings` | 0 |
| `cargo test -j4 --workspace --locked` | 288 passed, 0 failed, 3 ignored (v0.0.3: 257). One of the 288 is the private real-capture test in its skip form |
| private real-capture test (`SIMTEL_ACEVO_CAPTURES`, release) | 1 passed on the four captures |
| `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked` | 0 |
| `cargo deny check` | advisories, bans, licenses, sources ok |
| adapter type-check for a Windows target (clippy, warnings denied) | 0 |
| web `check` / `lint` / `test` / `build` / `licenses` / `npm audit --audit-level=high` | 0 / 0 / 96 passed / 0 / no MPL markers / 0 vulnerabilities |
| Playwright Chromium + WebKit smoke (debug build, WebKit with the private library setup) | 90 passed, 1 skipped (private real-data spec of SPEC-003B) |
| `scripts/smoke-release.sh target/release/simtel 0.0.4` | PASS (replay, serve, native) |
| SPEC-001 deterministic trace hash | `510476702e36…8834`, unchanged |
| native tests four times under full CPU contention (4 busy loops) | 18 passed each time |

Not rerun locally in this phase: the research Python unit tests
(unchanged; run in CI), the R03/R07 private real-corpus tests and the
30-minute soak (no change to the code they exercise beyond the hub
refactoring covered by the server suites and the replay regression).

Invalid or failed intermediate runs, all recorded above: the first full
suite run of the first candidate (hung recorder test, killed, §4); a
full suite run of the evidence-based code that failed in the live ==
replay test under load (recorder close, §4); two failing runs of the
private real-capture test that led to fixes (§4).

## 9. Privacy, security, licensing

* Real captures, derived data and real screenshots: none in the
  repository; the capture archive never reached the development machine
  during this work. `.gitignore` already excludes `*.straw`.
* Audit of the tracked tree and of every commit on the branch with
  `/usr/bin/grep -a` and the private pattern list of the earlier releases
  (names, private paths, recording names, session and reference ids):
  clean, see §10.
* The decoder never reads the fields the ledger marks personal; tests
  put marker strings into those fields of the synthetic regions and
  assert their absence in decoder output, session metadata, reports,
  client messages and diagnostics.
* New `unsafe` (FFI only, each with a `SAFETY:` comment):
  `GetDiskFreeSpaceExW`; the existing read-only mapping reader is reused
  unchanged. The synthetic producer's writable mapping is test support
  under a non-game name prefix.
* Untrusted input: raw files are read with bounded header, frame, region
  count and total sizes and verified checksums; the acquisition copies at
  most 1 MiB per region; queues are bounded; region text fields are
  accepted only as printable ASCII of bounded length.
* No new third-party dependency; `telemetry-server` uses the adapter in
  tests only. Apache-2.0 and the build-only lightningcss exception are
  unchanged. Community descriptions are cited with revision and license;
  nothing was copied.

## 10. CI and candidate artifacts

**First candidate** (provisional ledger; superseded): CI runs 51073530032
on `2c30799`, 51077307796 on `b36f19f` and 51079981430 on `e64180b`, each
with all 8 jobs passing on the first attempt (Linux 286 to 287 tests,
Windows 285 to 286, e2e 90 passed and 1 skipped, both packaging jobs
with the native smoke of the exact binary on the synthetic game, memory
stress on both targets, Linux binary glibc 2.35). The artifacts of the
third run were downloaded and audited (hashes, contents, 0 MPL markers,
0 private patterns in the binaries); they are not the candidate any more
because their ledger was provisional.

Windows packaging smoke of those runs (synthetic game through real named
mappings, CI virtual machine; the application path, not the game):
`raw-record` at 200 Hz for 5 s: 1000 ticks, 0 overruns, tick interval
p50 / p99 / max 5.15 to 5.17 / 5.53 to 5.62 / 5.70 to 5.71 ms; live
server 5.15 to 5.16 / 5.36 to 5.38 / 5.68 ms. The Linux runner showed
5.00 / 5.03 / 5.07 to 5.39 ms. The Windows intervals cluster in steps of
about 0.52 ms around the 5 ms period, which points to the granularity of
the sleep timer on that machine (an inference from three percentiles);
the requested rate is not to be read as the achieved rate, and the rig
measurements of the runbook decide.

**Current candidate** (evidence-based ledger-1, decoder 2): the commit
that contains this section. Its CI run, artifact URL and hashes are given
with the handoff and are recorded here with the next change. It is a
test binary, not a release: no tag, no GitHub release.

Privacy audit of the branch (`f23594a..HEAD`, full patch history with
binary content, raw bytes of every tracked file, file names; `/usr/bin/grep
-a` with the 278-entry private pattern list): the only matches are commit
author lines (owner identity, as on every commit since SPEC-001), the two
names that are public since SPEC-001 (the generic archive name in usage
examples and the private input directory name) and the owner's capture
guide, which names example output files as instructions. No capture
output, private path, player name or real screenshot is tracked; no file
larger than 512 KiB was added; the only tracked data files are the
existing synthetic fixtures. This document names the captures by letter
and hash prefix.

## 11. Known defects and limitations

* Validated for one game build (0.10.2), one car and single-car sessions.
  Other builds are refused by default.
* The candidate's own acquisition has not run against the game: reconnect,
  exit detection, recording in format version 2 and the live dashboard
  are proven on the synthetic game only.
* `paused` and `game_replay` are not distinguished from `stale`; a respawn
  shows as `stale` for one to four seconds.
* No steering angle (normalized input only), no vertical acceleration, no
  TC/ABS levels; brake bias and longitudinal acceleration are decoded but
  unverified.
* Connection to a starting game takes up to about one second (open retry)
  and exit is noticed after about two seconds (stale reopen). When another
  program keeps the mappings open, a game exit shows as `stale`, not
  `disconnected` (`docs/NATIVE-SOURCE.md` §3).
* One recording file per server run, size-limited, no rotation.
* A decoded recording is held in memory when imported (about 12 bytes per
  sample: 79 MiB peak for the 25-minute capture at 100 Hz).
* Stored native sessions have explicit (irregular) timestamps; interval
  analysis and references are not available for them.
* The live `Δ reference` and track map widgets are unavailable by design;
  there is no widget for the TC/ABS indicators yet.
* Windows resource use, gaming impact, tablet and WLAN are unmeasured.
* Process identity of the game is not checked beyond the content of the
  static region.
* The vendor's own documentation could not be retrieved and is not part
  of the evidence.

## 12. What is needed from the owner

Run the Windows candidate according to `docs/capture/RUNBOOK-005A.de.md`
and return the evidence archive. In order of value:

1. Step 1 (live dashboard, A-N04): states, HUD comparison of speed, gear
   (R, N, 1) and engine speed, pause, exit, restart; `diag-live.json`.
   Please also note the Windows version (`winver`) and that the shell was
   not elevated (A-N01).
2. Step 2 (setup calibration): brake bias, TC and ABS level changes with
   times; settles the brake bias class and the level fields (A-N03).
3. Steps 5 and 7 (rates and resource measurement, A-N05); step 8
   (paired gaming-impact runs) if time allows.
4. Steps 3 and 4 (multi-car, lifecycle): evidence for SPEC-005B and for
   the status field.
