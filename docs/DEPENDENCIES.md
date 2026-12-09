# Dependency and license inventory (SPEC-001 F08)

Project license: **Apache-2.0**. Policy is permissive dependencies only,
enforced by `deny.toml` (cargo-deny) locally and in CI. Versions are pinned by
`Cargo.lock`, and builds use `--locked`. Toolchain: Rust 1.94.0
(`rust-toolchain.toml`).

## Direct dependencies (shipped in `simtel`)

| Crate | Version | License | Used by | Purpose |
|---|---|---|---|---|
| serde / serde_json | 1.0.230 / 1.0.157 | MIT OR Apache-2.0 | most crates | metadata, reports, JSON I/O |
| sha2 | 0.11.3 | MIT OR Apache-2.0 | core, storage, replay, inventory, acevo | SHA-256 for file identity, chunk and trace hashes |
| quick-xml | 0.42.0 | MIT | motec | LDX parsing (DTD rejected, depth and size limits) |
| rusqlite (bundled SQLite) | 0.43.0 | MIT (SQLite: public domain) | storage | catalog |
| zstd (+ zstd-sys 2.2.0, bundled libzstd) | 0.14.5 | BSD-3-Clause (zstd-sys: BSD-3-Clause AND BSD-2-Clause) | storage, acevo | chunk and raw-frame compression |
| crossbeam-channel | 0.5.17 | MIT OR Apache-2.0 | replay | bounded queues, `Select` for cancellation |
| sevenz-rust2 (no default features) | 0.27.0 | Apache-2.0 | inventory | in-process 7z reading (pure Rust, lzma-rust2) |
| clap (derive) | 4.6.10 | MIT OR Apache-2.0 | cli | argument parsing |
| libc (Unix only) | 0.2.191 | MIT OR Apache-2.0 | storage | `statvfs` free-space check |
| windows-sys (Windows only) | 0.61.2 | MIT OR Apache-2.0 | acevo | read-only named file mappings |

Third-party packages: 80 in `Cargo.lock` (all targets, including dev
dependencies). Normal and build dependencies come to 59 for
x86_64-unknown-linux-gnu and 63 for x86_64-pc-windows-msvc.
`cargo deny list` shows only Apache-2.0, MIT, BSD-2-Clause,
BSD-3-Clause, Unicode-3.0, Unlicense (as an OR alternative to MIT) and Zlib
(foldhash). `r-efi` is "MIT OR Apache-2.0 OR LGPL-2.1-or-later" and is used
under MIT/Apache-2.0. The wasm-only crates in the lockfile (`sqlite-wasm-rs`,
`wasm-bindgen`, `js-sys`) are MIT/Apache and are not built for Linux or Windows.

## Dev / tool-only

| Crate | License | Where | Note |
|---|---|---|---|
| sevenz-rust2 `compress` feature | Apache-2.0 | inventory dev-dependency | builds 7z test archives |
| i3rs-core 0.4.0 | MIT | `tools/ld-crosscheck` (separate lockfile, outside the workspace) | independent LD reference |
| motec-i2 0.2.0 | MIT | `tools/ld-crosscheck` | independent LD reference |

## Reviewed, not used

| Project | License | Reason |
|---|---|---|
| gotzl/ldparser | GPL-3.0 | copyleft; layout read for comparison only, no code copied |
| acevo-shared-memory 0.2.0, kerb 0.4.0 | MIT | AC EVO ABI claims without official provenance; recorded as leads in `docs/ACEVO-ABI.md` only |

## Checks run (think3, 2026-12-09)

| Command | Result |
|---|---|
| `cargo deny check` (cargo-deny 0.20.2, advisory DB fetched that day) | `advisories ok, bans ok, licenses ok, sources ok`, exit 0 |
| `cargo deny check` in `tools/ld-crosscheck` (same policy) | all ok; duplicate-version warnings only (quick-xml, syn) |

## Unsafe code

The workspace sets `unsafe_code = "deny"`. Local `#[allow(unsafe_code)]`
exists only for FFI:
* `telemetry-storage::free_space`: `libc::statvfs` (Unix).
* `telemetry-acevo::windows`: `OpenFileMappingW`, `MapViewOfFile`,
  `VirtualQuery`, `UnmapViewOfFile`, `CloseHandle`, and volatile reads of the
  mapped view.

Each block has a `SAFETY:` comment that states its invariants.
