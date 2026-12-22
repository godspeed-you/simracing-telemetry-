# Simracing Telemetry (working title)

Local-first, source-independent sim-racing telemetry: import, store, inspect and
replay recordings, with a live dashboard and coaching to follow. No cloud
service, account or external API is required. License: **Apache-2.0** (see
`LICENSE`).

**Status:** v0.0.3 (SPEC-003B: manual references, estimated delta,
traces and event comparison during replay and offline; four-digit PIN
pairing for tablets; a track map that shows positions where the data has
them) is the current replay-only pre-release; see
`docs/releases/v0.0.3.md` and `docs/evidence/SPEC-003B.md`. Current MoTeC
recordings contain no positions, so the map reports them as unavailable.
Everything is replay-only: native Assetto Corsa EVO integration is **not**
verified (SPEC-005), and no timing or track position is verified against
an independent source. See `STATE.md` and `ARCHITECTURE.md`.

The published Linux binary of v0.0.3 needs glibc 2.35 or newer (see
`docs/OPERATIONS.md`).

**Candidate on `spec-005/native-acquisition` (v0.0.4, SPEC-005A; not
released, not validated on the real game):** native Assetto Corsa EVO
acquisition on Windows. `simtel.exe serve --source acevo` shows live core
telemetry in the existing dashboard and can record raw data;
`simtel raw-inspect`, `raw-decode` and `import FILE.straw` verify, decode
and replay recordings on any platform. The decoder's ABI ledger is
validated on the owner's real captures of game build 0.10.2 (25 of 28
channels cross-checked against the MoTeC export of the same run); the
candidate has not run against the game itself yet. See
`docs/NATIVE-SOURCE.md`, `docs/ACEVO-ABI.md` and the gate status in
`docs/evidence/SPEC-005A.md`.

## Build and try (synthetic data)

```sh
cargo build --release -p telemetry-cli          # Rust 1.94.0 via rust-toolchain.toml
B=target/release/simtel; S=$(mktemp -d)
$B synth-ld --out $S/demo.ld                    # deterministic SYNTHETIC fixture
$B import $S/demo.ld --store $S/store
$B inspect s-7a91e36555856997 --store $S/store
$B replay  s-7a91e36555856997 --store $S/store --speed 10
```

Reference comparison on synthetic laps:

```sh
mkdir -p "$S/in/Synthetic GT/Synthetic Circuit"
$B synth-ld --profile laps --out "$S/in/Synthetic GT/Synthetic Circuit/laps.ld"
$B import "$S/in/Synthetic GT/Synthetic Circuit/laps.ld" --store $S/st --layout-from-folder
$B intervals --store $S/st                         # pick a consistent interval key
$B reference create <session> <interval> --store $S/st --label "Ref"
$B reference select <ref> --store $S/st
$B serve --store $S/st --session <session> --autoplay --speed 10   # Compare preset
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
| AC EVO ABI ledger and status | `docs/ACEVO-ABI.md`, `docs/abi/` |
| Native source, raw format, protocol additions (SPEC-005A) | `docs/NATIVE-SOURCE.md`, `docs/formats/STRAW.md`, `docs/PROTOCOL-005A.md`, ADR-0012 to ADR-0014 |
| Owner runbook for the gaming PC (German) | `docs/capture/RUNBOOK-005A.de.md` |
| Dependencies and licenses | `docs/DEPENDENCIES.md` |
| Evidence and gate table | `docs/evidence/SPEC-001.md` |
| Release notes | `docs/releases/` |
| Spec reconciliation decisions | `docs/RECONCILIATION.md` |
| Constraints for SPEC-002/003 | `docs/SPEC-002-003-CONSTRAINTS.md` |
| Reference engine: protocol 2, migration, evidence | `docs/PROTOCOL-003.md`, `docs/MIGRATION-003.md`, `docs/evidence/SPEC-003B.md` |
| Pairing (PIN) and operation | `docs/OPERATIONS.md`, `docs/adr/0009-short-pin-pairing.md` |
| Track map | `docs/TRACK-MAP.md`, `docs/adr/0010-track-geometry-and-positions.md` |
| Agent rules | `AGENTS.md`, `CLAUDE.md`, `prompts/` |

## Workspace

| Crate | Role |
|---|---|
| `telemetry-core` | units, channel/sample/session model, source contract, capability report |
| `telemetry-motec` | LD/LDX reader and importer, synthetic fixture generator |
| `telemetry-storage` | SQLite catalog + checksummed zstd chunk files |
| `telemetry-replay` | deterministic replay engine (virtual/real clock) |
| `telemetry-inventory` | safe archive/directory inventory and extraction |
| `telemetry-acevo` | AC EVO adapter: ABI ledger, decoder, read-only acquisition, raw recorder and replay (candidate; ledger validated for game build 0.10.2) |
| `telemetry-analysis` | pure reference-comparison algorithms (SPEC-003B) |
| `telemetry-reference` | reference service over the store, used by CLI and server (SPEC-003B) |
| `telemetry-track` | track geometry and vehicle-position model, providers, position wire format (SPEC-003B) |
| `telemetry-server` | `simtel serve`: HTTP/WebSocket server and embedded dashboard |
| `telemetry-cli` | `simtel` executable |
