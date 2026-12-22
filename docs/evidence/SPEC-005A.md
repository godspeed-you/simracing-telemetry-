# Evidence: SPEC-005A — native AC EVO acquisition (v0.0.4 candidate)

Branch `spec-005/native-acquisition` from `main` = `f23594a` (v0.0.3).
Host for everything below unless stated: think3 (i7-6600U, 4 threads,
19 GiB RAM, Linux, glibc 2.39), 2026-12-22. No real capture data, private
path, recording name, player name or real screenshot is in this document
or in the repository.

**Reading guide.** Four kinds of statement are kept apart:
*implemented* (code exists), *tested synthetically* (project tests with
the synthetic game), *tested with real recordings* (the owner's captures,
on think3), *tested on the gaming PC* (owner-operated). At the time of
writing only the first two exist for this project. §2 lists what the
owner reported from the real captures; none of it has been reproduced
here yet.

## 1. Gate status

| Gate | Status | Why |
|---|---|---|
| A-N01 ABI report from the rig, ordinary-user read-only access | **BLOCKED** | The capture archive (`Simtel-Captures.7z`) was not on think3 during this work, so no project-side ABI report exists. The owner reports three readable regions with the v0.0.3 recorder as an ordinary user (§2); that is recorded as owner-reported, not verified here. |
| A-N02 verified real captures, bounded capture, deterministic raw replay; tests for truncation, corruption, counters, gaps, stale data, reconnect | **PARTIAL** | The tests and the deterministic raw replay pass on synthetic data (§4, §5). Verification of the real captures with this project's format implementation is pending (no captures on think3). |
| A-N03 core channels validated by HUD/controlled tests and MoTeC cross-check | **BLOCKED** | Nothing validated on real data by this project. The ledger is provisional and every channel is unverified (§3). |
| A-N04 live core telemetry in the existing dashboard on the gaming PC | **BLOCKED** | Needs the owner to run the Windows candidate (runbook step 1). The dashboard works on the synthetic game in Chromium and WebKit (§6); that is not rig evidence. |
| A-N05 preliminary Windows resource and capture measurements | **BLOCKED** | Needs the owner (runbook steps 5, 7, 8). Linux numbers on the synthetic game are in §7 and do not count for this gate. |
| A-N06 full regression, privacy, licensing, candidate engineering checks | **PARTIAL** | Local gates and CI pass on Linux and Windows, the candidate artifact is built, smoke-tested and audited (§8 to §10). It stays PARTIAL because the candidate's native support is not yet "restricted to tested build and features" by evidence: the ledger is provisional. No tag, merge or release. |

No owner-dependent gate is marked PASS.

## 2. Inputs

| Input | State |
|---|---|
| SPEC-005A overlay archive (9 entries: specification, prompt, capture guide, example configuration) | present; sha256 `be9c3d350d8a…e835fd`; applied in commit `a9e70bd` |
| `Simtel-Captures.7z` (four raw recordings, three raw-inspect reports, one MoTeC LD/LDX pair, one game replay) | **not on think3** (searched the private inputs directory and the download folder). The owner announced a manual transfer. |
| `MoTec.7z` (SPEC-001 archive) | present, sha256 `c9cdbe3c…` (unchanged) |
| Private v0.0.3 release record | present; used for the publication facts in `STATE.md`/`HISTORY.md` |

Owner-reported findings from the real captures (to be reproduced, see the
assignment): game 0.10.2, interface 1.0, BMW M4 GT3 Evo, Nürburgring GP
and Touristenfahrten, v0.0.3 recorder at 100 Hz without counter checks;
three regions with 4096/8192/4096 captured bytes; 9,000 to 450,000
snapshots with 0 to 9 overruns; physics counter about 333 Hz, graphics
about 59–60 Hz; field candidates as listed in `docs/ACEVO-ABI.md`;
high agreement with one matching MoTeC recording on selected windows;
TC/ABS flags constant zero against nonzero MoTeC interventions; two
position jumps at respawns. Three expected file hashes were supplied; the
fourth is to be computed.

**Reproduced: none yet. Contradicted: none yet.** What can be said without
the captures: offsets computed from the community header
`dSyncro/acevo-shared-memory@9d54c2f` for 4-byte packing (structure sizes
800 / 4900 / 208 bytes) coincide with every owner-reported offset
(physics 0, 4, 8, 16, 20, 24, 28, 32, 44, 72, 88, 152, 184, 208, 420,
564, 640, 656, 672, 676; graphics 188, 192, 2396, 2400, 3119, 3120, 3121,
3124). Two descriptions agreeing is not validation. The same header puts
the player's name and surname at graphics 3020 and 3053, which is why the
ledger marks them personal.

The vendor guide named by one community source (Steam guide 3707421508)
could not be retrieved (HTTP 429) and is not used.

## 3. What was implemented

Commits on the branch: `a9e70bd` (specification overlay, roadmap, v0.0.3
record), `a8dfc12` (ADR-0012 to ADR-0014), `1c7c8ce` and `6744f3f`
(adapter), `c6ef8e6` (server), `2abc87e` (CLI), `7214032` (dashboard),
then documentation and packaging.

| Area | Implemented |
|---|---|
| ABI ledger | 66 fields of interface 1.0 with offset, type, unit, convention, sentinel behaviour, cadence, provenance, validation, uncertainty, confidence, personal flag; generated document `docs/abi/` kept identical by a test |
| Decoder `acevo-decoder-1` | identity and compatibility from the static region; 18 channels; duplicate, skipped-update, wrap, reset, zero-filled, short, inconsistent and out-of-range handling; stale detection; epochs |
| Acquisition | read-only polling with open retry, stale reopen, explicit unavailable/overrun observations, tick-interval statistics; Windows provider over `OpenFileMappingW(FILE_MAP_READ)` |
| Raw format | version 2 (regions that open late, recorder gaps, exact unchanged markers), streaming verifying reader for versions 1 and 2 |
| Recorder | bounded queue and writer thread, size limit, free-space floor, bounded close |
| Live source and hub | bounded event queue; hub live mode with source states, epochs, snapshots, command rejection, channel resolution by canonical role |
| Raw replay | `raw-inspect`, `raw-decode`, `import FILE.straw` into `native_raw` sessions through the same decoder |
| CLI | `raw-record` on the new engine, `acevo-abi`, `serve --source acevo [--record]` |
| Dashboard | LIVE/REC indicators, source states and banners, value states for a non-delivering source, aliases, gear labels |
| Owner material | runbook `docs/capture/RUNBOOK-005A.de.md` (four capture tests, live test, resource and gaming-impact procedures) |

Supported for decoding: interface version `1.0` with game build `0.10.2`
only (any other build: `untested_build`, decoded only on request and
unverified; any other interface: `unsupported`).

### Native channel support matrix (provisional ledger)

| Channel | Field (offset) | Unit | Canonical | Field confidence | Mapping verified |
|---|---|---|---|---|---|
| `acevo.speed` | physics speed (28, f32) | km/h | `vehicle.speed` | corroborated (owner-reported, not reproduced) | no |
| `acevo.rpm` | physics rpm (20, i32) | rpm | `engine.rpm` | same | no |
| `acevo.gear` | physics gear (16, i32), index − 1 | gear | `gearbox.gear` | same; R/N encoding open | no |
| `acevo.throttle`, `acevo.brake` | physics (4, 8, f32) | ratio | `input.throttle`, `input.brake` | same | no |
| `acevo.steer_input` | physics (24, f32) | normalized | none | same; car-specific | — |
| `acevo.g_lat`, `g_vert`, `g_lon` | physics (44, 3 × f32) | g | `accel.*` | same; signs open | no |
| `acevo.tyre_pressure_*` | physics (88, 4 × f32) | psi | `wheel.*.pressure` | same; wheel order open | no |
| `acevo.susp_travel_*` | physics (184, 4 × f32) | m | `wheel.*.travel` | same; zero reference open | no |
| `acevo.brake_bias` | physics (564, f32) | ratio | `setup.brake_bias` | same; controlled change open | no |

Not produced: TC/ABS intervention (contradicted fields), steering angle,
position, heading, lap timing, slip, loads, temperatures, fuel (candidate
fields only).

## 4. Automated tests (synthetic data only)

| Suite | Tests | Covers |
|---|---|---|
| `telemetry-acevo` unit | 6 | ledger well-formedness (alignment, no overlaps, personal fields never decodable), synthetic producer determinism, script parsing, region contract |
| `telemetry-acevo/tests/native.rs` | 18 | literal-offset decoding; a session that starts without a readable car model text; personal markers never leave the decoder; unsupported interface, untested build, malformed and empty static region; truncated, zero-filled, inconsistent, NaN and out-of-range observations with a valid zero kept; duplicates, skipped updates, 32-bit wrap, reset; stale, gap on resume, disconnect, reconnect, identity change; acquisition waiting, connect, overrun, torn copies, exit detection through stale reopen, reconnect; version 2 roundtrip, dedup == unchecked after decoding, report rates; truncation, corruption, missing End, unknown version, bounded sizes, sample limit; stalled disk never blocks acquisition and every lost observation is in a gap frame; bounded close on a dead disk; limits and write errors; version 1 files of the v0.0.3 recorder; **live decoding equals raw replay of its own recording sample for sample**; slow consumer; real-time synthetic game (on Windows through real named mappings) |
| `telemetry-acevo/tests/recorder.rs` | 5 | the version 1 discovery recorder (unchanged) |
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

## 5. Raw replay determinism and integrity (synthetic)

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
widget (resolved to `acevo.speed`, canonical `vehicle.speed`,
unverified), gear 1–6 with "unverified", map "not validated"; after exit
`disconnected`, banner, values held and labelled; after restart a higher
epoch and current values; no console error, no off-origin request.
Screenshots are synthetic test artifacts (CI artifact, not committed).

## 7. Preliminary measurements — Linux, synthetic game (NOT Windows)

`python3 scripts/bench-live.py --bin target/release/simtel --seconds 30`,
release build, polling 200 Hz, 18 channels. The synthetic producer
(1 kHz thread writing three regions) runs inside the measured process, so
CPU is an upper bound for the reader. These numbers say nothing about
Windows, the real game or its frame rate.

| Configuration | CPU (% of one core) | RSS max (MiB) | Tick interval p50 / p95 / p99 / max (ms) | Overruns | New physics obs./s | Recorder | Clients: frames/s, interval p95 / p99 (ms), Mbit/s | Shutdown (s) |
|---|---|---|---|---|---|---|---|---|
| waiting (no game) | 2.2 | 9.5 | 5.00 / 5.36 / 5.39 / 11.2 | 1 | 0 | — | — | 0.06 |
| acquisition | 3.4 | 9.8 | 5.00 / 5.30 / 5.44 / 11.4 | 1 | 199.8 | — | — | 0.02 |
| acquisition + recording | 5.7 | 10.4 | 5.00 / 5.34 / 5.38 / 6.1 | 0 | 199.8 | 81.5 kB/s, 0 lost, queue high-water 4 | — | 0.02 |
| acquisition + 1 client | 3.7 | 10.4 | 5.00 / 5.34 / 5.45 / 10.2 | 1 | 199.9 | — | 60.02; 17.6 / 17.8; 0.62 | 0.02 |
| acquisition + 3 clients | 4.5 | 10.9 | 5.00 / 5.36 / 5.39 / 7.9 | 0 | 199.9 | — | 60.03 each; 17.6 / 17.8; 0.62 | 0.03 |
| recording + 3 clients | 6.6 | 11.8 | 5.00 / 5.25 / 5.37 / 11.2 | 1 | 199.8 | 81.5 kB/s, 0 lost, queue high-water 6 | 60.02 each; 17.7 / 17.9; 0.62 | 0.02 |

Event-queue drops: 0 in every run. RSS was flat within each 30 s run.
The synthetic producer updates physics 333 times per second; at 200 Hz
polling about 40 % of its updates are not observed, as designed and
reported (`skipped_updates`).

Replay regression (private real session, release build, 45 s, 3 Engineer
clients and 1 slow client, fresh copy of the store, deleted afterwards):
frame interval p95 17.7 ms, 0 sequence gaps, 0.49 Mbit/s per client,
server 4.8 % of one core, RSS 97.9 → 98.6 MiB (four references selected).
Consistent with the SPEC-002/003B measurements.

## 8. Local regression (candidate code)

| Check | Result |
|---|---|
| `cargo fmt --all --check` | 0 |
| `cargo clippy -j4 --workspace --all-targets --locked -- -D warnings` | 0 |
| `cargo test -j4 --workspace --locked` | 286 passed, 0 failed, 3 ignored (v0.0.3: 257); 287 with the test added after the first CI run (§10) |
| `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked` | 0 |
| `cargo deny check` | advisories, bans, licenses, sources ok |
| adapter type-check for a Windows target (clippy, warnings denied) | 0 |
| web `check` / `lint` / `test` / `build` / `licenses` / `npm audit --audit-level=high` | 0 / 0 / 96 passed / 0 / no MPL markers / 0 vulnerabilities |
| Playwright Chromium + WebKit smoke (debug build, WebKit with the private library setup) | 90 passed, 1 skipped (private real-data spec) |
| `scripts/smoke-release.sh target/release/simtel 0.0.4` | PASS (replay, serve, native) |
| SPEC-001 deterministic trace hash | `510476702e36…8834`, unchanged |

Not rerun locally in this phase: the research Python tests (unchanged
code; run in CI), the R03/R07 private real-corpus tests and the 30-minute
soak (no change to the code they exercise beyond the hub refactoring
covered by the server suites and the replay regression above).

Invalid intermediate run: the first full `cargo test --workspace` run
hung in the recorder test described in §4 and was killed after 20
minutes; it is not counted.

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

## 10. CI and candidate artifact

**CI run 51073530032** (2026-12-22 13:47–13:59 UTC) on `2c30799`, the
first complete candidate: all 8 jobs passed on the first attempt.

| Job | Result |
|---|---|
| linux (fmt, clippy, test, rustdoc, release smoke) | pass; 286 passed, 0 failed, 3 ignored |
| windows (clippy, test) | pass; 285 passed, 0 failed, 3 ignored (one Unix-only test is not built). Includes the real-time synthetic game through real named mappings read with `OpenFileMappingW(FILE_MAP_READ)` |
| cargo-deny, web, research | pass |
| e2e (Chromium + WebKit smoke) | pass; 90 passed, 1 skipped (private real-data spec) |
| package Linux / Windows | pass: clean release build with the dashboard embedded, `smoke-release.sh` on the exact binary (replay trace `510476702e36…8834`, serve, native path on the synthetic game), memory stress PASS on both, Linux binary needs glibc 2.35 |

Windows packaging smoke on the exact binary (synthetic game, real named
mappings, CI virtual machine; this is the application path, not the
game): `raw-record` at 200 Hz for 5 s: 1000 ticks, 0 overruns, tick
interval p50 / p99 / max 5.17 / 5.62 / 5.71 ms; live server: p50 / p99 /
max 5.16 / 5.36 / 5.68 ms. The Linux runner showed 5.00 / 5.03 / 5.39 ms.
The Windows intervals cluster in steps of about 0.52 ms around the 5 ms
period, which points to the granularity of the sleep timer on that
machine (an inference from three percentiles, not measured further); the
requested rate is therefore not to be read as the achieved rate, and the
rig measurements of the runbook decide.

Artifacts of that run, downloaded and checked on think3 (archive contents:
binary, LICENSE, README, RELEASE-NOTES, THIRD-PARTY-LICENSES, runbook):

| File | Bytes | SHA-256 |
|---|---|---|
| `simtel-v0.0.4-x86_64-pc-windows-msvc.zip` | 5,130,790 | `d9dd1729760e77d7b79da053aca4e563edd0158ae55b54f9e8c34382807e03a5` |
| `simtel.exe` inside it | 13,165,056 | `7f5e3e2cd6375e84ae97cb73544e0b27c593244901745b0c77e63f18c67b166e` |
| `simtel-v0.0.4-x86_64-unknown-linux-gnu.tar.gz` | 6,051,255 | `afbddf0c4a8ae0716eff317ad28ed04e32feffd5e075a8b637d7ccde6b23ce12` |
| `simtel` inside it | 14,826,616 | `74177886920af965c801be6a73fe52f9778290a63265f2882545839fbb9d227a` |

Checks on the downloaded archives: hashes equal the `.sha256` files of
the packaging jobs; 0 MPL or lightningcss markers in both binaries; the
private pattern list matches nothing in the binaries (build paths of the
CI runners only) and, in the text files, only the two names that are
public since SPEC-001 (the generic archive name in the README example
and the private input directory name in the runbook placeholder); the
downloaded Linux binary passes `smoke-release.sh` including the native
path. The Windows binary imports `VCRUNTIME140.dll` (see
`docs/OPERATIONS.md`).

Privacy audit of the branch (`f23594a..2c30799`, full patch history with
binary content, raw bytes of every tracked file, file names; `/usr/bin/grep
-a` with the 278-entry private pattern list): the only matches are commit
author lines (owner identity, as on every commit since SPEC-001), the two
public names above, and the owner's capture guide, which names example
output files (`01-probe.straw` and the like) as instructions. No capture
output, capture hash, private path, player name or real screenshot is
tracked; no file larger than 512 KiB was added; the only tracked data
files are the existing synthetic fixtures.

After that run three things were committed: a research export
(`raw-decode --dump-fields`), this documentation, and one decoder
hardening found while reviewing rig risks that the synthetic game cannot
show: a session start no longer depends on the car model text of the
graphics region being readable (it is waited for 2 s, then the session
starts with an unknown car; test
`a_session_does_not_depend_on_the_car_model_text`). CI run 51077307796
on `b36f19f` (the research export and documentation, before the
hardening) also passed all 8 jobs on the first attempt.

The candidate handed to the owner is the artifact of the CI run on the
branch head that contains this section; its run and hashes are given
with the handoff and recorded here with the next change. It is
a test binary, not a release: no tag, no GitHub release.

## 11. Known defects and limitations

* The ledger is provisional; nothing native is verified (§1, §3).
* `paused` and `game_replay` are not distinguished from `stale`.
* Connection to a starting game takes up to about one second (open retry)
  and exit is noticed after about two seconds (stale reopen).
* One recording file per server run, size-limited, no rotation.
* A decoded recording is held in memory when imported (about 12 bytes per
  sample); long high-rate recordings need correspondingly more memory.
* Stored native sessions have explicit (irregular) timestamps; interval
  analysis and references are not available for them.
* The live `Δ reference` and track map widgets are unavailable by design.
* Windows resource use, gaming impact, tablet and WLAN are unmeasured.
* Process identity of the game is not checked beyond the content of the
  static region.
* When another program keeps the mappings open, a game exit is shown as
  `stale`, not `disconnected` (`docs/NATIVE-SOURCE.md` §3).

## 12. What is needed from the owner

1. Copy `Simtel-Captures.7z` to think3 (private inputs directory) so the
   preliminary findings can be reproduced and `ledger-1` written. This is
   required before the candidate may be called more than provisional.
2. Run the Windows candidate according to
   `docs/capture/RUNBOOK-005A.de.md` and return the evidence archive
   (live test, four capture tests, resource measurements, optional
   gaming-impact runs).
