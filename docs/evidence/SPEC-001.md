# SPEC-001 evidence (v0.0.1 — Foundation & Data Acquisition)

Recorded on 2026-12-09 on the development host, updated the same day for
the independent review follow-up (CR-001 to CR-003, see below). Only commands that were
actually run are listed. "Not run" is stated explicitly wherever it applies.

## Environment

| Item | Value |
|---|---|
| Host | think3: Intel Core i7-6600U, 4 logical CPUs, 19 GiB RAM |
| OS | Ubuntu 24.04.5 LTS, kernel 7.0.0-44-generic, ZFS `/home` |
| Toolchain | rustc 1.94.0 (4a4ef493e 2026-03-02), cargo 1.94.0; pinned in `rust-toolchain.toml` |
| Build parallelism | `jobs = 4` (`.cargo/config.toml`) |
| Disk used by this work | `target/` 1.6 GiB; external inputs and scratch 714 MiB (archive extraction 249 MiB on disk, scratch stores, tool targets, the pre-fix reproduction build); 661 GiB free afterwards |
| Other tools | cargo-deny 0.20.2, gh 2.45, python3 (analysis of JSON reports only), GNU time |

Raw data, extracted recordings, stores and logs are kept outside the repository
(`../.simracing-inputs/`, not tracked).

## Gate table

| Gate | Status | Evidence |
|---|---|---|
| F01 | **PASS** | Linux: fmt, clippy `-D warnings` and 98 tests pass locally and in CI. Windows CI (`windows-2025`): clippy `-D warnings` and 97 tests pass (98 minus 2 Unix-only tests plus 1 Windows-only test). After the review fixes: run `48365755202` on `b03b1de`, all three jobs green, including the multi-process store tests on Windows. Earlier: run `48358350403` on `4f59a57` (80/79 tests); the first run (`48355778423`) failed on Windows clippy (unused `Stdio` import in a Unix-only test). |
| F02 | **PASS** | Real non-empty BMW M4 GT3 Evo LD imported: SHA-256 `8f5e94f2…a474f`, 78 channels, 18,989,035 samples, 2,293.36 s, LDX parsed, 8 uncertain laps. Channel inventory and archive hashes: `docs/data/MOTEC-INVENTORY.md`. |
| F03 | **PASS (cross-check status explicit)** | The known fixture matches hand-computed values. Real data: 66/66 files, 5,048 channels and 154,161,756 samples are bit-identical to i3rs-core 0.4.0 and motec-i2 0.2.0. Scope: f32 identity conversions only. **Comparison against MoTeC i2 itself remains open.** Details: `docs/formats/MOTEC-LD.md`. |
| F04 | **PASS** | `tests/storage.rs` (round trip incl. special floats, duplicate import, interrupted writes at 3 fault points, stale tmp files, corruption, redacted export); `tests/concurrency.rs` and `telemetry-cli/tests/cli_concurrency.rs` (concurrent writers, readers, duplicate imports, an import killed while holding the lock, recovery by a long-lived handle; CR-001); `tests/ld_import.rs` (truncated file, malformed structures, 1,500-iteration mutation sweep, LDX problems, header-only recording, missing canonical channels). |
| F05 | **PASS** | `tests/replay.rs`: 15 tests covering the virtual clock at 0.1x/1x/10x, pause/resume, seek, loop, gap, disconnect, cancel, no busy wait, backpressure and determinism. `tests/control_queue.rs`: 7 tests for the bounded control queue (CR-002). CLI: identical `trace_sha256` across separate processes (`tests/cli.rs`). Real data: two virtual-clock runs with gap and disconnect gave the same hash, `4cc81f40…4914`, before and after the CR-002 change. |
| F06 | **PASS** | 10x paced replay of the real 2,293 s BMW session: achieved 9.99995x, CPU 27% of one core, peak RSS 79.7 MiB, RSS flat (+144 KiB from second 1 to second 229), store 38 MiB on disk. Five unpaced loops: RSS flat at 94 MiB. Repeated after the review fixes with the final code: 9.99994x, 25% CPU, peak RSS 79.4 MiB, +156 KiB from second 1 to second 229; loops 24.4 s, peak 93.8 MiB. |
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
| telemetry-storage (unit / `tests/storage.rs` / `tests/concurrency.rs`) | 1 / 7 / 8 |
| telemetry-replay (`tests/replay.rs` / `tests/control_queue.rs`) | 15 / 7 |
| telemetry-inventory (unit / `tests/inventory.rs`) | 3 / 4 |
| telemetry-acevo (unit / `tests/recorder.rs`) | 2 / 5 (the Windows-only test is not compiled on Linux) |
| telemetry-cli (`tests/cli.rs` / `tests/cli_concurrency.rs`) | 6 / 3 |
| **Total** | **98 passed, 0 failed, 0 ignored** |

Flakiness check of the new concurrency tests (Linux, think3): `tests/concurrency.rs`
and `tests/cli_concurrency.rs` 15 consecutive runs each, `tests/control_queue.rs`
20 consecutive runs, all passed. After the final storage change, the two store
suites ran 10 more times each, all passed.

### CI (GitHub Actions, `.github/workflows/ci.yml`)

| Run | Commit | linux | windows | cargo-deny |
|---|---|---|---|---|
| 48355778423 | `9a9338c` | success (80 tests) | **failure**: clippy, unused import `Stdio` in `tests/cli.rs` | success |
| 48358350403 | `4f59a57` | success (80 tests + release CLI smoke) | success (clippy, 79 tests incl. `windows_named_mapping_roundtrip`; image windows-2025-vs2026 20261207) | success |
| 48365755202 | `b03b1de` (CR-001/CR-002 fixes) | success (98 tests) | success (97 tests incl. `parallel_import_processes_share_a_store`, `killed_import_process_is_recovered_without_damage`) | success |

The push initially failed over HTTPS (403, token without write access). The
owner then switched `origin` to SSH, and the push succeeded.

### Windows (local cross-check before CI)

```text
cargo clippy --target x86_64-pc-windows-gnu --locked \
  -p telemetry-core -p telemetry-motec -p telemetry-replay -p telemetry-inventory \
  --all-targets -- -D warnings                                exit 0
(same for telemetry-acevo)                                     exit 101: zstd-sys needs x86_64-w64-mingw32-gcc (not installed)
(same for telemetry-storage, telemetry-cli)                    exit 101: same reason (C dependencies); covered by Windows CI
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

### Real data after the review fixes (final code, release build)

| Step | Command (paths shortened) | Result |
|---|---|---|
| Import | `simtel import <BMW longest>.ld --store <fresh scratch> --json` | exit 0, `imported`; 1.26 s, 149 MiB peak RSS |
| Concurrent duplicates | 4 × `simtel import <same file>` in parallel | all exit 0, 4 × `already_present` |
| Verify / doctor | `simtel verify s-8f5e94f2564d4b48`; `simtel doctor` | exit 0, 317 chunks ok; reconcile `tmp=0 orphans=0`, overall ok |
| Determinism | same command as above (twice) | 18,699,235 samples, hash `4cc81f40…4914` both times: **identical to the pre-fix result** |
| Loop | `scripts/bench-replay.sh … max <out> --loops 5` | 94,945,175 samples, 24.4 s, 140% CPU, peak RSS 93.8 MiB |
| Replay 10x | `scripts/bench-replay.sh … 10 <out>` | achieved 9.99994x, wall 229.34 s, 182,444 events, max lag 33.0 ms, user 48.5 s + sys 10.5 s, 25% CPU, peak RSS 81,312 KiB; RSS 81,380 KiB at t=1 s, 81,536 KiB at t=229 s |

The real-clock `trace_sha256` (`9ae6c561…81fe` in this run) differs from the
earlier 10x run (`34ced7f6…0d30`) because with a real clock the batch
boundaries depend on wall-clock timing (182,444 vs 182,082 events, same
18,989,035 samples), and the hash includes batch lengths. Only virtual-clock
hashes are reproducible, and only those are claimed to be.

## Independent review follow-up (CR-001 to CR-003)

An independent review of the branch reported three findings. Each was first
reproduced, then fixed, then covered by tests. The fixes themselves have not
been reviewed independently yet.

### CR-001 (High): store concurrency and recovery

**Problem.** The store had no writer exclusion. Opening a store ran recovery,
which deleted every tmp file and every uncatalogued data file. That includes
files of an import that is still running in another thread or process.
SQLite locking protected only the catalog, not the file protocol around it.

**Reproduction (pre-fix code, commit `c28116a`).**

* In-process, deterministic: an import paused by a sync hook after the tmp
  write, then after the rename. A second `Store::open` on the same root
  deleted the in-flight tmp file in the first case and reported
  `removed_orphan_data_files: ["s-29d6de84189af1cd.stdata"]` in the second,
  so the first import's data file was gone before its commit. Concurrent
  duplicate imports failed with `UNIQUE constraint failed:
  sessions.source_sha256`. Distinct concurrent imports failed with `rename
  data file into place: No such file or directory`.
* Multi-process: 8 parallel `simtel import` processes (6 distinct synthetic
  files plus 2 duplicates) on one store, 5 rounds with the pre-fix release
  binary and with the fixed binary:

| Binary | Successful processes per round | Sessions stored per round | Errors seen |
|---|---|---|---|
| pre-fix | 1, 2, 1, 2, 1 of 8 | 1, 2, 1, 2, 1 of 6 | `rename data file into place: No such file or directory`, `database is locked`, `UNIQUE constraint failed: store_meta.key`, `remove tmp file: No such file or directory` |
| fixed | 8, 8, 8, 8, 8 of 8 | 6, 6, 6, 6, 6 of 6 | none |

Logs are kept outside the repository (`cr001-repro-before.log`,
`cr001-multiprocess-repro.log`).

**Fix (`46f5c60`).** Single writer per store via an exclusive OS file lock
(`store.lock`, `std::fs::File::try_lock`: `flock` on Unix, `LockFileEx` on
Windows). The lock is held per write operation, not per handle, which suits
the long-running SPEC-002 server. Recovery runs only under the lock and
before every import. Duplicate detection also runs under the lock.
Read-only handles take no lock and never write. CLI read commands use them;
`--lock-timeout` applies to write commands. No new dependencies. Semantics:
`docs/STORAGE.md`.

Found in the final branch review and fixed before handoff: recovery during
`insert_session` discarded its report, so a long-lived handle would have
removed leftovers without saying so. It is now available through
`Store::take_recovery_report`, `simtel import` prints it, and the test
asserts it. `--lock-timeout` was also offered on read-only commands, where it
did nothing; it is now limited to `import` and `doctor`.

**Tests.** `crates/telemetry-storage/tests/concurrency.rs` (8) and
`crates/telemetry-cli/tests/cli_concurrency.rs` (3), on Linux and Windows CI.

### CR-002 (Medium): unbounded replay control queue

**Problem.** Controls went through an unbounded channel. `Cancel` was an
ordinary queued message, and shutdown drained the output only once.

**Reproduction (pre-fix code, temporary test, not kept).** With the output
queue full, 100,000 of 100,000 control messages were accepted (unbounded
growth). `shutdown()` then did **not** complete within 10 s: the Cancel was
queued behind the seeks, and the final `Ended` event blocked on the full
output queue. Log outside the repository: `cr002-repro-before.log`.

**Fix (`b03b1de`).** Bounded control queue (`control_capacity`, default 32).
`ReplayController::try_send`/`send_timeout` return `ControlError::Full`:
explicit backpressure, no silent coalescing. Cancel bypasses the queue
(atomic flag plus a wake channel observed while blocked on output) and
discards queued controls. `shutdown`/`Drop` drain until the engine exits.
FIFO order is preserved. Semantics: `docs/REPLAY.md`.

**Tests.** `crates/telemetry-replay/tests/control_queue.rs` (7): a
100,000-message flood bounded at the capacity; cancel with both queues full
and while paused; shutdown and drop under flood with a watchdog;
`send_timeout` release; FIFO pause/seek/speed/resume with an identical hash
over 5 runs; capacity validation. The real-data virtual-clock hash is
unchanged.

### CR-003: documentation

`ARCHITECTURE.md` now has an implementation-status table that separates
implemented, tested, cross-checked and deferred. Also updated: the storage
concurrency section (`docs/STORAGE.md`), the replay control semantics (new
`docs/REPLAY.md`), the regenerated CLI help with store concurrency and mapping
rules (`docs/CLI.md`, which `--mapping --help` pointed to but which had no
mapping format), and the SPEC-002/003 constraints from the real data (new
`docs/SPEC-002-003-CONSTRAINTS.md`, nothing implemented). The doc review also
corrected the storage and replay module docs: a misplaced code block, and a
determinism statement that overstated what holds for controller-sent controls.

## Release packaging (v0.0.1)

The owner approved candidate `f59c5e1` (CI run `48367668302`) on 2026-12-09
for publication as a replay-only pre-release, after the follow-up review
accepted CR-001 to CR-003. Release-only additions after that approval change
no product code. The changes are the `package` CI job, the
`scripts/smoke-release.sh` and `scripts/third-party-licenses.py` scripts,
the release notes and these documents.

* The `package` job in `.github/workflows/ci.yml` runs only after the Linux,
  Windows and cargo-deny jobs pass. It runs on native runners (ubuntu-24.04,
  windows-2025) with a clean release build (no cache). It smoke-tests the exact
  binary it packages (`scripts/smoke-release.sh`: version, concurrent import,
  list, inspect, verify, export, doctor, deterministic replay), adds
  `LICENSE`, `README.md`, the release notes and `THIRD-PARTY-LICENSES.txt`,
  and records SHA-256 of the binary and the archive.
* Locally on think3 the smoke script passed against the release build of this
  code. Virtual-clock trace hash of the synthetic smoke replay:
  `510476702e36413bd5d4d2a0f164cb571b79782df45b6c098f4804a8f0118834`
  (it must be the same on both platforms).
* The Linux binary needs glibc 2.34 or newer (highest symbol version of the
  local build). The CI job prints the value for the released build.
* The tag `v0.0.1`, the GitHub pre-release, `SHA256SUMS` and the download
  verification follow the merge into `main` and a green CI run on the merge
  commit. Their results are on the release page and in the release report.
  This file is part of the tagged commit and cannot record them.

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
* Independent re-review of the CR-001/CR-002 fixes.
* Store on network file systems (unsupported, untested).
* Local Windows run of the storage/CLI tests (no mingw toolchain on think3);
  they run in Windows CI only.
* Native AC EVO: all of SPEC-005.
