# State
2026-12-10: **v0.0.1** (SPEC-001, replay-only) is published as a GitHub pre-release: tag `v0.0.1` = `main` = `fb5db5d`, with Linux and Windows x86_64 archives and `SHA256SUMS`. **SPEC-002 revision 2** (server and configurable dashboard, target v0.0.2) is implemented on `spec-002/server-dashboard` as a **release candidate for independent acceptance review**. It is not merged, tagged or released, and SPEC-003 has not been started.

Milestone: v0.0.2 / SPEC-002 candidate (replay-only). Host: think3 (i7-6600U, 4 threads, 19 GiB RAM). Project license: Apache-2.0. The gaming PC is still unavailable; native AC EVO remains unverified (SPEC-005).

SPEC-002 candidate, verified on think3 and in CI (details and exact commands: `docs/evidence/SPEC-002.md`):
- `simtel serve`: a single executable with the embedded Svelte dashboard. It binds to loopback by default; LAN mode needs pairing, roles, CSRF and exact Host/Origin checks; TLS is optional. Browser replay control is opt-in and limited to operators.
- Dashboard: Drive, Engineer and Analysis presets from one typed registry of 13 widgets; a layout editor (mouse, touch, keyboard); browser-local profiles with validation and recovery.
- Gates: fmt, clippy `-D warnings`, 134 Rust tests, rustdoc, cargo-deny, svelte-check, eslint, 54 vitest tests and the web build all pass. Chromium e2e: 37 passed at 800×480 to 2560×1440. The WebKit smoke passes in CI; the full suite passes locally in WebKit.
- Real data (BMW session, 2,293 s, 78 channels), release build, 3 clients + 1 slow client: 60.0 frames/s per client (interval p95 18.0 ms), Drive 0.084 Mbit/s and Engineer 0.49 Mbit/s per client, server 11–12 % of one core and 83 MiB RSS (idle 0.6 %, 7.4 MiB). Headless Chromium: 59.1–60 FPS, ingest→render p95 ≤ 44.5 ms.
- 30-min soak with churn, seeks, a CLI import while serving, source switches, layout edits and a slow client: server RSS 83.8 → 91.5 MiB (limit 103.8), browser heap flat, 0 errors.
- Gate status: S01, S02 and S04–S11 PASS. S03 is PARTIAL: the physical tablet is deferred to SPEC-005, and DPR 2 screenshots exist only for Drive. D7/D8 and the D2 deduplication are deferred to SPEC-003 (`docs/SPEC-002-003-CONSTRAINTS.md`).

Open for SPEC-002: independent acceptance review; owner decisions on the lightningcss MPL-2.0 build-only dependency and the Analysis sidebar deviation (`docs/evidence/SPEC-002.md` §11).

SPEC-001 (v0.0.1), verified on think3 and in CI (see `docs/evidence/SPEC-001.md`):
- At release: fmt, clippy `-D warnings` and 98 tests pass on Linux, and 97 on Windows CI. cargo-deny is clean.
- Owner archive `MoTec.7z` (sha256 c9cdbe3c…) inventoried: 66 LD (42 with samples, 24 header-only), 42 LDX, 8 car/layout folders, 89 distinct channels at 20/60/100/200 Hz. Details in `docs/data/MOTEC-INVENTORY.md`.
- Real BMW M4 GT3 Evo / Touristenfahrten LD (2,293 s, 78 channels, 19.0 M samples) imported, verified and replayed at 10x: achieved 9.99994x, 25% of one core, ~80 MiB RSS, flat. Repeated after the review fixes.
- Decoding of all 66 real LD files is bit-identical to two independent MIT LD readers. Only f32 identity conversions occur in the real data.
- Review findings reproduced, then fixed: CR-001, the store was unsafe under concurrent writers (pre-fix, 8 parallel imports of 6 distinct files stored only 1 or 2 sessions per round; now single-writer lock, read-only readers). CR-002, the replay control queue was unbounded and shutdown deadlocked under a flood (now bounded, cancel bypasses the queue). CR-003: documentation now matches the implementation (`ARCHITECTURE.md` implementation status).

Gate status: F01–F06 and F08 PASS. F07: the synthetic Windows recorder test passes in CI; real AC EVO is deferred to SPEC-005.

Open from SPEC-001: MoTeC i2 cross-check; LDX marker time unit, `LAP_BEACON` semantics and lap boundaries (all laps uncertain); verified canonical mapping for the AC EVO export; the entire native AC EVO ABI (SPEC-005). Constraints for SPEC-002/003 are listed in `docs/SPEC-002-003-CONSTRAINTS.md`.
