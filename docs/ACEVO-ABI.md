# Assetto Corsa EVO shared-memory ABI — ledger and status (SPEC-005A)

**Status (2026-12-22): provisional.** The decoder exists and is tested on
synthetic regions. Its ledger, `acevo-shm-1.0/ledger-0-provisional`,
restates the owner's preliminary analysis of the first real captures and a
community header; it has **not** been reproduced with this project's tools
on real data yet, because the capture archive was not on the development
machine when the code was written. Until `ledger-1` replaces it, every
native channel is `unverified`, and nothing in this document is a
validated statement about the game.

Design decisions: ADR-0012 (ledger, confidence classes, compatibility),
ADR-0013 (raw format), ADR-0014 (live source).

## Where the facts live

| What | Where |
|---|---|
| Offsets, types, units, provenance, validation, confidence | `crates/telemetry-acevo/src/abi.rs` (the only place) |
| Published ledger (generated; a test keeps it identical) | `docs/abi/acevo-shm-1.0_ledger-0-provisional.md` |
| Channel table and observation policy | `crates/telemetry-acevo/src/decode.rs` (`acevo-decoder-1`) |
| Print the ledger of a binary | `simtel acevo-abi [--json | --markdown]` |
| What a recording's fields did (incl. candidates) | `simtel raw-decode FILE --fields` (private output) |

## The interface, as far as observed

Three named file mappings, opened read-only with
`OpenFileMappingW(FILE_MAP_READ)`:

| Region | Name | Captured view (owner, v0.0.3 recorder) |
|---|---|---|
| physics | `Local\acevo_pmf_physics` | 4096 bytes |
| graphics | `Local\acevo_pmf_graphics` | 8192 bytes |
| static | `Local\acevo_pmf_static` | 4096 bytes |

The view sizes are page-rounded mapping sizes, not structure sizes. The
ledger only states how many bytes the decoder needs per region. Values
are little-endian; the layout corresponds to 4-byte structure packing.
The static region carries an interface version string and a game build
string; the owner read `1.0` and `0.10.2` from the captures.

No other mapping names are ever tried (no AC1/ACC names, no other
simulator). The game process is not inspected.

## Sources and their standing

| Source | Revision | License | Used as |
|---|---|---|---|
| Owner's captures (private) with the published v0.0.3 recorder | 2026-12, AC EVO 0.10.2, BMW M4 GT3 Evo, Nürburgring GP and Touristenfahrten | private data | the evidence; analysis pending on think3 |
| Owner's preliminary analysis of those captures | supplied with the SPEC-005A assignment | — | findings to reproduce, not assumptions |
| `dSyncro/acevo-shared-memory` | `9d54c2fea714e407e0bd3b8f8192a733b2df900f` | MIT | layout hypothesis (a C header); nothing copied |
| `albertowd/live-telemetry-evo`, `docs/SHARED_MEMORY.md` | `0dd9992cde4d599d8f914300957eb16955b05804` (develop) | no license file | description only; nothing copied |
| Vendor guide named by the second source (Steam guide 3707421508) | not retrieved (HTTP 429 on 2026-12-22) | unknown | **not used**; to be pinned when retrievable |

Offsets computed from the first source for 4-byte packing agree with every
offset of the owner's preliminary analysis (physics 0–676, graphics 188,
192, 2396, 2400, 3119–3121, 3124). That is agreement between two
descriptions, not validation.

No third-party code or text is included in the repository. Field keys are
this project's own names.

## Confidence classes (ADR-0012 §2)

`documented` · `independently cross-checked` · `empirically corroborated` ·
`candidate` · `unsupported` · `contradicted`. A channel is produced only
from the first three; its canonical mapping is `verified` only for the
first two. With the provisional ledger nothing is verified.

## What is decoded today (`acevo-decoder-1`)

Eighteen channels from the physics region, all `unverified`:
speed, engine speed, gear (stored index minus one), throttle, brake,
normalized steering input (no canonical mapping), three accelerations in
g, four tyre pressures (psi), four suspension travels (m) and the front
brake bias. The full matrix with units and canonical ids is in the
generated ledger.

Session identity comes from the static region (interface version, game
build, track, layout) and the car model text of the graphics region.

**Never decoded:** driver name and surname, vehicle identifiers (marked
`personal` in the ledger), any field of class `candidate` or below.

## Known open points (to be settled on the real captures)

| Topic | State |
|---|---|
| Steering | The physics field is a normalized input; the owner measured about −258° per unit for the BMW. No angle is published. A graphics field described as wheel degrees is a `candidate` for `input.steering`. |
| TC / ABS intervention | The two physics flags stayed zero in the owner's captures while the MoTeC export shows interventions: `contradicted`. Candidate HUD-rate flags in the graphics region are unvalidated. A zero is never shown as "no intervention". Settings (levels) are separate `candidate` fields. |
| Gear encoding | Reverse and neutral need a controlled test (runbook step 1). |
| Acceleration | Axis order from the description; signs and gravity convention open. |
| Brake bias | Front fraction; needs the controlled change of runbook step 2. Transient zeros near respawns are treated as invalid samples (range 0.01 to 0.99). |
| Position (graphics, first vehicle) | `candidate`. Kept in the ledger and the diagnostic dump only. No map, no alignment (SPEC-005B). |
| Lap timing fields | `candidate`. Not official lap times; not used (SPEC-005B). |
| Session status (live, pause, replay) | `candidate`; until validated the source reports `live` or `stale`, not `paused` or `game_replay`. |
| Producer cadence | Owner: physics about 333 Hz, graphics about 59–60 Hz. The recorder measures it per recording (`raw-inspect`: producer counter rate). A 100 Hz capture does not contain every producer update and is never called lossless. |
| Atomicity | Unknown. The counter is read before, inside and after each copy; an observation whose counter moved during every attempt is recorded and flagged but not decoded. A stable counter is not proof of an atomic write. |

## Compatibility policy (ADR-0012 §4)

| Static region says | Result | Decoding | Raw recording |
|---|---|---|---|
| interface `1.0`, build `0.10.2` | `supported` | yes | yes |
| interface `1.0`, another build | `untested_build` | only with `--accept-untested-build`, all unverified | yes |
| another interface version, malformed strings, too short | `unsupported` | no | yes |
| all zero | `no_session` (state `waiting`) | no | yes |

A game update therefore stops decoding until the ledger is revalidated on
that build. This is deliberate.

## Updating the ledger

1. Analyse private captures on think3 (never in CI); keep outputs outside
   the repository.
2. Change `abi.rs`: offsets, units, validation text, confidence class;
   bump the ledger id (`ledger-N`) and, if channels or policy change,
   `DECODER_VERSION`.
3. Regenerate `docs/abi/<id>.md` with `simtel acevo-abi --markdown`
   (the test `published_ledger_matches_the_table` fails otherwise).
4. Adjust the synthetic producer (`synth.rs`) deliberately if a decoded
   field moved; its offsets are literals so the tests are not circular.
5. Record the evidence in `docs/evidence/SPEC-005A.md`.
