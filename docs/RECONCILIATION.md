# Specification reconciliation (bootstrap, 2026-12-09)

The specification bundle was drafted before the owner's bootstrap
instructions. Where they conflict, the owner's later instruction wins. The
affected documents have been updated, and this file records each decision.

| # | Topic | Bundle said | Owner's bootstrap instruction | Resolution |
|---|---|---|---|---|
| 1 | License | "owner chooses final name and license", "do not introduce a license unilaterally", "No license selected" (README, ROADMAP, STATE, IMPLEMENT-001) | "The project license is Apache-2.0"; the existing repository already has an Apache-2.0 `LICENSE` | **Apache-2.0.** README, ROADMAP and STATE updated; the `LICENSE` file is kept unchanged. |
| 2 | GPL dependencies | "avoid GPL … until owner license clarified" (AGENTS/CLAUDE) | License is Apache-2.0 | Still avoided: copyleft is incompatible with permissive distribution. Enforced by `deny.toml`. AGENTS/CLAUDE wording updated. |
| 3 | Pushing | "no push/tag/release without explicit owner approval" (AGENTS/CLAUDE); "do not push" (IMPLEMENT-001 phase C) | Push the implementation branch; no release, tag or merge to `main`; do not start SPEC-002 | **Pushing `spec-001/foundation` is approved.** Tags, releases and merges still need explicit approval. |
| 4 | Archive location | copy to `data/input/` or pass an external path (DATA-INPUTS) | inspect the provided archive | An external path was used. `data/` is git-ignored either way. |
| 5 | Project name | working title | "provisionally Simracing Telemetry" | The binary is `simtel`; crates use the `telemetry-` prefix; the store directory is `simracing-telemetry`. |
| 6 | Car folder name | "Daytona SP3" (DATA-INPUTS) | — | The archive folder is "Ferrari Daytona SP3"; the inventory uses the actual name. |
| 7 | `.rpy` replay file | mentioned as available (DATA-INPUTS, STATE) | out of first-release scope | Not in `MoTec.7z`; not investigated. |

## Engineering decisions for unspecified details

* **Session identity.** `s-` plus the first 16 hex digits of the source
  SHA-256. This is deterministic and makes duplicate imports idempotent.
* **Channel start time.** LD has no per-channel start time, so all channels
  start at t = 0. This is recorded as a note on every session.
* **Laps.** Every lap derived from LDX is `Uncertain`. Edge laps are
  `complete = No`, and none is a PB candidate (TELEMETRY.md).
* **Timestamps.** Integer nanoseconds, `t_i = start + floor(i·1e9/hz)`, so no
  floating-point drift over long sessions.
* **Unknown units** stay in source units, flagged. `units-2` only adds
  unambiguous SI-convertible strings that were seen in real data.
* **Canonical mapping.** The built-in table is empty (`builtin-0`). Name-based
  candidates for the AC EVO export are listed as a SPEC-002 prerequisite and
  are not applied silently.
* **Windows recorder.** Delivered as a configuration-driven raw recorder with
  no built-in ABI (see `docs/ACEVO-ABI.md`).
