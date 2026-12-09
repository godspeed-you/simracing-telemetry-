# SPEC-001 evidence (v0.0.1 — Foundation & Data Acquisition)

Recorded on 2026-12-09 on the development host. Only commands that were
actually run are listed. "Not run" is stated explicitly wherever it applies.

## Environment

| Item | Value |
|---|---|
| Host | think3: Intel Core i7-6600U, 4 logical CPUs, 19 GiB RAM |
| OS | Ubuntu 24.04.5 LTS, kernel 7.0.0-44-generic, ZFS `/home` |
| Toolchain | rustc 1.94.0 (4a4ef493e 2026-03-02), cargo 1.94.0; pinned in `rust-toolchain.toml` |
| Build parallelism | `jobs = 4` (`.cargo/config.toml`) |
| Disk used by this work | `target/` 1.2 GiB; external inputs and scratch 593 MiB (archive extraction 249 MiB on disk, scratch stores, tool targets); 661 GiB free afterwards |
| Other tools | cargo-deny 0.20.2, gh 2.45, python3 (analysis of JSON reports only), GNU time |

Raw data, extracted recordings, stores and logs are kept outside the repository
(`../.simracing-inputs/`, not tracked).

## Gate table

| Gate | Status | Evidence |
|---|---|---|
| F01 | **PASS** | Linux: fmt, clippy `-D warnings` and 80 tests pass locally and in CI. Windows CI (`windows-2025`): clippy `-D warnings` and 79 tests pass (80 minus 2 Unix-only tests plus 1 Windows-only test). Run `48358350403` on commit `4f59a57`, all three jobs green. The first run (`48355778423`) failed on Windows clippy: an unused `Stdio` import in a Unix-only test, fixed in `4f59a57`. |
| F02 | **PASS** | Real non-empty BMW M4 GT3 Evo LD imported: SHA-256 `8f5e94f2…a474f`, 78 channels, 18,989,035 samples, 2,293.36 s, LDX parsed, 8 uncertain laps. Channel inventory and archive hashes: `docs/data/MOTEC-INVENTORY.md`. |
| F03 | **PASS (cross-check status explicit)** | The known fixture matches hand-computed values. Real data: 66/66 files, 5,048 channels and 154,161,756 samples are bit-identical to i3rs-core 0.4.0 and motec-i2 0.2.0. Scope: f32 identity conversions only. **Comparison against MoTeC i2 itself remains open.** Details: `docs/formats/MOTEC-LD.md`. |
| F04 | **PASS** | `tests/storage.rs` (round trip incl. special floats, duplicate import, interrupted writes at 3 fault points, stale tmp files, corruption, redacted export); `tests/ld_import.rs` (truncated file, malformed structures, 1,500-iteration mutation sweep, LDX problems, header-only recording, missing canonical channels). |
| F05 | **PASS** | `tests/replay.rs`: 15 tests covering the virtual clock at 0.1x/1x/10x, pause/resume, seek, loop, gap, disconnect, cancel, no busy wait, backpressure and determinism. CLI: identical `trace_sha256` across separate processes (`tests/cli.rs`). Real data: two virtual-clock runs with gap and disconnect gave the same hash, `4cc81f40…4914`. |
| F06 | **PASS** | 10x paced replay of the real 2,293 s BMW session: achieved 9.99995x, CPU 27% of one core, peak RSS 79.7 MiB, RSS flat (+144 KiB from second 1 to second 229), store 38 MiB on disk. Five unpaced loops: RSS flat at 94 MiB. |
| F07 | **Windows synthetic PASS; real AC EVO DEFERRED** | ABI blocker documented in `docs/ACEVO-ABI.md`. The recorder contract and synthetic tests pass on Linux and Windows. `windows_named_mapping_roundtrip` (a real Windows named file mapping, recorded and verified) passed in CI run `48358350403`. Real AC EVO is deferred to SPEC-005. |
| F08 | **PASS** | `docs/CLI.md`, this file, `docs/DEPENDENCIES.md`, `cargo deny check` ok. No recordings, archives, stores or personal metadata are tracked (check below). |

**Release rule.** F01–F06 and F08 pass; F07 is explicitly deferred for real
AC EVO. No tag or release was created; that needs explicit owner approval.

## Commands and results

All commands were run from the repository root unless noted.

### Format, lint, tests (Linux)

```text
cargo fmt --all --check                                       exit 0
cargo clippy --workspace --all-targets --locked -- -D warnings exit 0 (0 warnings)
cargo test --workspace --locked                               exit 0
```

| Test binary | Passed |
|---|---|
| telemetry-core (unit) | 19 |
| telemetry-motec (unit / `tests/ld_import.rs`) | 9 / 9 |
| telemetry-storage (unit / `tests/storage.rs`) | 1 / 7 |
| telemetry-replay (`tests/replay.rs`) | 15 |
| telemetry-inventory (unit / `tests/inventory.rs`) | 3 / 4 |
| telemetry-acevo (unit / `tests/recorder.rs`) | 2 / 5 (the Windows-only test is not compiled on Linux) |
| telemetry-cli (`tests/cli.rs`) | 6 |
| **Total** | **80 passed, 0 failed, 0 ignored** |

### CI (GitHub Actions, `.github/workflows/ci.yml`)

| Run | Commit | linux | windows | cargo-deny |
|---|---|---|---|---|
| 48355778423 | `9a9338c` | success (80 tests) | **failure**: clippy, unused import `Stdio` in `tests/cli.rs` | success |
| 48358350403 | `4f59a57` | success (80 tests + release CLI smoke) | success (clippy, 79 tests incl. `windows_named_mapping_roundtrip`; image windows-2025-vs2026 20261207) | success |

The push initially failed over HTTPS (403, token without write access). The
owner then switched `origin` to SSH, and the push succeeded.

### Windows (local cross-check before CI)

```text
cargo clippy --target x86_64-pc-windows-gnu --locked \
  -p telemetry-core -p telemetry-motec -p telemetry-replay -p telemetry-inventory \
  --all-targets -- -D warnings                                exit 0
(same for telemetry-acevo)                                     exit 101: zstd-sys needs x86_64-w64-mingw32-gcc (not installed)
```

### Dependencies

```text
cargo deny check                                              exit 0: advisories ok, bans ok, licenses ok, sources ok
```

### Real data (release build: `cargo build --release -p telemetry-cli`)

| Step | Command (paths shortened) | Result |
|---|---|---|
| Inventory | `simtel inventory MoTec.7z --json --out inventory.json` | exit 0; 124 entries, 0 rejected; 22.1 s, 529 MiB peak RSS |
| Extract | `simtel extract MoTec.7z --dest <external>` | exit 0; 9.7 s, 432 MiB peak RSS |
| Import | `simtel import <BMW longest>.ld --store <scratch> --json` | exit 0; 1.24 s, 152 MiB peak RSS; re-import `already_present` |
| Verify | `simtel verify s-8f5e94f2564d4b48` | exit 0; 317 chunks, file hash ok |
| Replay 10x | `scripts/bench-replay.sh simtel <store> s-8f5e94f2564d4b48 10 <out>` | exit 0; see F06 |
| Loop | `scripts/bench-replay.sh … max <out> --loops 5` | exit 0; 94,945,175 samples (5 × 18,989,035), 24.1 s, peak RSS 93.7 MiB |
| Determinism | `simtel replay … --speed 10 --virtual-clock --gap 100:130 --disconnect 500:5 --json` (twice) | 18,699,235 samples, 3 gap/disconnect events, hash `4cc81f409e209238af4f8be91b9c46467c086811c7641cb175b34ef71dbb4914` both times |
| Cross-check | `tools/ld-crosscheck <all 66 .ld>` | exit 0; all bit-identical (12.9 s, 526 MiB peak RSS) |
| Empty file | `simtel import <21 KB header-only LD>` | exit 0; 0 samples, note "recording contains no samples" |

Removing the gap and disconnect windows takes out (130 − 100 + 5) s × 8,280 Hz
(the aggregate rate of all 78 channels) = 289,800 samples. That equals
18,989,035 − 18,699,235 exactly.

Details of the 10x run (`/usr/bin/time -v`):

```text
achieved_speed 9.999952595892209   wall_s 229.337   replay_clock_s 229.337
samples 18,989,035   events 182,082   samples_per_s 82,800   max_lag_ms 23.18
User 52.41 s  System 10.48 s  CPU 27%  Max RSS 81,272 KiB
RSS samples (1 Hz, 225 rows): 81,368 KiB at t=1 s -> 81,512 KiB at t=229 s
trace_sha256 34ced7f6be51b8b5930da0c25b085da246569a015c75bb679e338b874fb20d30
```

## Fixtures and hashes

| Fixture | SHA-256 | Notes |
|---|---|---|
| Synthetic SMALL LD (`simtel synth-ld`) | `7a91e365558569976fab4c59ce8a71426d3eae488a8827d003ce648ccacbeccf` (79,328 B) | pinned in `crates/telemetry-motec/tests/fixtures/small.sha256`; generated, not committed as a binary |
| Synthetic SMALL LDX | `5210fbea32dbaebcce3aa1a6efb29b7d7d0e9feda4519e5a2d119110836a8ea5` (472 B) | same |
| Owner archive `MoTec.7z` | `c9cdbe3c3b7e2b90caa016877a4830009bfca8a22cd5f646c0aef01888fa56b1` | not committed |
| Representative real LD (BMW, longest) | `8f5e94f2564d4b489c1b029fcec825ed2a852bd4bee238122cd3c28a718a474f` | not committed |
| Its LDX | `034d7849b0623e428e3abed7b1a569a77608b4d5188b5e1399e8ea7596ced1b0` | not committed |

The synthetic generator uses no transcendental functions, so its output is
bit-reproducible across platforms. Synthetic files are marked: the device is
`SYNTH`, and the comment starts with the synthetic prefix.

## Privacy check before commit

```text
git ls-files | grep -iE '\.(ld|ldx|7z|rpy|stdata|sqlite|db|straw)$'   -> none
git grep for the device serial, session file names and local user paths -> none
```

Recording file names (with dates and times) are not reproduced in the repository.

## Not run / open

* MoTeC i2 comparison (proprietary tool, Windows).
* Native AC EVO: all of SPEC-005.
