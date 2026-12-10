# SPEC-002 evidence — telemetry server and configurable dashboard (v0.0.2 candidate)

Status: **release candidate for independent acceptance review.** Not merged, tagged or released.

Branch: `spec-002/server-dashboard`. Baseline: v0.0.1 release, tag `v0.0.1` = `main` (merge `fb5db5d`). Candidate commit and CI run: see §10.

Legend:
- **PASS**: verified by the named test or command, with the recorded result.
- **FAIL**: does not meet the requirement.
- **BLOCKED**: could not be verified here, for the stated reason.
- **DEFERRED**: out of scope for this milestone, with owner approval required where SPEC-002 says so.
- **PARTIAL**: part of the requirement is verified; the rest is listed.

A green CI run alone is not counted. Each gate names the tests that ran.

## 1. Test host and inputs

| Item | Value |
|---|---|
| Host | think3: Intel i7-6600U (2 cores / 4 threads), 19 GiB RAM, Ubuntu 24.04.5 LTS, Linux 7.0.0-44 |
| Toolchain | rustc/cargo 1.94.0, Node v22.23.5, npm 10.9.9 |
| Browsers | Playwright 1.65.2: Chromium 159.0.8154.6 (headless shell); WebKit 2388 (needs user-space `libavif16`, §2) |
| Build | `SIMTEL_REQUIRE_WEB=1 cargo build --release -p telemetry-cli -j4` (embedded dashboard) |
| Resource policy | at most 4 build jobs; working set at handoff: `target/` 3.7 GiB, `web/node_modules` 84 MiB, private SPEC-002 data (stores, bench, logs, real-data screenshots) 120 MiB; 658 GiB free. No sudo and no system changes. |

**Synthetic fixtures** (public; `simtel synth-ld`, deterministic):

| Profile | LD sha256 | LDX sha256 | Session | Use |
|---|---|---|---|---|
| `dashboard` | `04955d24…fb164d719` | `3faa570a…2d119110836a8ea5` | `s-04955d2423cbfc30`, 120.0 s, 37 channels | e2e and server tests; export-shaped `motec.*` IDs, mixed 20/60/100/200 Hz, NaN `G_LAT` 10.0–10.45 s, exact-zero brake phases, 3 uncertain intervals |
| `small` | `7a91e365…ccacbeccf` | `5210fbea…10836a8ea5` | `s-7a91e36555856997`, 12.0 s, 25 channels | “not in session” channels, second session for switching |

(Full hashes: `scripts`/test logs; regenerate with `simtel synth-ld --profile P`.)

**Real inputs** (private, local only; never committed or uploaded):
- Owner archive `MoTec.7z`, sha256 `c9cdbe3c…`.
- Session `s-8f5e94f2564d4b48`: BMW M4 GT3 Evo / Touristenfahrten, 2,293.36 s, 78 channels. This is the SPEC-001 reference import.
- Session `s-1b72ec5e4dbbaff4`: a second non-empty recording from the archive, 1,272.0 s, 78 channels. It was imported during the soak while the server was serving.
- File names, paths and driver metadata are withheld. Raw bench outputs and real-data screenshots are stored outside the repository.

## 2. Commands and results (candidate)

All commands ran on think3 from the repository root (web commands from
`web/`) on the candidate code. Logs are kept outside the repository with the
private bench data.

| Step | Command | Result |
|---|---|---|
| Format | `cargo fmt --all --check` | exit 0 |
| Lint | `cargo clippy --workspace --all-targets --locked -j4 -- -D warnings` | exit 0 |
| Tests | `cargo test --workspace --locked -j4` | exit 0; **134 passed**, 0 failed, 0 ignored (19 test binaries; `telemetry-server`: 18 unit + 17 integration) |
| Rustdoc | `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps --locked` | exit 0 |
| Supply chain | `cargo deny check` | exit 0; `advisories ok, bans ok, licenses ok, sources ok` |
| Frontend install | `npm ci --ignore-scripts` (lockfile v3) | exit 0 |
| Typecheck | `npm run check` (svelte-check) | exit 0; 346 files, 0 errors, 0 warnings |
| Lint | `npm run lint` (eslint) | exit 0 |
| Unit | `npm test` (vitest) | exit 0; **54 passed** |
| Build | `npm run build` (Vite) | exit 0; JS 174 kB (60 kB gzip) |
| JS licenses | `node scripts/licenses.mjs` (generated inventory committed) | exit 0, no diff |
| Release build | `SIMTEL_REQUIRE_WEB=1 cargo build --release --locked -j4 -p telemetry-cli` | exit 0 |
| Release smoke | `scripts/smoke-release.sh target/release/simtel 0.0.2` | exit 0; `PASS (serve)`; replay `trace_sha256` `510476702e36413bd5d4d2a0f164cb571b79782df45b6c098f4804a8f0118834` (unchanged from SPEC-001) |
| e2e Chromium | `SIMTEL_BIN=../target/release/simtel npx playwright test --project=chromium --trace off` | exit 0; **37 passed, 1 skipped** (the private real-data spec, skipped without `SIMTEL_REAL_STORE`); 45 screenshots |
| e2e real data (private) | `SIMTEL_REAL_STORE=<private> SIMTEL_REAL_SHOTS=<private> … npx playwright test real.spec.ts control.spec.ts --project=chromium` | exit 0; 5 passed; 4 real-data screenshots kept outside the repository |
| e2e WebKit smoke | `npx playwright test --project=webkit-smoke` | exit 0; 1 passed (CI and locally) |
| e2e WebKit, full suite (local only) | every spec in the WebKit 2388 `Desktop Safari` device (DPR 2) via a temporary, uncommitted config | exit 0; **38 passed, 1 skipped**. The system lacks `libavif16`; with the owner's permission, Playwright WebKit ran with `LD_PRELOAD` of `libavif16`/`libgav1-1`/`libyuv0` extracted from the Ubuntu 24.04 packages into a private user directory (no system change) |
| Benchmarks | `scripts/bench-serve.py`, `scripts/bench-browser.mjs` | §6 |
| Soak | `scripts/soak-serve.py` + `scripts/soak-browser.mjs`, 30 min | §7 |

SPEC-001 tests are part of the 134 and all pass. The SPEC-001 replay trace hash
is unchanged.

## 3. Acceptance gates S01–S11

| Gate | Status | Evidence |
|---|---|---|
| S01 Distribution/protocol | **PASS** (Windows: CI) | Single executable with the dashboard embedded (`build.rs`, `dashboard_embedded: true`). `smoke-release.sh` starts `serve` from an empty temp directory, offline, with no frontend sources or Node, and checks UI, an asset, the API, the Host check and the WebSocket handshake (`scripts/ws-smoke.py`). Linux and Windows release builds and the same smoke run in the CI `package` job. Protocol and API: `docs/PROTOCOL-002.md`, golden vector `tests/vectors.rs`, `decoder_rejects_malformed`, `protocol_violations_close_the_socket` (malformed, version, limits). No external runtime requests: every e2e page runs with `guard()`, which fails on any off-origin request; CSP is asserted in `host_and_origin_are_enforced`. |
| S02 Stream and fanout | **PASS** | 30/60 Hz measured with 3 healthy + 1 slow client on real data (§6). Tests: `stream_handshake_and_native_samples_unchanged` (native samples bit-identical to the replay engine), `fanout_slow_client_does_not_stall_healthy_clients` (bounded queues, 4408 for the slow client, healthy cadence kept, max-client 4429), `replay_controls_epochs_and_staleness`, `subscribe_changes_channels_and_rate`, `source_switch_and_shutdown_under_load_with_stuck_clients` (switch while playing under load: no old-epoch frame afterwards; 40-command burst gets 429s; shutdown < 5 s with stuck clients). e2e `reconnect: …`, `client cap: …`. |
| S03 Responsive UI | **PARTIAL** | Chromium: Drive at 800×480, 1280×800, 1920×1080, 2560×1440, each at DPR 1 and 2, asserted to have no scroll, overlap or clipped critical values (`presets.spec.ts`). Engineer and Analysis at all four; portrait 480×800 fallback; resize across breakpoints. Keyboard, mouse and touch emulation in `editor.spec.ts` and `plot.spec.ts`; no stuck crosshair (`plot.spec.ts`). Screenshots: all presets at all four landscape viewports and portrait; editor (palette and settings), unsupported and reconnect states at all four (`evidence.spec.ts`); §8. WebKit: the smoke runs in CI and locally; the full suite passes locally in WebKit (DPR 2), see §2. **Open:** DPR 2 screenshots exist only for Drive 1280×800 (geometry is asserted at all four viewports); the physical tablet is DEFERRED to SPEC-005 per spec. |
| S04 Data integrity | **PASS** | Mixed rates 20/60/100/200 Hz in the synthetic fixture; e2e `invalid (NaN) is distinct from a valid zero; seek resets history; units separate panes`, `ended source and idle (no session) states are labelled`; server `invalid_samples_and_valid_zero_are_distinct`, `replay_controls_epochs_and_staleness` (stale, paused, seek, epoch), `ten_x_replay_is_decimated_with_real_samples_and_counts`, `decimation_never_bridges_markers`; frozen: `freeze is local, …`; disconnected: `reconnect: …` and `evidence.spec.ts` (status shows "no current data"). Schema renegotiation on source change: `operator selects another session from the catalog; history resets`. Empty and uncertain sessions: §5 D1/D6. Delta is a disabled placeholder; no position or intervention is computed. |
| S05 Network security | **PASS** | `default_is_loopback_local_mode`, `host_and_origin_are_enforced` (hostile and missing Origin, DNS-rebinding Host), `local_mode_is_read_only_by_default`, `lan_mode_requires_pairing_roles_and_csrf` (read-only vs operator, CSRF, logout and revocation close the WebSocket), `sessions_expire_by_role_idle_and_absolute_ttl`, `pairing_is_rate_limited`, `brute_force_is_limited_per_ip_and_globally`, `body_deadline_and_planted_cookie` (408 body deadline, planted cookie does not shadow), oversized/malformed in `protocol_violations_close_the_socket`, `errors_do_not_leak_paths_and_api_404_is_json`, `tls_serves_https_with_secure_cookie`, `per_ip_connection_cap_applies_to_lan_peers_only`. Plain-HTTP LAN warning: printed at startup (`lib.rs`); checked manually with `simtel serve --lan --bind <host-only bridge address>:0` (warning printed; `--lan` with a loopback address is refused, exit 2); documented in `docs/OPERATIONS.md`. No automated test. Manual TLS smoke with a local CA: HTTPS health ok, plain HTTP refused, `__Host-` cookie with `Secure`. Review: §9. |
| S06 Performance/soak | **PASS** with recorded limitations | §6 and §7: 30-minute local soak on the release build with real data, bounded CI stress tests, slow client, shutdown. Latency is same-host correlated with stated uncertainty; browser numbers are headless Chromium. |
| S07 Editor/profiles | **PASS** | `editor.spec.ts`: every registry widget added, configured and removed; keyboard move/resize/collision/delete; mouse drag with snap and rollback; touch; undo/redo, save/cancel; duplicate/rename/delete/reset; export/import round trip and malicious import rejected; corrupt storage recovered; breakpoint variants. vitest `layout.test.ts` (schema, migration, typed config validation, recovery). Presets use the same schema (`presets pass validateStoredProfile`). |
| S08 Plot/interaction | **PASS** | `plot.spec.ts`: shared transient cursor cleared on pointerleave, Escape, touch end and cancel; pinned cursor explicit; freeze local; zoom/pan within retained data; reset. `no DOM growth and bounded buffers during 1x playback`; gaps are drawn as breaks (`draw.ts`, `decimation_never_bridges_markers`). G-G and tyre/suspension (P1) shipped and covered by the "every widget" editor test and the Engineer screenshots; wheel positions and sign convention are labelled unverified. |
| S09 Playback/catalog | **PASS** | Real BMW session (SPEC-001 import, `s-8f5e94f2564d4b48`) end to end in `real.spec.ts`: catalog with uncertain intervals, operator select/play/pause/seek/speed 2x/restart/stop, read-only anonymous viewer, independent viewer freeze, desktop Engineer/Analysis, source switch to the second real session. CLI import while serving: server test `catalog_refreshes_after_cli_import_…` and the soak (§7). Crash-recovery regression: SPEC-001 `concurrency.rs`/`cli_concurrency.rs` pass. |
| S10 Engineering | **PASS** (final CI run: §10) | §2. Security review of network and profile input: §9. |
| S11 Documentation/handoff | **PASS** | `ARCHITECTURE.md`, `docs/CLI.md`, `docs/OPERATIONS.md`, `docs/PROTOCOL-002.md`, `docs/WIDGETS-002.md`, `docs/adr/0004-server-dashboard.md`, `docs/DEPENDENCIES.md`, `docs/SPEC-002-003-CONSTRAINTS.md` (SPEC-002 resolution), `STATE.md`, `HISTORY.md`, this file, `docs/releases/v0.0.2.md` (draft; replay-only, no native support). No tag, merge or release. |

## 4. Functional requirements F201–F214

| ID | Status | Evidence |
|---|---|---|
| F201 | **PASS** | `simtel serve` (`docs/CLI.md`): loopback default, `--bind`, `--store`, `--rate`, `--lan`, `--browser-control`, `--tls-cert/--tls-key`, documented exit codes; Ctrl-C shutdown measured in §6. Startup errors (bad bind, missing store/session, TLS files) are documented in `docs/CLI.md`; there is no dedicated automated test for each. |
| F202 | **PASS** | Catalog API and session browser: channels, durations, rates, car/venue, interval counts with uncertain count, empty and possible-overlap flags; Refresh after CLI import without restart. |
| F203 | **PASS** | Play, pause/resume, stop, seek, restart, speed 0.25/0.5/1/2/5/10x; command results and authoritative state; local freeze separate (S08, S09). |
| F204 | **PASS** | `docs/PROTOCOL-002.md`; S02 tests. |
| F205 | **PASS** | Drive, Engineer and Analysis from one registry and runtime; four landscape viewports, portrait fallback, full-screen button. |
| F206 | **PASS** | S07. Display ranges, units, labels, history window and decimals per widget (`docs/WIDGETS-002.md`). |
| F207 | **PASS** | Profiles in `localStorage` with schema v1, migration and recovery; compact/wide/portrait variants; profiles survive reconnect (reconnect e2e). |
| F208 | **PASS** | Widgets in `docs/WIDGETS-002.md`; shared cursor, units, freeze, zoom, reset (S08). |
| F209 | **PASS** | S04. Each widget shows nominal rate and cadence kind ("60 Hz · measured"). |
| F210 | **PASS** | S05. |
| F211 | **PASS** | Second viewer keeps its own preset, history and freeze (`viewer is read-only; … second viewer is independent`, real spec). Control status visible in the control bar: "operator", "view only" or "control disabled", with the reason as tooltip. |
| F212 | **PASS** (P1) | Tyres, suspension and G-G bound to exported channel names; positions and sign convention labelled unverified; G-G pairs actual timestamps (≤ 25 ms default). |
| F213 | **PASS** (P1) | Export/import JSON with typed validation; malicious payloads rejected; no credentials, recordings or paths in exports (`editor.spec.ts`, `layout.test.ts`). |
| F214 | **PASS** | Diagnostics API and Data quality widget; caps in `docs/PROTOCOL-002.md` §7; `docs/OPERATIONS.md`; this file; Linux and Windows CI. |

## 5. Constraints D1–D9 and S1–S7

Resolved in `docs/SPEC-002-003-CONSTRAINTS.md`, section "SPEC-002 resolution".
Summary: D1–D6 and D9 addressed; D7 (`LAP_BEACON`) and D8 (integrated
distance) remain deferred to SPEC-003, unused here; D2 deduplication/override
is deferred to SPEC-003 (SPEC-002 only flags possible overlap). S1, S2 and
S4–S7 addressed; S3 not applicable (the server never holds a read-write
handle).

## 6. Performance (SPEC-002 §7)

**Setup.** think3 (§1), Linux, release build of the final candidate code, all
processes on one host over loopback. Input: real session `s-8f5e94f2564d4b48`
(78 channels at 20/60/100/200 Hz, from the SPEC-001 import), started at 1x
with `--autoplay` unless noted. Outputs are kept privately as JSON.

```text
python3 scripts/bench-serve.py --bin target/release/simtel --store <private> --session s-8f5e94f2564d4b48 \
    --seconds 60 --clients 3 --slow 1 --rate {60|30} --speed {1|10} --channels {drive|engineer|all} [--idle-seconds 30]
node scripts/bench-browser.mjs --bin target/release/simtel --store <private> --session s-8f5e94f2564d4b48 \
    --profile preset-{drive|engineer|analysis} --width W --height H --seconds 60 --rate 60
```

**Method.**
- Every bench client is a raw WebSocket client (`bench-serve.py`, stdlib).
- Latency is correlated on the same host: the `ping`/`pong` exchange gives the server's monotonic clock offset, and the uncertainty is the minimum RTT / 2.
- "flush→recv" runs from the server's frame flush to client receipt. "ingest→recv" runs from the oldest sample's server ingest to client receipt. The latter includes up to one tick of batching.
- Server CPU and RSS come from `/proc/<pid>` every second.
- The slow client uses a 2 KiB receive buffer and never reads.
- Browser numbers come from headless Chromium 159 (Playwright 1.65.2, `--enable-precise-memory-info`). There is an independent `requestAnimationFrame` interval trace, plus the app's own counters; its ingest→render figure uses the same clock correlation.
- Headless rendering has no real display or vsync coupling, so these numbers describe main-thread cost, not panel smoothness.

### Server fanout (3 healthy clients + 1 slow client, 60 s)

| Run | Rate, speed, channels | fps per healthy client | Interval p50 / p95 / max | Seq. gaps | Per-client throughput | flush→recv p95 | ingest→recv p95 (± uncertainty) | Server CPU / RSS |
|---|---|---|---|---|---|---|---|---|
| drive60 | 60 Hz, 1x, Drive (5 ch) | 60.0, 60.0, 60.0 | 16.65 / 17.98 / 25.5 ms | 0 | 10.5 kB/s = **0.084 Mbit/s** | 1.34 ms | 18.1 ms (±0.09) | 11.6 % / 83.1 MiB |
| drive30 | 30 Hz, 1x, Drive | 30.0 ×3 | 33.2 / 34.7 / 37.1 ms | 0 | 0.062 Mbit/s | 1.48 ms | 34.3 ms (±0.09) | 10.1 % / 83.3 MiB |
| eng60 | 60 Hz, 1x, Engineer (28 ch) | 60.0 ×3 | 16.65 / 17.92 / 22.4 ms | 0 | **0.489 Mbit/s** | 1.37 ms | 18.3 ms (±0.07) | 11.0 % / 83.2 MiB |
| all60 | 60 Hz, 1x, all 78 ch | 60.0 ×3 | 16.67 / 18.03 / 25.9 ms | 0 | 1.52 Mbit/s | 1.43 ms | 17.3 ms (±0.13) | 11.5 % / 83.3 MiB |
| eng60x10 | 60 Hz, **10x**, Engineer | 60.0 ×3 | 16.64 / 17.81 / 34.3 ms | 0 | 2.46 Mbit/s | 1.22 ms | 18.1 ms (±0.09) | 27.4 % / 83.8 MiB |

All runs:
- Slow client: dropped by the 5 s write timeout (`write_timeouts` 1, `slow_disconnects` 0); the healthy clients were unaffected.
- Shutdown with clients attached: 0.015–0.016 s, exit 0.
- Idle (session loaded, no clients, 30 s after the drive60 run): **0.6 % CPU, 7.4 MiB RSS**.
- At 10x every frame is flagged decimated: 3,604 frames per client and 242,630 decimated channel blocks in total. These are real min/max/marker samples (§3 S04).

### Browser render (one dashboard, 60 Hz subscription, 60 s after 5 s warm-up)

| Viewport | Preset | rAF fps | rAF interval median / p95 / max | Long frames > 50 ms | Frames received/s | Seq. gaps | ingest→render p50 / p95 (clock RTT) | JS heap |
|---|---|---|---|---|---|---|---|---|
| 1280×800 | Drive | 60.0 | 16.7 / 16.7 / 33.3 ms | 0 | 60.1 | 0 | 29.8 / **31.7 ms** (1.3 ms) | 5.9 MB |
| 1280×800 | Engineer | 59.95 | 16.7 / 16.7 / 33.4 ms | 0 | 60.1 | 0 | 28.4 / 30.6 ms (0.3 ms) | 14.7 MB |
| 1920×1080 | Drive | 59.95 | 16.7 / 16.7 / 33.3 ms | 0 | 60.1 | 0 | 14.8 / 29.6 ms (0.7 ms) | 4.6 MB |
| 1920×1080 | Engineer | 59.72 | 16.7 / 16.7 / 33.4 ms | 0 | 60.1 | 0 | 16.8 / 20.1 ms (0.3 ms) | 13.9 MB |
| 1920×1080 | Analysis | 59.13 | 16.7 / 16.8 / 50.0 ms | 0 | 60.1 | 0 | 29.4 / **44.5 ms** (0.4 ms) | 8.4 MB |

0 page errors and 0 reconnects in every run.

### Assessment against SPEC-002 §7

| Metric | Target | Result | Status |
|---|---|---|---|
| Active publish cadence | mean ≥ 90 % of requested; p95 ≤ 2.5 periods | 100 % at 30 and 60 Hz; p95 1.04–1.08 periods | **met** |
| Render | ≥ 50 FPS mean on a 60 Hz-capable browser | 59.1–60.0 FPS headless Chromium | **met** (headless; physical tablet DEFERRED) |
| Latency | local 1x p95 ingest→render ≤ 100 ms | ≤ 44.5 ms, clock uncertainty ≤ 0.65 ms | **met** (same host) |
| Fanout | ≥ 3 healthy + 1 slow; cadence kept; max-client rejection | met in all runs; 4429 and 4408 in tests | **met** |
| Resource use | 1x + 3 clients ≤ 150 MiB and ≤ 50 % of one core; idle ≤ 60 MiB and ≤ 2 % | 83 MiB, 10–12 %; idle 7.4 MiB, 0.6 % | **met** |
| Soak | final RSS ≤ warm-up + max(20 MiB, 15 %) | 91.5 ≤ 103.8 MiB | **met** (§7) |
| Throughput | ≤ 1 Mbit/s for typical default layouts | Drive 0.084, Engineer 0.489 Mbit/s; all 78 channels 1.52 Mbit/s (not a default layout); 10x Engineer 2.46 Mbit/s with explicit decimation | **met** for the default layouts |
| Shutdown | ≤ 5 s under saturated queues | 0.016 s in the benchmarks; < 5 s with stuck clients in `source_switch_and_shutdown_under_load_with_stuck_clients` | **met** |

**Limitations.**
- All numbers come from one laptop over loopback. They are not Wi-Fi, tablet or gaming-PC measurements.
- Browser numbers are from headless Chromium.
- The ingest→render figure includes up to one publish tick of batching (≈ 16.7 ms at 60 Hz) by design.

## 7. Soak

**Build:** release binary of commit `a8387bf` (the code at soak time; the
later `write_timeouts` counter is not in it). Local, think3, 2026-12-10,
30.5 min. Real session `s-8f5e94f2564d4b48` from a fresh copy of the store.

```text
python3 scripts/soak-serve.py --bin target/release/simtel --store <fresh copy> \
    --session s-8f5e94f2564d4b48 --minutes 30 --warmup-minutes 5 \
    --import-ld <second real LD> --json <private>/soak-final-serve.json --url-file <private>
node scripts/soak-browser.mjs --url-file <private> --minutes 29 --json <private>/soak-final-browser.json
```

Both exit 0. Load during the run:
- 2 healthy WebSocket clients at 60 Hz (28 and 5 channels) for the whole run.
- 1 slow client (2 KiB receive buffer, never reads).
- 1 headless Chromium dashboard at 1280×800 that cycles Drive → Engineer → Analysis → a user copy every 30 s, and edits the user copy every 2 min (remove a widget and save, then add it back and save).
- A churn client every minute (connect, read ~10 s, alternately clean close and abrupt socket close): 30 clients.
- A seek every 2 minutes: 15.
- CLI import of a second real recording while serving at 150 s.
- A source switch to that session and back (select, play, seek to the previous position) every 5 minutes: 6 pairs.

**Server** (sampled every second from `/proc`):

| Metric | Result | Target |
|---|---|---|
| RSS start / end of 5-min warm-up / final / max after warm-up | 83.0 / 83.8 / 91.5 / 92.7 MiB | final ≤ warm-up + max(20 MiB, 15 %) = 103.8 MiB: **met** |
| CPU, mean over the run | 6.83 % of one core | — |
| Healthy clients | 109,539 frames each, 59.81 fps, closed by shutdown (1001), no error | ≥ 90 % of 60 Hz: **met** |
| Churn clients | 30, 0 errors, ≥ 579 frames each | — |
| Seeks / switches | 15 seeks accepted; 6 switches and 6 switch-backs, every request HTTP 200 | — |
| CLI import while serving | exit 0, 0.9 s; catalog total 2; second session found by the running server | — |
| Control rejects / clients rejected / source reconnects / stop timeouts | 0 / 0 / 0 / 0 | — |
| Shutdown | 0.032 s, exit 0 | ≤ 5 s: **met** |

The slow client was dropped by the server's 5 s write timeout. It was not in
the final client list, and at the time no counter recorded it
(`slow_disconnects` counts only reliable-queue overflow). This was found in
the soak review and fixed afterwards with the `write_timeouts` counter (§9).
A separate reproduction on the final build (real session, 1x, all channels,
client never reads) shows the drop after 12.1 s: `write_timeouts` 1,
`slow_disconnects` 0, replay still playing at 1x. There is no automated test,
because the time to fill the kernel buffers depends on the host.

**Browser** (headless Chromium, `--enable-precise-memory-info`, sampled every 30 s, 58 samples):

| Metric | Result |
|---|---|
| JS heap | 27.5 MB at warm-up end, max 30.4 MB after warm-up, 24.6 MB final; it oscillates 5.5–30.4 MB with garbage collection, with no upward trend |
| DOM nodes per profile (min–max) | Drive 143–150, Engineer 290–307, user copy 282–307, Analysis 266–455 |
| Rings / ring samples | at most 28 rings and 91,963 samples (bounded by 4,096 per ring) |
| Frames received | 104,248 in 1,742 s (59.85/s) |
| Layout edits | 14 of 14 saved (7 removes, 7 adds); user profiles stayed at 1 |
| Reconnects / page errors / long frames (> 50 ms) | 0 / 0 / 6 |

Result: **PASS**. There is no monotonic growth of server RSS, browser heap,
DOM or buffers, and no stalls or errors.

## 8. Screenshots

`docs/evidence/screenshots/spec-002/` holds 43 PNGs from the final Chromium
e2e run (`web/tests/e2e`). All use **synthetic** fixtures (car "Synthetic
Car", venue "Synthetic Venue"). File names: `<state>_<width>x<height>_dpr<N>.png`.
Two duplicates of `state-*` shots were left out. Real-data screenshots are
kept outside the repository.

| Content | Viewports |
|---|---|
| `drive`, `engineer`, `analysis` presets | 800×480, 1280×800, 1920×1080, 2560×1440 (DPR 1); Drive also 1280×800 DPR 2 |
| `drive-portrait`, `engineer-portrait` | 480×800 |
| `state-editor`, `state-editor-palette`, `state-editor-settings` (editor with palette and selected-widget settings) | all four landscape |
| `state-unsupported-channels` (channels not in session) | all four landscape |
| `state-reconnecting` (server stopped; "Reconnecting…", "no current data", history cleared) | all four landscape |
| `connected`, `operator-controls`, `lan-pairing-gate`, `unsupported-widget` | 1280×800 |
| `editor-palette-settings` (every widget added), `plot-cursor`, `plot-frozen-zoomed` | 1920×1080 |
| `viewer-frozen` | 800×480 |

## 9. Review

The candidate was reviewed by the implementing agent with separate review
passes on the server (auth/origin/host, replay ownership, async path,
bounds) and on the frontend (profile validation, stream handling, no
fabricated values). This is **not** the independent acceptance review the
owner requested; it precedes it.

Fixed (commits `dd0b1cb`, `90e9378`, `a8387bf` and the final commit):

| Area | Finding | Fix and test |
|---|---|---|
| Decimation | Under contention a bucket could keep a valid sample on either side of an invalid marker, so the plot joined across the gap. | Run-based decimation keeps both ends of every marker run; `decimation_never_bridges_markers` (500 random mixes). |
| Hub | Out-of-order samples within a tick had timestamps rewritten. | Ordered insert; timestamps never change. |
| Hub | Seek/restart set the lifecycle outside the send lock, so a frame from the old epoch could follow the new state. | Lifecycle set under the same lock (`try_control_set`); switch test asserts no old-epoch frame. |
| Hub | Failed load join left the lifecycle stale; pump spawn failure reported Playing. | Error state and broadcast; `Busy` before state change. |
| Logs | Store errors could include paths. | `catalog::redact` (category only). |
| HTTP | Slow body upload held a connection indefinitely; a dropped request could abort a command half-applied. | 10 s whole-body deadline (408); commands run detached. `body_deadline_and_planted_cookie`. |
| Auth | Global pairing budget could lock out the correct code; full session table refused new viewers. | Budget counts wrong guesses only; LRU eviction of viewers, never operators. Tests updated and `operator_sessions_are_never_evicted`. |
| Auth | Two servers on one host shared a cookie name; a planted cookie could shadow a valid session. | Port-scoped name (`__Host-` under TLS); all cookies of that name are tried. |
| Network | No per-peer connection cap in LAN mode. | 16 per non-loopback IP; unit test. |
| WebSocket | Writer could send after shutdown began; epoch read after draining the reliable queue. | Checked before each send; order fixed. |
| Profiles | Stored/imported widget configs were checked only for schema shape (e.g. 1e8 segments accepted); recovery copy could be overwritten. | Typed per-widget validation on load, commit and import; recovery appends (bounded). `layout.test.ts`. |
| Stream | Subscription not capped to the server limit or re-sent after reconnect; 4400 looped reconnecting. | Capped and re-sent on welcome; 4400 shows a banner. |
| Display | Frozen numeric widgets kept updating; stale samples were drawn as connected lines; status bar said "data ok" while disconnected; Escape did not close drawers. | Freeze snapshot; stale breaks the line; "no current data"/"data stale"; Escape closes drawers. `view.test.ts`, `evidence.spec.ts`, `control.spec.ts`. |
| Diagnostics | A client dropped by the 5 s socket write timeout was not counted anywhere (found in the soak review). `docs/PROTOCOL-002.md` listed fields that do not exist, and `docs/OPERATIONS.md` claimed the Data quality widget shows the server counters. | New `write_timeouts` counter; field list and operations guide corrected. Reproduction in §7. |
| Tests/CI | The WebKit smoke failed in CI on a CSP console error. Playwright's WebKit screenshotter injects a `<style>` element that the strict CSP refuses. The full local WebKit run also exposed a DPR-1 assumption in the canvas check and a layout-settle race in the keyboard editor test. | `guard()` ignores exactly that message while a screenshot is in flight; the CSP is unchanged. The canvas check uses the page DPR. The rejected-move check compares grid placement (accessible label), and the cancel check polls for the settled layout. |
| Benchmarks | `bench-browser.mjs` read the JS heap without `--enable-precise-memory-info`, so the values were quantized. | Flag added; §6 numbers come from the corrected script. |

Accepted, not changed (for the independent review to confirm):
- WebSocket heartbeats do not refresh the session idle timer. A viewer that only streams for longer than its idle timeout (12 h) is logged out. This fails safe.
- `--lan` accepts any explicit interface address; there is no check that it is a private range. The startup warning and `docs/OPERATIONS.md` cover it.
- In edit mode, the drag handle covers the first letters of each widget title (cosmetic; the overlay shows the widget type).

## 10. CI

Workflow `.github/workflows/ci.yml` on every push to `spec-*/**`:
- `linux`: fmt, clippy `-D warnings`, tests, rustdoc, release build and CLI smoke.
- `windows`: clippy and tests.
- `web`: `npm ci`, check, lint, unit, build, license inventory diff, `npm audit --audit-level=high`.
- `e2e`: Playwright Chromium suite and WebKit smoke, with `--with-deps`.
- `cargo-deny`.
- `package`: Linux and Windows release builds with the dashboard embedded, `smoke-release.sh` including `serve`, and packaging.

| Run | Commit | Result |
|---|---|---|
| 48518379208 | `832104b` | linux, windows, web, cargo-deny pass; e2e **failed**: WebKit smoke CSP console error from Playwright's screenshot injection (§9); package skipped |
| 48519348144 | `a8387bf` | linux, windows, web, cargo-deny, e2e (Chromium + WebKit smoke) pass. In package (Linux, Windows), the release build and release smoke pass, but packaging **failed** because `docs/releases/v0.0.2.md` was not committed yet |
| final | candidate head | reported in the handoff with the commit SHA (this file is not amended just to record its own run) |

The `package` job uploads build artifacts only. Nothing is published, tagged
or released by CI.

## 11. Known issues, deviations and limitations

- **WebKit**: CI runs the smoke test only. The full WebKit suite ran locally with user-space libraries (§2), not in CI. Running it surfaced only test-harness issues (screenshot style injection vs CSP, a DPR-1 assumption, a layout-settle race), all fixed in the tests. One real but cosmetic WebKit behaviour: after the editor closes, the grid keeps its previous cell sizes (about 1 px) for a few frames until the ResizeObserver delivers the new size.
- **Physical tablet, Wi-Fi latency, native AC EVO**: DEFERRED to SPEC-005. All browser numbers are headless Chromium on the development laptop.
- **Flaky test, once**: during the review-fix iteration, one run of the server integration suite failed in about 29 runs while other heavy builds ran in parallel. It did not reproduce in 26 further runs, including under load; the failing test name was not captured. Timing-sensitive assertions were relaxed to tolerate scheduling jitter (at most 5 % decimated frames at 1x under contention).
- **Analysis sidebar**: DASHBOARD-002 describes a collapsible side panel for the session browser; it is implemented as a grid widget the user can move, resize or remove. Design deviation for owner review.
- **DPR 2 screenshots**: only Drive 1280×800; DPR 2 geometry is asserted at all four viewports.
- **lightningcss (MPL-2.0)** is a build-only dependency of Vite and is not shipped in the binary (`docs/DEPENDENCIES.md`); owner review requested.
- **Slow client in benchmarks and soak**: on loopback, a client that stops reading is dropped by the 5 s socket write timeout after the kernel buffers fill (about 12 s at 1x with all channels), before its reliable queue overflows. So the benchmarks and soak show no 4408 (`slow_disconnects` 0). Since the soak this drop is counted in `write_timeouts`. The 4408 path is proven deterministically in `fanout_slow_client_does_not_stall_healthy_clients` with an in-process stuck client. The write-timeout path has no automated test (§7).
- **Soak history**: an earlier 30-minute soak ran on the pre-review build. §7 reports only the soak on `a8387bf`. The only server change after it is the `write_timeouts` counter on the drop path.
- The real recording's venue field is the literal string `empty`, as exported; the dashboard shows it unchanged.
