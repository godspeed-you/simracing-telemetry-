# State
2026-12-09: SPEC-001 is implemented, and the independent follow-up review accepted CR-001 to CR-003. The owner approved candidate `f59c5e1` (CI run 48367668302) for publication as the **replay-only pre-release v0.0.1**. It is released from `main` (merge of `spec-001/foundation`) under tag `v0.0.1`, with binaries for Linux and Windows x86_64, SHA-256 checksums and `docs/releases/v0.0.1.md` as release notes. SPEC-002 has not been started; it will be refined and approved separately.

Milestone: v0.0.1 / SPEC-001 complete (replay-only); next is SPEC-002 after separate approval. Host: think3 (i7-6600U, 4 threads, 19 GiB RAM). Project license: Apache-2.0. The gaming PC is still unavailable, so the native gates remain blocked.

Verified on think3 and in CI (see `docs/evidence/SPEC-001.md`):
- fmt, clippy `-D warnings` and 98 tests pass on Linux, and 97 on Windows CI. cargo-deny is clean.
- Owner archive `MoTec.7z` (sha256 c9cdbe3c…) inventoried: 66 LD (42 with samples, 24 header-only), 42 LDX, 8 car/layout folders, 89 distinct channels at 20/60/100/200 Hz. Details in `docs/data/MOTEC-INVENTORY.md`.
- Real BMW M4 GT3 Evo / Touristenfahrten LD (2,293 s, 78 channels, 19.0 M samples) imported, verified and replayed at 10x: achieved 9.99994x, 25% of one core, ~80 MiB RSS, flat. Repeated after the review fixes.
- Decoding of all 66 real LD files is bit-identical to two independent MIT LD readers. Only f32 identity conversions occur in the real data.
- Review findings reproduced, then fixed: CR-001, the store was unsafe under concurrent writers (pre-fix, 8 parallel imports of 6 distinct files stored only 1 or 2 sessions per round; now single-writer lock, read-only readers). CR-002, the replay control queue was unbounded and shutdown deadlocked under a flood (now bounded, cancel bypasses the queue). CR-003: documentation now matches the implementation (`ARCHITECTURE.md` implementation status).

Gate status: F01–F06 and F08 PASS. F07: the synthetic Windows recorder test passes in CI; real AC EVO is deferred to SPEC-005.

Open: independent re-review of the CR-001/CR-002 fixes; MoTeC i2 cross-check; LDX marker time unit, `LAP_BEACON` semantics and lap boundaries (all laps uncertain); verified canonical mapping for the AC EVO export; the entire native AC EVO ABI (SPEC-005). Constraints for SPEC-002/003 are listed in `docs/SPEC-002-003-CONSTRAINTS.md`.
