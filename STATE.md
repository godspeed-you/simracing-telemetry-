# State
2026-12-09: SPEC-001 implemented on branch `spec-001/foundation` (local commits; the push was rejected because the token lacks write access, so CI has not run). No tag, release or merge to main.

Active milestone: v0.0.1 / SPEC-001. Host: think3 (i7-6600U, 4 threads, 19 GiB RAM). Project license: Apache-2.0. The gaming PC is still unavailable, so the native gates remain blocked.

Verified on think3 (see `docs/evidence/SPEC-001.md`):
- fmt, clippy `-D warnings` and 80 tests pass on Linux. cargo-deny is clean.
- Owner archive `MoTec.7z` (sha256 c9cdbe3c…) inventoried: 66 LD (42 with samples, 24 header-only), 42 LDX, 8 car/layout folders, 89 distinct channels at 20/60/100/200 Hz. Details in `docs/data/MOTEC-INVENTORY.md`.
- Real BMW M4 GT3 Evo / Touristenfahrten LD (2,293 s, 78 channels, 19.0 M samples) imported, verified and replayed at 10x: achieved 9.99995x, 27% of one core, ~80 MiB RSS, flat.
- Decoding of all 66 real LD files is bit-identical to two independent MIT LD readers. Only f32 identity conversions occur in the real data.

Gate status: F02–F06 and F08 PASS. F01 is partial (Windows CI blocked by the push failure). F07: real AC EVO deferred to SPEC-005, and the Windows recorder test has not run.

Open: grant push access and run CI (Linux + Windows); MoTeC i2 cross-check; LDX marker time unit and lap semantics (all laps uncertain); verified canonical mapping for the AC EVO export; the entire native AC EVO ABI (SPEC-005).
