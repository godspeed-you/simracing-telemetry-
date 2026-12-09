# Simracing Telemetry (working title)

Local-first, source-independent sim-racing telemetry: import, store, inspect and
replay recordings, with a live dashboard and coaching to follow. No cloud
service, account or external API is required. License: **Apache-2.0** (see
`LICENSE`).

**Status: v0.0.1 (SPEC-001) — replay-only pre-release.** Binaries for Linux
and Windows x86_64 with checksums: GitHub release `v0.0.1`. Release notes and
limitations: `docs/releases/v0.0.1.md`. MoTeC LD/LDX
import, durable local storage (safe for concurrent processes) and
deterministic replay work on Linux and Windows (CI) and have been checked
against the owner's real recordings on Linux. There is no server or dashboard
yet (SPEC-002). Native Assetto Corsa EVO integration is **not** verified; it is
deferred to SPEC-005. See `STATE.md`, `ARCHITECTURE.md` (implementation
status) and `docs/evidence/SPEC-001.md`.

## Build and try (synthetic data)

```sh
cargo build --release -p telemetry-cli          # Rust 1.94.0 via rust-toolchain.toml
B=target/release/simtel; S=$(mktemp -d)
$B synth-ld --out $S/demo.ld                    # deterministic SYNTHETIC fixture
$B import $S/demo.ld --store $S/store
$B inspect s-7a91e36555856997 --store $S/store
$B replay  s-7a91e36555856997 --store $S/store --speed 10
```

With your own MoTeC export: `simtel inventory /path/to/MoTec.7z`, then
`simtel extract … --dest /outside/the/repo` and `simtel import file.ld`. Keep
recordings outside the repository; never commit them.

## Documents

| Topic | File |
|---|---|
| Product, architecture, telemetry contract, roadmap | `PRODUCT.md`, `ARCHITECTURE.md`, `TELEMETRY.md`, `ROADMAP.md` |
| Current state and history | `STATE.md`, `HISTORY.md` |
| Specifications and ADRs | `docs/specifications/`, `docs/adr/` |
| CLI reference | `docs/CLI.md` |
| Schema / storage (incl. concurrency) / replay | `docs/SCHEMA.md`, `docs/STORAGE.md`, `docs/REPLAY.md` |
| MoTeC LD notes and cross-check | `docs/formats/MOTEC-LD.md` |
| Owner data inventory | `docs/data/MOTEC-INVENTORY.md` |
| AC EVO ABI status | `docs/ACEVO-ABI.md` |
| Dependencies and licenses | `docs/DEPENDENCIES.md` |
| Evidence and gate table | `docs/evidence/SPEC-001.md` |
| Release notes | `docs/releases/` |
| Spec reconciliation decisions | `docs/RECONCILIATION.md` |
| Constraints for SPEC-002/003 (not implemented) | `docs/SPEC-002-003-CONSTRAINTS.md` |
| Agent rules | `AGENTS.md`, `CLAUDE.md`, `prompts/` |

## Workspace

| Crate | Role |
|---|---|
| `telemetry-core` | units, channel/sample/session model, source contract, capability report |
| `telemetry-motec` | LD/LDX reader and importer, synthetic fixture generator |
| `telemetry-storage` | SQLite catalog + checksummed zstd chunk files |
| `telemetry-replay` | deterministic replay engine (virtual/real clock) |
| `telemetry-inventory` | safe archive/directory inventory and extraction |
| `telemetry-acevo` | raw shared-memory recorder contract (ABI unverified) |
| `telemetry-cli` | `simtel` executable |
