# SPEC-001 — Foundation & Data Acquisition (v0.0.1)
Status: implemented, independently reviewed and approved by the owner on 2026-12-09 for release as the replay-only pre-release v0.0.1. Native verification (F07 with real AC EVO) is deferred to SPEC-005. Evidence: `docs/evidence/SPEC-001.md`.

## Scope
Build Linux-first executable and shared core, import actual LD/LDX, durable storage and deterministic replay. Prepare Windows recorder only if layout evidence is available; do not block Linux milestone on game access. No web frontend, reference engine or setup advice yet.

## Requirements
1. Inventory source archive safely (reject path traversal, symlinks, oversized entries; no automatic recursive extraction). Report file counts, car/layout, metadata, sampling frequencies, channel names/units, invalid/empty recordings. Hash selected fixtures. Preserve originals. Use external path supplied by owner, not hardcoded sandbox paths.
2. Evaluate LD parsers for license, format compatibility and numerical correctness. Compare selected decoded values against independent export/parser where available; if unavailable record uncertainty and require later MoTeC i2 cross-check. Handle LDX metadata as optional, malformed inputs bounded; no guessing unknown encoding. Optional CSV import as clearly documented fallback, not substitute for LD acceptance.
3. Implement contracts in TELEMETRY.md, preserving native channel rates, flags and provenance. Define schema version and compatibility policy. Provide channel inventory as JSON and human-readable output.
4. Store imported sessions with idempotent file identity, chunk checksums and crash recovery; support listing, inspecting, exporting. Mark uncertain laps as such. Round-trip decoded values losslessly within declared numeric representation.
5. Implement replay source with virtual clock, 0.1x/1x/10x/unpaced, pause/resume, seek, loop, cancellation and synthetic gap/disconnect injection. Deterministic ordering across equal timestamps. No busy waiting when paused; bounded buffers. Expose CLI `import`, `inspect`, `list`, `replay`, `doctor` (exact options documented by agent).
6. Windows recorder: research official/version-specific ABI, record source evidence and licensing; isolate read-only mappings, record raw snapshots with region ID, schema/build, monotonic timestamp, sequence, consistency/gap markers. Use packet counters where present; detect inconsistent reads using documented mechanism or flag uncertainty. Synthetic Windows mapping tests; real mapping names/sizes not assumed. If evidence insufficient, deliver adapter contract and explicit blocker rather than fabricated struct.

## Acceptance
| Gate | Evidence |
|---|---|
| F01 | Linux build, format/clippy/tests pass; Windows CI builds and tests platform-neutral code |
| F02 | Real nonempty BMW LD imported, channel inventory + source hash and LDX handling reported; if archive missing gate blocked |
| F03 | Numeric correctness checked on known fixture and independently cross-checked where possible; cross-check status explicit |
| F04 | Round-trip, duplicate import, interrupted write, malformed/truncated files and missing channels tests |
| F05 | Replay deterministic trace hash across repeated runs; pause/seek/loop/gap tests with virtual clock |
| F06 | 10x replay benchmark on think3 with CPU/RSS/disk, no unbounded growth; target 10x on representative data, report actual |
| F07 | Windows recorder build/synthetic tests or documented ABI blocker; real AC Evo explicitly deferred to SPEC-005 |
| F08 | CLI docs, evidence, dependency/license inventory, no private data committed |

Release rule: F01–F06 and F08 must pass for replay-only milestone; F07 may be explicitly deferred with reason. Independent MoTeC cross-check remains open if unavailable; no accuracy claim beyond evidence. No v0.1.0 release.
