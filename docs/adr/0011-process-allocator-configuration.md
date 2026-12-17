# ADR-0011: Process allocator configuration of `simtel serve` (CR-016)

Status: accepted, 2026-12-17. Records the contract of
`crates/telemetry-server/src/memory.rs` introduced after the SPEC-003B
soak (`docs/evidence/SPEC-003B.md` §3.5).

## Context

With default glibc settings the long-running server kept freed memory in
per-thread arenas and raised its mmap threshold after large frees; the
30-minute soak grew to 236 MiB. A fixed mmap threshold, two arenas and a
trim after comparison reloads kept it at 124 MiB. mimalloc was measured
and rejected (higher baseline and peaks). The settings are process-wide,
so their scope and interaction with operator settings must be explicit.

## Decisions

* **Scope.** Only `simtel serve` configures the allocator, as the first
  action of the command, before the async runtime and its worker and
  blocking pools exist. Library users and all other commands keep the
  defaults.
* **Targets.** Linux with glibc: `mallopt(M_MMAP_THRESHOLD, 128 KiB)`,
  `mallopt(M_ARENA_MAX, 2)` and `malloc_trim(0)` after comparison work.
  Windows, macOS, musl and other targets: no tuning, no trim (no-ops). No
  Windows-specific allocator without measured need (CR-015).
* **Operator settings win.** A parameter is not set when the operator
  configured it through `MALLOC_MMAP_THRESHOLD_` / `MALLOC_ARENA_MAX` or
  through `GLIBC_TUNABLES` (`glibc.malloc.mmap_threshold`,
  `glibc.malloc.arena_max`). Other tunables are left untouched.
* **Return values.** `mallopt` returns 1 on success and 0 when glibc
  rejects the value. The result of each parameter (`applied`,
  `operator_override`, `rejected`, `unsupported_target`) is kept and
  reported in `/api/v1/diagnostics` under `allocator`; a rejection is
  printed once as a warning and the defaults stay in effect (correct, only
  less memory-efficient). `malloc_trim`'s result (whether memory was
  released) is informational and ignored.
* **Where trimming runs.** Only on the comparison worker or a blocking
  worker after publication, never under the hub lock and never on an
  async worker.
* **No effect on results.** Allocator settings change where memory comes
  from, not values: replay traces, comparison outputs and hashes are
  identical (the SPEC-001 trace hash is checked in CI with the tuned
  binary).

## Consequences

Memory behaviour on Windows relies on the system heap and is measured by
the CR-015 stress job; full native Windows resource validation remains a
SPEC-005 item.
