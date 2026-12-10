# SPEC-002 evidence — telemetry server and configurable dashboard (v0.0.2)

Status: **accepted.** The independent follow-up review accepted CR-004 – CR-011 (§12), including the closed-writer fix and the Windows closing handshake. The owner approved candidate `7293d62` (CI run 48592078011, all jobs passed) for publication as the replay-only pre-release v0.0.2. Release facts (merge, tag, assets) are recorded in `STATE.md` and `HISTORY.md`.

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
| Resource policy | at most 4 build jobs; working set at handoff: `target/` 4.3 GiB, `web/node_modules` 84 MiB, private SPEC-002 data (stores, bench, logs, CR-004 run logs and a build of the reviewed code, real-data screenshots) 619 MiB; 657 GiB free. No sudo and no system changes. |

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
| Tests | `cargo test --workspace --locked -j4` | exit 0; **145 passed**, 0 failed, 0 ignored (`telemetry-server`: 23 unit + 22 integration + 1 vector) |
| Rustdoc | `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps --locked` | exit 0 |
| Supply chain | `cargo deny check` | exit 0; `advisories ok, bans ok, licenses ok, sources ok` |
| Frontend install | `npm ci --ignore-scripts` (lockfile v3) | exit 0 |
| Typecheck | `npm run check` (svelte-check) | exit 0; 348 files, 0 errors, 0 warnings |
| Lint | `npm run lint` (eslint) | exit 0 |
| Unit | `npm test` (vitest) | exit 0; **58 passed** |
| Build | `npm run build` (Vite) | exit 0; JS 178.5 kB (61.5 kB gzip), CSS 14.8 kB; build ID `aabb1247c614a88c` |
| JS licenses | `node scripts/licenses.mjs` (generated inventory committed; policy self-test; `dist/` marker scan, §12.5) | exit 0, no diff |
| Release build | `SIMTEL_REQUIRE_WEB=1 cargo build --release --locked -j4 -p telemetry-cli` | exit 0 |
| Release smoke | `scripts/smoke-release.sh target/release/simtel 0.0.2` | exit 0; `PASS (serve)`; replay `trace_sha256` `510476702e36413bd5d4d2a0f164cb571b79782df45b6c098f4804a8f0118834` (unchanged from SPEC-001) |
| e2e Chromium | `SIMTEL_BIN=../target/release/simtel npx playwright test --project=chromium --trace off` | exit 0; **53 passed, 1 skipped** (the private real-data spec, skipped without `SIMTEL_REAL_STORE`); 70 screenshots |
| e2e real data (private) | `SIMTEL_REAL_STORE=<private> SIMTEL_REAL_SHOTS=<private> SIMTEL_BIN=../target/release/simtel npx playwright test real.spec.ts --project=chromium` | exit 0; 1 passed (two real sessions); 4 real-data screenshots kept outside the repository |
| e2e WebKit smoke | `npx playwright test --project=webkit-smoke` | exit 0; 1 passed (CI and locally) |
| e2e WebKit, full suite (local only) | every spec in the WebKit 2388 `Desktop Safari` device via a temporary, uncommitted config, `SIMTEL_BIN=../target/release/simtel` | exit 0; **53 passed, 1 skipped**. A first attempt without `SIMTEL_BIN` used a stale debug binary whose embedded dashboard predated the CR-006/007 changes (22 failures, all missing new elements); its log is kept and marked invalid, and the debug binary was rebuilt. The system lacks `libavif16`; with the owner's permission, Playwright WebKit ran with `LD_PRELOAD` of `libavif16`/`libgav1-1`/`libyuv0` extracted from the Ubuntu 24.04 packages into a private user directory (no system change) |
| Benchmarks | `scripts/bench-serve.py`, `scripts/bench-browser.mjs` | §6 |
| Soak | `scripts/soak-serve.py` + `scripts/soak-browser.mjs`, 30 min | §7 |

SPEC-001 tests are part of the 145 and all pass. The SPEC-001 replay trace hash
is unchanged.

## 3. Acceptance gates S01–S11

| Gate | Status | Evidence |
|---|---|---|
| S01 Distribution/protocol | **PASS** (Windows: CI) | Single executable with the dashboard embedded (`build.rs`, `dashboard_embedded: true`). `smoke-release.sh` starts `serve` from an empty temp directory, offline, with no frontend sources or Node, and checks UI, an asset, the API, the Host check and the WebSocket handshake (`scripts/ws-smoke.py`). Linux and Windows release builds and the same smoke run in the CI `package` job. Protocol and API: `docs/PROTOCOL-002.md`, golden vector `tests/vectors.rs`, `decoder_rejects_malformed`, `protocol_violations_close_the_socket` (malformed, version, limits). No external runtime requests: every e2e page runs with `guard()`, which fails on any off-origin request; CSP is asserted in `host_and_origin_are_enforced`. |
| S02 Stream and fanout | **PASS** | 30/60 Hz measured with 3 healthy + 1 slow client on real data (§6). Tests: `stream_handshake_and_native_samples_unchanged` (native samples bit-identical to the replay engine), `fanout_slow_client_does_not_stall_healthy_clients` (bounded queues, 4408 for the slow client, healthy cadence kept, max-client 4429), `replay_controls_epochs_and_staleness`, `subscribe_changes_channels_and_rate`, `source_switch_and_shutdown_under_load_with_stuck_clients` (switch while playing under load: no old-epoch frame afterwards; 40-command burst gets 429s; shutdown < 5 s with stuck clients), `write_timeout_drops_blocked_client_and_releases_it`, `closed_writer_is_not_counted_as_slow`. e2e `reconnect: …`, `client cap: …`. |
| S03 Responsive UI | **PASS** (physical tablet DEFERRED) | Chromium: Drive at 800×480, 1280×800, 1920×1080, 2560×1440, each at DPR 1 and 2, asserted to have no scroll, overlap or clipped critical values (`presets.spec.ts`). Engineer and Analysis at all four; portrait 480×800 fallback; resize across breakpoints. Keyboard, mouse and touch emulation in `editor.spec.ts` and `plot.spec.ts`; no stuck crosshair (`plot.spec.ts`). Every preset at every landscape viewport and in portrait, at DPR 1 and 2, is asserted to have no widget overlap, no horizontal overflow and no text below 11 px. Analysis sidebar collapse and drawer: `sidebar.spec.ts`; edit handles: `editbar.spec.ts` (§12). Screenshots: §8. WebKit: the smoke runs in CI and locally; the full suite passes locally in WebKit, see §2. The physical tablet is DEFERRED to SPEC-005 per spec. |
| S04 Data integrity | **PASS** | Mixed rates 20/60/100/200 Hz in the synthetic fixture; e2e `invalid (NaN) is distinct from a valid zero; seek resets history; units separate panes`, `ended source and idle (no session) states are labelled`; server `invalid_samples_and_valid_zero_are_distinct`, `replay_controls_epochs_and_staleness` (stale, paused, seek, epoch), `ten_x_replay_is_decimated_with_real_samples_and_counts`, `decimation_never_bridges_markers`; frozen: `freeze is local, …`; disconnected: `reconnect: …` and `evidence.spec.ts` (status shows "no current data"). Schema renegotiation on source change: `operator selects another session from the catalog; history resets`. Empty and uncertain sessions: §5 D1/D6. Delta is a disabled placeholder; no position or intervention is computed. |
| S05 Network security | **PASS** | `default_is_loopback_local_mode`, `host_and_origin_are_enforced` (hostile and missing Origin, DNS-rebinding Host), `local_mode_is_read_only_by_default`, `lan_mode_requires_pairing_roles_and_csrf` (read-only vs operator, CSRF, logout and revocation close the WebSocket), `sessions_expire_by_role_idle_and_absolute_ttl`, `pairing_is_rate_limited`, `brute_force_is_limited_per_ip_and_globally`, `body_deadline_and_planted_cookie` (408 body deadline, planted cookie does not shadow), oversized/malformed in `protocol_violations_close_the_socket`, `errors_do_not_leak_paths_and_api_404_is_json`, `tls_serves_https_with_secure_cookie`, `per_ip_connection_cap_applies_to_lan_peers_only`. Bind address policy (CR-005, §12.3): `address_classes`, `lan_bind_policy_by_class`, `host_policy_unchanged_by_bind_class`, CLI `serve_bind_policy_is_checked_before_binding`. Incoming message budget (CR-011): `incoming_floods_are_bounded_and_fair`, `logout_and_shutdown_under_incoming_flood`. Plain-HTTP LAN warning: printed at startup (`lib.rs`); checked manually with `simtel serve --lan --bind <host-only bridge address>:0`; documented in `docs/OPERATIONS.md`. The warning text itself has no automated test. Manual TLS smoke with a local CA: HTTPS health ok, plain HTTP refused, `__Host-` cookie with `Secure`. Review: §9. |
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

**Setup.** think3 (§1), Linux, release build of the follow-up candidate code
(embedded build ID `aabb1247c614a88c`, with the closing handshake of §12.6;
run 2026-12-10 16:37–16:50), all processes on one host over loopback. The
tables replace the numbers of the first candidate. A run on `9a190c3`
(before §12.6) gave equivalent results; the differences are within
run-to-run variation. Input: real session `s-8f5e94f2564d4b48`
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
| drive60 | 60 Hz, 1x, Drive (5 ch) | 60.0, 60.0, 60.0 | 16.63 / 17.96 / 26.7 ms | 0 | 10.5 kB/s = **0.084 Mbit/s** | 1.31 ms | 18.2 ms (±0.07) | 11.5 % / 83.4 MiB |
| drive30 | 30 Hz, 1x, Drive | 30.0 ×3 | 33.3 / 34.8 / 39.9 ms | 0 | 0.062 Mbit/s | 1.45 ms | 34.6 ms (±0.07) | 9.8 % / 83.3 MiB |
| eng60 | 60 Hz, 1x, Engineer (28 ch) | 60.0 ×3 | 16.64 / 17.87 / 24.9 ms | 0 | **0.491 Mbit/s** | 1.30 ms | 16.9 ms (±0.07) | 11.1 % / 83.4 MiB |
| all60 | 60 Hz, 1x, all 78 ch | 60.0 ×3 | 16.67 / 17.86 / 26.9 ms | 0 | 1.52 Mbit/s | 1.32 ms | 16.9 ms (±0.11) | 11.2 % / 83.4 MiB |
| eng60x10 | 60 Hz, **10x**, Engineer | 60.0 ×3 | 16.63 / 17.81 / 22.3 ms | 0 | 2.45 Mbit/s | 1.22 ms | 18.1 ms (±0.09) | 26.8 % / 83.9 MiB |

All runs:
- Slow client: dropped by the 5 s write timeout (`write_timeouts` 1, `slow_disconnects` 0); the healthy clients were unaffected.
- `incoming_throttled` 0 in every run: ordinary clients never reach the incoming message budget (§12.4).
- Shutdown with clients attached: 0.015–0.016 s, exit 0.
- Idle (session loaded, no clients, 30 s after the drive60 run): **0.6 % CPU, 7.3 MiB RSS**.
- At 10x every frame is flagged decimated: 3,604 frames per client and 243,346 decimated channel blocks in total. These are real min/max/marker samples (§3 S04).

### Browser render (one dashboard, 60 Hz subscription, 60 s after 5 s warm-up)

| Viewport | Preset | rAF fps | rAF interval median / p95 / max | Long frames > 50 ms | Frames received/s | Seq. gaps | ingest→render p50 / p95 (clock RTT) | JS heap |
|---|---|---|---|---|---|---|---|---|
| 1280×800 | Drive | 60.00 | 16.7 / 16.7 / 33.4 ms | 0 | 60.1 | 0 | 22.6 / 25.0 ms (0.5 ms) | 6.0 MB |
| 1280×800 | Engineer | 60.00 | 16.7 / 16.7 / 16.8 ms | 0 | 60.1 | 0 | 22.8 / 24.6 ms (0.3 ms) | 14.5 MB |
| 1280×800 | Analysis | 59.98 | 16.7 / 16.8 / 33.3 ms | 0 | 60.1 | 0 | 12.3 / 15.3 ms (**6.1 ms**) | 11.4 MB |
| 1920×1080 | Drive | 59.98 | 16.7 / 16.7 / 33.3 ms | 0 | 60.1 | 0 | 14.4 / 32.7 ms (0.5 ms) | 6.8 MB |
| 1920×1080 | Engineer | 59.72 | 16.7 / 16.7 / 33.4 ms | 0 | 60.1 | 0 | 25.4 / 41.7 ms (0.3 ms) | 9.6 MB |
| 1920×1080 | Analysis | 59.45 | 16.7 / 16.8 / 50.0 ms | 0 | 60.1 | 0 | 27.7 / **42.6 ms** (0.3 ms) | 8.2 MB |

0 page errors, 0 reconnects and 0 long frames in every run. Analysis at 1280×800 is new in this matrix. Its clock correlation had a 6.1 ms round trip (others ≤ 0.5 ms), so its latency figure is less certain than the others.

### Assessment against SPEC-002 §7

| Metric | Target | Result | Status |
|---|---|---|---|
| Active publish cadence | mean ≥ 90 % of requested; p95 ≤ 2.5 periods | 100 % at 30 and 60 Hz; p95 1.04–1.08 periods | **met** |
| Render | ≥ 50 FPS mean on a 60 Hz-capable browser | 59.45–60.0 FPS headless Chromium | **met** (headless; physical tablet DEFERRED) |
| Latency | local 1x p95 ingest→render ≤ 100 ms | ≤ 42.6 ms; clock RTT ≤ 0.5 ms, except 6.1 ms in one run | **met** (same host) |
| Fanout | ≥ 3 healthy + 1 slow; cadence kept; max-client rejection | met in all runs; 4429 and 4408 in tests | **met** |
| Resource use | 1x + 3 clients ≤ 150 MiB and ≤ 50 % of one core; idle ≤ 60 MiB and ≤ 2 % | 83 MiB, 10–12 %; idle 7.3 MiB, 0.6 % | **met** |
| Soak | final RSS ≤ warm-up + max(20 MiB, 15 %) | 87.7 ≤ 104.4 MiB | **met** (§7) |
| Throughput | ≤ 1 Mbit/s for typical default layouts | Drive 0.084, Engineer 0.491 Mbit/s; all 78 channels 1.52 Mbit/s (not a default layout); 10x Engineer 2.45 Mbit/s with explicit decimation | **met** for the default layouts |
| Shutdown | ≤ 5 s under saturated queues | 0.016 s in the benchmarks; < 5 s with stuck clients in `source_switch_and_shutdown_under_load_with_stuck_clients` | **met** |

**Limitations.**
- All numbers come from one laptop over loopback. They are not Wi-Fi, tablet or gaming-PC measurements.
- Browser numbers are from headless Chromium.
- The ingest→render figure includes up to one publish tick of batching (≈ 16.7 ms at 60 Hz) by design.

## 7. Soak

**Build:** release binary of the final follow-up code, with the closing
handshake of §12.6 (the same binary as §6, embedded build ID
`aabb1247c614a88c`). Local, think3, 2026-12-10 16:50–17:21, 30.5 min. Real session `s-8f5e94f2564d4b48` from a fresh copy
of the store. It was repeated because the follow-up changed server behaviour
(WebSocket loop order, incoming budget, slow-client accounting, closing handshake).

```text
python3 scripts/soak-serve.py --bin target/release/simtel --store <fresh copy> \
    --session s-8f5e94f2564d4b48 --minutes 30 --warmup-minutes 5 \
    --import-ld <second real LD> --json <private>/serve.json --url-file <private>
node scripts/soak-browser.mjs --url-file <private> --minutes 29 --json <private>/browser.json
```

Both exit 0. Load during the run:
- 2 healthy WebSocket clients at 60 Hz (28 and 5 channels) for the whole run.
- 1 slow client (2 KiB receive buffer, never reads).
- 1 headless Chromium dashboard at 1280×800. It cycles Drive → Engineer → Analysis → a user copy every 30 s, and edits the user copy every 2 min (remove a widget and save, then add it back and save).
- A churn client every minute (connect, read ~10 s, alternately clean close and abrupt socket close): 30 clients.
- A seek every 2 minutes: 15.
- A CLI import of a second real recording while serving, at 151 s.
- A source switch to that session and back (select, play, seek to the previous position) every 5 minutes: 6 pairs.

**Server** (sampled every second from `/proc`):

| Metric | Result | Target |
|---|---|---|
| RSS start / end of 5-min warm-up / final / max after warm-up | 83.1 / 84.4 / 87.7 / 87.7 MiB | final ≤ warm-up + max(20 MiB, 15 %) = 104.4 MiB: **met** |
| CPU, mean over the run | 6.65 % of one core | — |
| Healthy clients | 109,543 frames each, 59.81 fps, 0 frames replaced, reliable high-water 4, closed by shutdown (1001), no error | ≥ 90 % of 60 Hz: **met** |
| Slow client | dropped by the 5 s write timeout: `write_timeouts` 1, `slow_disconnects` 0 | counted (CR-010) |
| Churn clients | 30, 0 errors, ≥ 580 frames each | — |
| Seeks / switches | 15 seeks accepted; 6 switches and 6 switch-backs, every request HTTP 200 | — |
| CLI import while serving | exit 0, 1.0 s; catalog total 2; second session found by the running server | — |
| Control rejects / clients rejected / source reconnects / stop timeouts / incoming throttled | 0 / 0 / 0 / 0 / 0 | — |
| Shutdown | 0.032 s, exit 0 | ≤ 5 s: **met** |

**Browser** (headless Chromium, `--enable-precise-memory-info`, sampled every 30 s, 58 samples):

| Metric | Result |
|---|---|
| JS heap | 11.0 MB at warm-up end, max 28.5 MB after warm-up, 23.6 MB final; it oscillates 5.9–28.5 MB with garbage collection, with no upward trend |
| DOM nodes per profile (min–max) | Drive 143–150, Engineer 290–301, user copy 282–307, Analysis 268–457 |
| Rings / ring samples | at most 28 rings and 91,963 samples (bounded by 4,096 per ring) |
| Frames received | 104,247 in 1,742 s (59.84/s) |
| Layout edits | 14 of 14 saved (7 removes, 7 adds); user profiles stayed at 1 |
| Reconnects / page errors / long frames (> 50 ms) | 0 / 0 / 5 |

Result: **PASS**. There is no monotonic growth of server RSS, browser heap,
DOM or buffers, and no stalls or errors. Earlier soaks with the same load
are superseded: the first candidate (`a8387bf`, server RSS 83.8 → 91.5 MiB)
and `9a190c3` before §12.6 (84.3 → 85.8 MiB, also PASS).

## 8. Screenshots

`docs/evidence/screenshots/spec-002/` holds 70 PNGs (9.9 MB) from the
Chromium e2e run of the final frontend build (`aabb1247c614a88c`;
`web/tests/e2e`). The later server-only change (§12.6) does not affect
rendering; the suite passed again on the final binary. All use **synthetic** fixtures (car
"Synthetic Car", venue "Synthetic Venue"). File names:
`<state>_<width>x<height>_dpr<N>.png`. `scripts/curate-screenshots.py` copies
them, re-encodes them losslessly (Pillow, maximum zlib level) and fails if
any pixel differs; Chromium's PNGs were already near-optimal (−0.2 %).
Real-data screenshots are kept outside the repository. The same specs pass
in WebKit (§2); WebKit screenshots are not curated.

| Content | Viewports |
|---|---|
| `drive`, `engineer`, `analysis` presets | 800×480, 1280×800, 1920×1080, 2560×1440 and 480×800 portrait, each at DPR 1 and 2 |
| `analysis-sidebar-collapsed` (wide: sidebar collapsed, plots at full width) | 1280×800, 1920×1080, 2560×1440, each at DPR 1 and 2 |
| `analysis-sidebar-drawer` (compact and portrait: sidebar opened as a drawer) | 800×480 and 480×800, each at DPR 1 and 2 |
| `state-editor`, `state-editor-palette`, `state-editor-settings` (edit bar above every widget; palette; selected-widget settings) | all four landscape |
| `state-unsupported-channels` (channels not in session) | all four landscape |
| `state-reconnecting` (server stopped; "Reconnecting…", "no current data", history cleared) | all four landscape |
| `connected`, `operator-controls`, `lan-pairing-gate`, `unsupported-widget`, `reconnecting` | 1280×800 |
| `editor-palette-settings` (every widget added), `plot-cursor`, `plot-frozen-zoomed`, `unsupported-channels` | 1920×1080 |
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

Accepted by the independent review (not changed):
- WebSocket heartbeats do not refresh the session idle timer. A viewer that only streams for longer than its idle timeout (12 h) is logged out. This fails safe.

The findings of the independent acceptance review itself (CR-004 – CR-011) are in §12.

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
| 48530235877 | `897f463` | all jobs pass, including package (Linux, Windows). This is the candidate of the independent acceptance review |
| 48575649207 | `9a190c3` | first follow-up push: linux, web, e2e, cargo-deny pass; windows **failed** in `logout_and_shutdown_under_incoming_flood` (4401 Close frame lost) and `incoming_floods_are_bounded_and_fair` (healthy client not read); package skipped. Fixed, §12.6 |
| 48592078011 | `7293d62` | all jobs pass, including windows (closing handshake, §12.6) and package (Linux, Windows). This is the candidate approved by the owner for v0.0.2 |

The `package` job uploads build artifacts only. Nothing is published, tagged
or released by CI.

## 11. Known issues, deviations and limitations

- **WebKit**: CI runs the smoke test only. The full WebKit suite ran locally with user-space libraries (§2), not in CI. Earlier runs surfaced only test-harness issues (screenshot style injection vs CSP, a DPR-1 assumption, a layout-settle race), all fixed in the tests. One real but cosmetic WebKit behaviour: after the editor closes, the grid keeps its previous cell sizes (about 1 px) for a few frames until the ResizeObserver delivers the new size.
- **Physical tablet, Wi-Fi latency, native AC EVO, Windows Service**: DEFERRED to SPEC-005. All browser numbers are headless Chromium on the development laptop.
- **Intermittent server test (CR-004)**: the failures recorded during the first candidate's development were not reproduced in 50 runs of the reviewed code, including 20 under CPU contention. No root cause is claimed. The host-timing dependence in the assertions was removed (§12.1, §12.2).
- **Slow client in benchmarks and soak**: on loopback, a client that stops reading is dropped by the 5 s socket write timeout once the kernel buffers fill, before its reliable queue overflows. So the benchmarks and soak show `write_timeouts` 1 and no 4408 (`slow_disconnects` 0). The 4408 path is tested deterministically in `fanout_slow_client_does_not_stall_healthy_clients` with an in-process stuck client. The write-timeout path is tested over real TCP in `write_timeout_drops_blocked_client_and_releases_it` (§12.4).
- **Bind address validation is not a firewall** (§12.3, `docs/OPERATIONS.md`).
- **Profiles and the sidebar collapse state are browser-local** (`localStorage`); they do not follow the user to another device.
- **Reference lap, lap alignment, vehicle balance**: out of scope (SPEC-003 and later). The Delta widget is a disabled placeholder.
- The real recording's venue field is the literal string `empty`, as exported; the dashboard shows it unchanged.

## 12. Independent acceptance review follow-up (CR-004 – CR-011)

The owner's independent acceptance review of candidate `897f463` (CI run
48530235877) raised CR-004 to CR-011. Each finding was addressed on this
branch. §2 to §8 and §10 are updated for the follow-up candidate. Logs, run
outputs and negative-control outputs are kept privately with the bench data.

| Finding | Disposition | Summary |
|---|---|---|
| CR-004 intermittent server test failure | **PASS** (not reproduced; no root cause claimed) | Timing assertions inventoried and justified (§12.1). Fixed wall-clock windows replaced by event waits with generous bounds. Rate checks compare with the frames the hub actually produced. The "≤ 5 % decimated" allowance became exact sample accounting. Final code: 30/30 normal and 20/20 contention runs pass; reviewed code: 30/30 and 20/20 (§12.2). The repetition found one real, different bug (a closed writer counted as a slow client), fixed with a test and a negative control. |
| CR-005 LAN address policy | **PASS** | `config::classify` sorts bind addresses into the classes of §12.3. `--lan` accepts private (RFC 1918, ULA) addresses only; public, shared (CGNAT) and link-local addresses need the separate `--allow-non-private-bind`. Unit tests `address_classes`, `lan_bind_policy_by_class`, `host_policy_unchanged_by_bind_class`; CLI test `serve_bind_policy_is_checked_before_binding` (Linux and Windows CI). `docs/OPERATIONS.md` and `docs/CLI.md` state that this is not a firewall. |
| CR-006 collapsible Analysis sidebar | **PASS** | A generic, optional `sidebar` field of a layout variant (schema 1, backward-compatible). Wide: collapsing gives the plots the full width, with no placeholder column; the state is stored per profile. Compact and portrait: a drawer, by touch and keyboard. Session, history, zoom and cursor are kept. Custom profiles get it through the editor. `layout.test.ts` (sidebar), `sidebar.spec.ts` (wide 1920×1080, tablet 1024×768, compact 800×480, portrait 480×800; Chromium and WebKit), screenshots in §8. |
| CR-007 drag handle over titles | **PASS** | In edit mode each widget gets a dedicated edit bar (move handle, widget name and size, resize handle) above its content: 30 px, or 44 px on coarse pointers. `editbar.spec.ts` checks at six viewports (four landscape; tablet and portrait with touch) that no handle covers widget text and that touch targets are ≥ 44 px. |
| CR-008 visual evidence | **PASS** | 70 synthetic screenshots: all three presets at 800×480, 1280×800, 1920×1080, 2560×1440 and 480×800 portrait, each at DPR 1 and 2; editor, palette, settings, unsupported and reconnect states at all four landscape sizes; Analysis with the sidebar expanded, collapsed and as a drawer. Lossless re-encoding with a pixel comparison (`scripts/curate-screenshots.py`). Real-data shots stay outside the repository. §8. |
| CR-009 lightningcss (MPL-2.0) | **PASS** (owner-authorized exception) | Build-only exception for `lightningcss` and `lightningcss-*`, enforced by name. A new `dist/` scan fails the license check on any lightningcss or MPL marker. The two generated `--lightningcss-*` properties were removed from the shipped CSS. Binaries, bundle and CSS contain no marker (§12.5). `docs/DEPENDENCIES.md`, ADR-0004 §7. |
| CR-010 write-timeout regression test | **PASS** | `write_timeout_drops_blocked_client_and_releases_it` (§12.4). |
| CR-011 incoming WebSocket fairness | **PASS** | Writer-first select and a per-connection token bucket that pauses reading (TCP backpressure), plus a bounded closing handshake so a throttled client still receives its Close code (§12.6). Tests: `incoming_floods_are_bounded_and_fair`, `logout_and_shutdown_under_incoming_flood`, `server_close_completes_the_handshake_with_unread_client_data`. Negative controls in §12.4 and §12.6. |

### 12.1 CR-004: timing assertions in the server integration tests

**The recorded failures.** The session transcript identifies them. The
earlier §11 said the test name was not captured; that was wrong:
- At 07:30, during `cargo test --workspace`, `fanout_slow_client_does_not_stall_healthy_clients` failed its fps ≥ 0.9 × nominal rate assertion.
- At 08:46, after the web and release builds, two tests failed:
  - `stream_handshake_and_native_samples_unchanged` failed its strict no-decimation check.
  - `source_switch_and_shutdown_under_load_with_stuck_clients` failed on "new frames". It expected `epoch == schema epoch`, while the play command had already opened a further epoch. This was a test-logic race, fixed in `dd0b1cb` with `>=`.

What else was loading the host at those times is not recorded.

**Inventory.** These are all the wall-clock-dependent assertions in
`crates/telemetry-server/tests/server.rs`.

| Test | Before | Now | Why the requirement is not weakened |
|---|---|---|---|
| `stream_handshake_and_native_samples_unchanged` | Read for exactly 3 s; expect ≥ 120 frames. | Wait for 180 frames (20 s bound). | Cadence is not this test's requirement. The benchmarks (§6) and the fanout test measure it. A slow host now delays this test instead of failing it. |
| same | ≤ 5 % of frames decimated at 1x; 400–700 samples at 200 Hz and ≤ 75 at 20 Hz in the window. | Every block carries ≤ K samples. `decimated` is set exactly when a block represents more samples than it carries, and only when it represents more than K. Exact accounting: over every run of consecutive frames, each channel's blocks represent exactly the stored samples of that time span. | Stricter. Loss, duplication, invention, upsampling (20 Hz shown as 60 Hz) and silent thinning are all caught exactly, however late a tick is. The old window counts allowed ±25 % and depended on the host. Bit-identity of the native samples with the replay engine is unchanged. |
| `fanout_slow_client_does_not_stall_healthy_clients` | fps ≥ 0.9 × nominal (60/30 Hz) over the elapsed time. | Received ≥ 0.9 × (frames the hub produced in the same window) − 2. Kept: source advanced > 0.8 × elapsed; ≤ 5 sequence gaps; 4408 for the slow client; 4429 at the client cap. | It still detects the failure it exists for. A fanout stall lowers what clients receive, not what the hub produces. A late ticker on a loaded host lowers both, and that is not a fanout defect. The source pacing check (0.8) is unchanged. |
| `replay_controls_epochs_and_staleness` | Read 1.5 s after the seek. Read 1 s after resume and expect > 30 frames. | Wait (15 s bound) for ≥ 10 frames of the seek epoch, then for > 30 frames after resume. | Same checks on the same frames. Only the fixed window became an event wait. |
| `subscribe_changes_channels_and_rate` | Read 2 s and expect ≥ 45 frames at 30 Hz. Read 0.5 s for the pong. | Wait for 45 frames at 30 Hz, then for the pong. | Same checks. |
| `source_switch_and_shutdown_under_load_with_stuck_clients` | Three fixed reads: 1.5 s expecting > 50 frames; 1.5 s after the switch; 1 s after the burst expecting ≥ 45 frames. | Event waits for the same counts. After the switch, wait for 30 frames with `epoch ≥` the play response's epoch. | Same checks. The no-old-epoch-after-schema check and the 429 burst are unchanged. |
| Shutdown deadlines (several tests) | < 5 s | < 5 s, unchanged | A requirement (SPEC-002 §7), not jitter: a large margin over the measured 0.02 s. |
| New: `logout_and_shutdown_under_incoming_flood` | — | 4401 within 3 s of logout | A bound on a requirement; measured 2.6–23 ms (final code). |

**Scheduler jitter vs correctness.** Every remaining time bound is either a
requirement (shutdown ≤ 5 s) or a ceiling far above the measured value.
Every count is either exact (sample accounting, `write_timeouts == 1`,
`slow_disconnects == 0`) or relative to what the server produced in the same
window. Nothing is retried: `cargo test` has no retries, the Playwright
config sets `retries: 0`, and CI has no retry wrapper.

### 12.2 CR-004: repetition runs

The runner is a private script. It executes the `server` integration test
binary with `--test-threads=4` and keeps every run's full log and exit code,
with no retries. Contention comes from 4 `sha256sum /dev/zero` CPU burners on
the 4-thread host (2× oversubscription). The 1-minute load average reached
10.2–11.6. The burners start 1 s before the first contention run, so early
runs show a lower average. The tests use no random input, so there are no
seeds; each log records the test names and results.

| Code | Mode | Runs | Failed | Tests per run | Duration mean (min–max) |
|---|---|---|---|---|---|
| Reviewed code: `443d046` (server code identical to `897f463`; the only later commit changes a CI workflow) | normal | 30 | 0 | 17 | 12 s (12–12; 1 s resolution) |
| same | contention | 20 | 0 | 17 | 13.2 s (13–14) |
| Follow-up code before the closed-writer fix | normal | 30 | **1** | 20 | 16.6 s (13.5–17.0) |
| Follow-up code `9a190c3` (before the closing-handshake fix, §12.6) | normal | 30 | 0 | 21 | 16.7 s (16.7–17.0) |
| same | contention | 20 | 0 | 21 | 19.0 s (18.3–19.7) |
| **Final code** (with the closing handshake) | normal | 30 | 0 | 22 | 19.1 s (19.0–19.4) |
| same | contention | 20 | 0 | 22 | 22.6 s (21.8–23.4) |

- **The original failure was not reproduced** in 50 runs of the reviewed code, 20 of them under contention. No root cause is claimed. The changes in §12.1 remove the dependence on host timing that the recorded failures show.
- **The one failure (pre-fix run 28 of 30) was a real bug, not jitter.** `incoming_floods_are_bounded_and_fair` saw `slow_disconnects == 1`. `Hub::send` counted `TrySendError::Closed` as a slow-client disconnect: the writer task had already ended because its socket closed, but was not yet unregistered. Fixed: only `Full` counts as slow. New test: `closed_writer_is_not_counted_as_slow`. **Negative control:** with the old code it fails (`left: 1, right: 0`). The pre-fix logs are kept.

### 12.3 CR-005: bind address classes

`--bind` is classified before the server binds. Unusable classes are always
refused (exit 2). The Host and Origin checks, pairing, roles and CSRF do not
depend on the bind address.

| Class | Ranges | Without `--lan` | With `--lan` |
|---|---|---|---|
| Loopback | 127.0.0.0/8, ::1 | default | refused (`--lan` on loopback) |
| Unspecified (wildcard) | 0.0.0.0, :: | refused | needs its own authorization and allowed hosts (unchanged) |
| Private | 10/8, 172.16/12, 192.168/16, fc00::/7 (ULA) | refused | allowed |
| Link-local | 169.254/16, fe80::/10 | refused | needs `--allow-non-private-bind` |
| Shared address space (CGNAT) | 100.64/10 | refused | needs `--allow-non-private-bind` |
| Public | all other unicast | refused | needs `--allow-non-private-bind` |
| IPv4-mapped IPv6 | ::ffff:0:0/96 | refused | refused (bind the IPv4 address) |
| Multicast, broadcast | 224/4, 255.255.255.255, ff00::/8 | refused | refused |
| Documentation, benchmarking, reserved | 192.0.2/24, 198.51.100/24, 203.0.113/24, 2001:db8::/32; 198.18/15; 0/8, 240/4, 192.0.0/24, other ::/96, fec0::/10, 64:ff9b::/96, 64:ff9b:1::/48, 100::/64 | refused | refused |

`--allow-non-private-bind` without `--lan` is refused. A public, shared or
link-local bind prints a startup warning. Address validation is not a
firewall (`docs/OPERATIONS.md` §2, `docs/CLI.md`).

### 12.4 CR-010 and CR-011: server tests and negative control

**CR-010: `write_timeout_drops_blocked_client_and_releases_it`.** This is a
real loopback TCP test. Its timing is controlled through two hooks that the
CLI does not expose (`ServeConfig::write_timeout`, default 5 s, and
`ServeConfig::socket_send_buffer`, default unset). The test uses a 500 ms
write timeout, a 4 KiB server send buffer and a 4 KiB client receive buffer,
and its client never reads. It asserts:
- The blocked client is disconnected; `write_timeouts == 1` exactly, still 1 a second later; `slow_disconnects == 0`.
- Its client slot is released.
- A healthy client keeps its cadence, with no close and ≤ 5 sequence gaps, and the replay keeps advancing.
- A new connection works afterwards (reconnect).
- Shutdown completes within 5 s, the replay is stopped and no client is left.

The drop was detected after 0.52 s (5 runs of the final code with `--nocapture`).

**CR-011: select order and budget.** Previously the per-connection loop used
a biased select with the incoming socket first. A client flooding pings or
subscribes kept that branch ready, so its outgoing frames waited and it
filled its own queues.

The order is now writer first: reliable queue, then frame notification,
then incoming. Incoming messages are charged against a token bucket:
`IN_BURST` 32, `IN_RATE` 16 per second, one token per started 4 KiB, and at
least 4 for a subscribe. Control frames are charged too. When the bucket is
empty, the connection stops reading until it refills, so TCP backpressure
slows the flooding client. Nothing is dropped or reordered, and no close
code is involved. Throttling is counted in `incoming_throttled`.

Unchanged: the per-message size limit, the malformed and oversized close
codes, and epoch ordering (frames are still drained by epoch after the
reliable queue).

`incoming_floods_are_bounded_and_fair` runs a ping flooder, a subscribe
flooder and a healthy client for 4 s plus a 1 s tail. In 5 runs of the
final code with `--nocapture`:
- 76,922–80,632 pings got 112 pongs each time, and 36,773–37,667 subscribes got 29 schemas. Both are within the budget (32 + 16/s × 5 s), and the pongs arrived in order. The budget ran out 101–102 times (`incoming_throttled`).
- The hub produced 300–301 frames at 60 Hz and 150 at 30 Hz in the counting window. The pinger received 319–320 frames, the subscriber 319 and the healthy 30 Hz client 160. Clients count from connection, so their totals include frames from the 300 ms settle pause before the window.
- `slow_disconnects` stayed 0.
- After the flood, a malformed message closes with 4400, an oversized message gets no pong, and the client count returns to 1.

`logout_and_shutdown_under_incoming_flood` (LAN mode): a logged-out
flooding viewer is closed with 4401 within 3 s (2.6–23 ms in 5 runs of the final code, measured until the flooding task has ended, which includes the closing handshake), and
shutdown under the flood completes within 5 s.

**Negative control.** With the old reader-first order and no budget, both
flooders were closed with 4408 (`Some(4408) Some(4408)`) because their own
outgoing queues overflowed, and the test fails. The source was then restored
and checked with `cmp`.

### 12.5 CR-009: verification on the final build

On the final build (embedded build ID `aabb1247c614a88c`), case-sensitive
counts of `lightningcss`, `MPL-2.0`, `Mozilla Public License` and
`mozilla.org/MPL` are 0 in:
- `target/release/simtel` and `target/debug/simtel`;
- the CSS, JS and HTML in `web/dist`.

The bundle contains `svelte` only. The lockfile has 12 MPL-2.0 packages
(`lightningcss` 1.33.0 and its 11 platform packages), all dev-only. No Rust
crate has an MPL license.

The candidate's CSS contained `--lightningcss-light: ;--lightningcss-dark:initial`,
generated by the minifier when it lowers the CSS `color-scheme` declaration.
The declaration was removed; the meta tag already set the dark scheme. In a
matrix of fresh Chromium and WebKit contexts under light and dark
preferences, the meta tag alone gives the dark scheme in both engines.
Without it (and without the CSS declaration), a light preference gives the
light scheme. `expectDarkScheme` in the e2e tests asserts this.

**Negative control for the `dist/` scan.** Appending
`:root{--lightningcss-dark:initial}` to the built CSS makes
`node scripts/licenses.mjs` exit 1. Restoring the file makes it exit 0.

### 12.6 Windows CI finding after the first follow-up push

CI run 48575649207 on `9a190c3` (the first push of this follow-up) failed on
Windows only; the same tests pass on Linux locally and in CI.

- **`logout_and_shutdown_under_incoming_flood`: the client never saw 4401.**
  A throttled connection always has unread client data. The server sent its
  Close frame and then dropped the socket, so the OS answered with a TCP
  reset. On Windows the reset discarded the Close frame before the client
  read it. On Linux the Close frame survives, but the client's Close reply
  then fails with a reset. This was a real defect introduced with the budget:
  a throttled client could lose its close code.
  **Fix:** a bounded closing handshake (RFC 6455 §7.1.1). After sending
  Close, the server reads and discards until the client's Close reply or end
  of stream, for at most 1 s, then closes. Stuck clients whose Close write
  times out are not waited for, and the shutdown bound is unchanged
  (`docs/PROTOCOL-002.md` §2, ADR-0004 §7).
  **New test:** `server_close_completes_the_handshake_with_unread_client_data`.
  A client with 400 unread pings must receive 1001 at shutdown and then a
  clean end of stream.
  **Negative control:** without the handshake it fails 3 of 3 runs on Linux
  with `ConnectionReset` (os error 104). The source was restored and checked
  with `cmp`.
- **`incoming_floods_are_bounded_and_fair`: "0 clients" at the end.** The
  test stopped reading the healthy client before its malformed and oversized
  phase, which takes about 11 s at the budget rate. With Windows' smaller
  socket buffers, the unread client was correctly dropped by the 5 s write
  timeout. This was a test defect. The healthy client is now read until the
  end, and the test also asserts that it was never closed.

Because the fix changes server behaviour at connection close, the gates, the
e2e suites (Chromium, WebKit, real data), the CR-004 repetitions, the
benchmarks and the 30-minute soak were all repeated on the fixed code; §2,
§6, §7 and §12.2 report those runs.
