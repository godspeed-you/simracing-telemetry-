# SPEC-003A evidence — data quality and reference alignment research

Status: research phase complete on `spec-003/reference-research`, awaiting
independent review. **No production code was added.** No merge, tag or
release. SPEC-003B (the reference engine) has not been started.

| Item | Value |
|---|---|
| Base | `main` = `6099c6f` (v0.0.2 release merge; tag `v0.0.2`, tag object `61bd234`, unchanged) |
| Branch | `spec-003/reference-research` |
| Host | think3: Intel i7-6600U, 4 logical CPUs, 19.4 GiB RAM, Linux |
| Toolchain | rustc/cargo 1.94.0, cargo-deny 0.20.2, Node v22.23.5, npm 10.9.9, Python 3.12.3, numpy 2.4.6, matplotlib 3.10.9 |
| Private inputs | the owner's MoTeC archive (`docs/data/MOTEC-INVENTORY.md`), extracted outside the repository; a private dump of all 66 LD files (5,115 files, 330 MB) written by `research/ld-dump` |
| Gaming PC | unavailable; no native AC EVO data |

Result documents:
- `docs/research/LAP-BOUNDARIES.md` (A)
- `docs/research/SESSION-OVERLAP.md` (B)
- `docs/research/REFERENCE-ALIGNMENT.md` (C, D, E, A06 cost)
- `docs/research/TELEMETRY-SEMANTICS.md` (F)
- `docs/design/REFERENCE-ENGINE-PROPOSAL.md` (SPEC-003B proposal)
- `research/README.md` (code layout, reproduction, privacy rules)

## 1. What was done

1. `research/ld-dump` (Rust, outside the workspace, depends on
   `telemetry-motec`/`telemetry-core` by path) decodes every LD channel with
   the product reader and every LDX sidecar, and writes raw f32 arrays and
   metadata to a private directory. Run time 5.1 s for 66 files. Re-running
   after formatting the tool reproduced the dump byte for byte (5,115 files,
   SHA-256 compared).
2. `research/simref` (Python) implements the investigated algorithms and a
   synthetic track/driver/sensor model with exact ground truth.
3. Seven experiment scripts produce aggregated public JSON
   (`docs/research/results/`), synthetic figures (`docs/research/figures/`)
   and private detail output (outside Git).
4. 28 deterministic unit tests on synthetic data (`research/tests/`).

Commands (all exit 0):

| Step | Command | Wall time |
|---|---|---|
| Dump tool build | `CARGO_TARGET_DIR=target/research cargo build --release --offline -j 4 --manifest-path research/ld-dump/Cargo.toml` | — |
| Dump | `target/research/release/ld-dump <extracted archive> <private dump>` | 5.1 s |
| Research tests | `cd research && python3 -m unittest discover -s tests` | 1.4 s, 28 passed |
| All experiments | `python3 research/experiments/run_all.py` | 191 s |
| per script | `d_align_synth` 57 s, `a_b_corpus` 6 s, `d_align_real` 24 s, `c_distance` 23 s, `e_metrics` 50 s, `g_performance` 11 s, `f_semantics` 20 s | peak RSS 0.12 to 0.19 GiB, `f_semantics` 1.5 GiB |

## 2. Gates

A gate passes when the investigation is complete and documented, including
negative results. **A passed gate does not mean that an algorithm was
validated.** Validation against independent ground truth was impossible for
every real-data question (no position channel, no independent timing).

| Gate | Status | Evidence | Validation status of the finding |
|---|---|---|---|
| A01 timing and boundaries across the corpus | **passed** | LAP-BOUNDARIES.md: all 42 non-empty recordings and 15 marker sidecars; LAP_BEACON all zero; marker unit µs and zero offset from 38 coincidences; edge rule checked 12/12; 45 unique intervals classified (6 consistent-complete, 3 inconsistent, 21 respawn-interrupted, 15 partial); TF vs closed circuits; identity fields | consistent, **not verified**: 0 intervals reach `verified`; no lap time is validated; closed circuits have no data |
| A02 duplicates and overlaps | **passed** | SESSION-OVERLAP.md: 5 relation kinds, all 861 pairs (821 distinct, 38 prefix, 2 identical-data), 6 families, 27 unique-driving recordings (9,979.9 of 19,840.4 s); 10 synthetic FP/FN tests | exact rules, deterministic; known FN classes documented |
| A03 distance with synthetic ground truth and real data | **passed** | REFERENCE-ALIGNMENT §2: rule × rate, noise, scale, slip, gaps, reverse, standstill, line; real lap distance spread 0.115 %, wheel-speed and G_LON consistency | synthetic accuracy quantified; real data **consistency only** (absolute SPEED scale bounded to about ±2 % by G_LON, not validated) |
| A04 alignment under perturbations, preservation of driving differences | **passed** | REFERENCE-ALIGNMENT §3: 7 methods × 14 scenarios × 2 tracks; event preservation (anchored ≤ 2 m error on 21 to 31 m differences; speed-based DTW erases them); unit test `test_anchored_preserves_braking_difference_dtw_speed_erases_it`; sensitivity sweeps | synthetic only; on real data anchored alignment is self-consistent (LOAO 2.4 to 4.0 m RMS, cycle 3.7 m) but its accuracy is **not validated** |
| A05 uncertainty, failure modes, missing ground truth | **passed** | each research document lists unverified items; failure modes per method (REFERENCE-ALIGNMENT §3.1, §3.3, §4.4); TELEMETRY-SEMANTICS §8 test list | — |
| A06 runtime and memory on think3 | **passed** | REFERENCE-ALIGNMENT §7, `results/g_performance.json`: anchors 75 ms per real pair, lookup 6.6 µs per sample, reference 1.6 MiB (f64) | Python measurements; native performance **not measured** |
| A07 reproducibility, privacy audit, regression gates | **passed** (see §3, §4) | `run_all.py`, unit tests, deterministic seeds; full-history privacy audit; Rust and web gates | e2e and Windows run in CI only (§3) |
| A08 architecture proposal and SPEC-003B scope | **passed** | REFERENCE-ENGINE-PROPOSAL.md | proposal; contracts need ADR and owner approval |

## 3. Regression gates (think3, on the research tree)

| Gate | Command | Result |
|---|---|---|
| Format | `cargo fmt --all --check` | exit 0 |
| Lint | `cargo clippy --workspace --all-targets --locked -j4 -- -D warnings` | exit 0 |
| Tests | `cargo test --workspace --locked -j4` | exit 0; 145 passed, 0 failed, 0 ignored (unchanged from v0.0.2) |
| Rustdoc | `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps --locked` | exit 0 |
| Supply chain | `cargo deny check` | exit 0; advisories, bans, licenses, sources ok |
| Research tool | `cargo fmt --check` and `cargo clippy --release --offline -j4 -- -D warnings` on `research/ld-dump` | exit 0 (fmt failed once on the first run; the tool was formatted and re-checked, output unchanged) |
| Frontend | `npm ci --ignore-scripts`, `npm run check`, `npm run lint`, `npm test`, `npm run build`, `npm run licenses` | all exit 0; svelte-check 348 files 0 errors 0 warnings; 58 vitest passed; JS 178.48 kB; no MPL markers in `dist/` |
| Research tests | `python3 -m unittest discover -s tests` | 28 passed |
| Playwright e2e, Windows | not run locally: no product code, web code or server code changed. They run in CI on push (`spec-*/**`) | CI run 48676294068 on `e2298bb`: all 7 jobs passed on the first attempt (linux fmt/clippy/test, web, windows clippy/test, cargo-deny, e2e Chromium + WebKit smoke, Linux and Windows packaging) |

The only change outside `research/` and `docs/` is `Cargo.toml`
(`exclude = [..., "research/ld-dump"]`) and one `.gitignore` line
(`/research/*/target/`).

## 4. Privacy

- Committed real-data output is aggregated and identifies recordings only
  by the SHA-256 prefixes already published in `MOTEC-INVENTORY.md`. Car and
  layout names are game names already published there.
- Not committed: the dump, file names, paths, header dates and times, the
  driver/comment fields (empty anyway), raw samples, real-data figures,
  per-pair real-data detail. They are in the private output directory.
- Figures in `docs/research/figures/` are generated from the synthetic model
  only.
- Audit: `/usr/bin/grep -a -F -f <private pattern list>` (278 patterns: all
  66 LD file names with and without extension, their relative paths, header
  date and time strings, the SPEC-002 pattern list, the home path and the
  owner's e-mail parts) over every tracked file of the final tree and over
  every blob in the full history (`git rev-list --all --objects`). Result
  recorded in §4.1.

### 4.1 Audit result

Run on 2026-12-11 after the research commit `91a5331`, with `/usr/bin/grep`
(not the shell wrapper):

| Scope | Result |
|---|---|
| 51 files of the research commit | 5 hits: `MoTec.7z` (archive name, pre-existing line in STATE.md) and `.simracing-inputs` (default private input directory in `research/README.md`, `common.py`, `corpus.py`) |
| all 527 blobs reachable from all refs | 34 blobs with hits, all `MoTec.7z` and/or `.simracing-inputs`; both names are published since SPEC-001 (`MOTEC-INVENTORY.md`, `SPEC-001.md`, `DATA-INPUTS.md`, `prompts/IMPLEMENT-002.md`) |
| all commit messages | 0 hits |

No LD file name, relative path, header date or time, home path or e-mail
part occurs in any blob or commit message. The audit is repeated on the
final commit before push.

## 5. Deviations and corrections during the study

- The first anchor locator (plateau centre at 98 % of the curvature peak,
  correlation ≥ 0.8) accepted an 80 m mis-association on the 6.7 km
  synthetic track. It was replaced by a curvature-weighted centroid,
  correlation ≥ 0.9 and a spacing-consistency check. The old variant is
  kept as a switch and its result is part of the sensitivity record.
- The synthetic "true" throttle events first used "first sample above the
  threshold", the detector "first rising crossing". The definitions were
  unified (rising crossing in both); the earlier mismatch produced spurious
  60 to 220 m "errors".
- Minimum-speed events at a segment edge are now undefined (monotonic
  segments), after real 20/60 Hz comparisons showed edge artefacts.
- Gap handling: unbridged gaps were first the only option; a bridged mode
  that still reports the unknown span was added and both are evaluated.

## 6. Ground truth and confidence

| Question | Ground truth available? | Best evidence |
|---|---|---|
| lap boundaries, lap times | no | LDX markers (unit inferred), edge rule, reset rule, heading and distance consistency |
| track position | no | reconstructed odometer; anchors from curvature |
| alignment accuracy | synthetic only | real data: LOAO, cycle consistency, method disagreement |
| channel semantics | no | physical consistency between channels; public track direction |
| duplicates | yes (exact bit identity) | — |

## 7. Suggested changes to SPEC-003 and SPEC-004 (owner decision)

SPEC-003:
1. Split SPEC-003 into 003B (engine, as proposed) and leave PB detection
   disabled until an independent timing source exists.
2. Replace "Support Tourist point-to-point timing" by "TF runs from beacon
   line to beacon line as consistent closed loops (inferred)"; drop
   Bridge-to-Gantry (no data).
3. R03: replace "manual check against source timing if available" by the
   explicit consistency checks of the proposal §12 and keep timing
   "unverified".
4. Add the confidence levels (`verified`/`consistent`/`inconsistent`/
   `interrupted`/`partial`) and the reset rule to the spec.
5. Require layout identity with provenance (LD venue strings do not
   distinguish layouts).
6. State that DTW and speed-based alignment are excluded and why.

SPEC-004:
1. Treat G_* as g (inferred) with a unit caveat until verified; the G-G
   widget currently labels m/s².
2. No slip-angle-based balance indicators: no slip-angle channel exists.
3. Tyre surface temperatures are zero in 33 of 42 recordings: "zero" must
   mean unavailable.
4. ABS/TC are intervention flags, not settings; settings are unknown.
5. Add the controlled-test list of TELEMETRY-SEMANTICS §8 as the
   verification plan.

## 8. Open owner decisions

1. Accept the SPEC-003B scope and the proposal (or parts of it), and which
   contract changes (protocol v2, storage migration, widget registry) go
   into ADRs first.
2. Accept "consistent" (not verified) laps as references, labelled
   unverified, or wait for independent timing.
3. Layout identity source: import folder name, owner assignment, or both.
4. Whether the research tests should run in CI (needs a pinned numpy
   install in CI; currently local only).
5. Whether to obtain MoTeC i2 or controlled in-game tests (marker unit,
   LAP_BEACON, units/signs) before or during SPEC-003B.
6. Whether more data (closed-circuit laps, other cars) should be recorded
   once the gaming PC is available.
