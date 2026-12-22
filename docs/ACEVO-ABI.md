# Assetto Corsa EVO shared-memory ABI — ledger and status (SPEC-005A)

**Status (2026-12-22): evidence-based for one game build.** The ledger
`acevo-shm-1.0/ledger-1` rests on the owner's four real captures of game
build 0.10.2 (one car, two layouts, single-car sessions) and on the MoTeC
export of one of those runs. It is not a vendor specification: every entry
states what it was checked against and what is still open. Anything not
covered by the captures is a `candidate` and is not decoded.

Design decisions: ADR-0012 (ledger, confidence classes, compatibility),
ADR-0013 (raw format), ADR-0014 (live source). Evidence with numbers:
`docs/evidence/SPEC-005A.md` §2–§3.

## Where the facts live

| What | Where |
|---|---|
| Offsets, types, units, provenance, validation, confidence | `crates/telemetry-acevo/src/abi.rs` (the only place) |
| Published ledger (generated; a test keeps it identical) | `docs/abi/acevo-shm-1.0_ledger-1.md` |
| Channel table and observation policy | `crates/telemetry-acevo/src/decode.rs` (`acevo-decoder-2`) |
| Print the ledger of a binary | `simtel acevo-abi [--json | --markdown]` |
| What a recording's fields did (incl. candidates) | `simtel raw-decode FILE --fields` / `--dump-fields DIR` (private output) |
| Analysis used for the validation | `research/acevo/analyze.py` (research only; reads private exports) |

## The interface, as observed

Three named file mappings, opened read-only with
`OpenFileMappingW(FILE_MAP_READ)`:

| Region | Name | Captured view | Update counter | Observed cadence |
|---|---|---|---|---|
| physics | `Local\acevo_pmf_physics` | 4096 bytes | i32 at offset 0 | 333.3 updates/s |
| graphics | `Local\acevo_pmf_graphics` | 8192 bytes | i32 at offset 0 | 58.9 to 59.8 updates/s |
| static | `Local\acevo_pmf_static` | 4096 bytes | none | written once per session |

The view sizes are page-rounded mapping sizes, not structure sizes; the
ledger only states how many bytes the decoder needs (680 / 3124 / 208).
Values are little-endian with 4-byte structure packing. The static region
carries the interface version (`1.0`) and the game build (`0.10.2`).

No other mapping names are ever tried (no AC1/ACC names, no other
simulator). The game process is not inspected.

## Sources and their standing

| Source | Revision | License | Used as |
|---|---|---|---|
| Owner's four captures (private) with the published v0.0.3 recorder | 2026-12, AC EVO 0.10.2, BMW M4 GT3 Evo, Nürburgring GP and Touristenfahrten, 100 Hz polling, 2,610 s | private data | **the evidence** |
| MoTeC export of the 25-minute run (private) | 66 channels, 1,271 s | private data | independent cross-check |
| Owner's preliminary analysis | supplied with the SPEC-005A assignment | — | findings to reproduce (all reproduced; see the evidence) |
| `dSyncro/acevo-shared-memory` | `9d54c2fea714e407e0bd3b8f8192a733b2df900f` | MIT | layout hypothesis (a C header); nothing copied |
| `albertowd/live-telemetry-evo`, `docs/SHARED_MEMORY.md` | `0dd9992cde4d599d8f914300957eb16955b05804` (develop) | no license file | description only; nothing copied |
| Vendor guide named by the second source (Steam guide 3707421508) | not retrieved (HTTP 429 on 2026-12-22) | unknown | **not used**; to be pinned when retrievable |

The community header's **offsets** held for every field validated here.
Its **descriptions** did not always: offsets 204 and 252, described as TC
and ABS settings, are the intervention indicators; offsets 672 and 676,
described as intervention flags, stayed zero in every observation.

No third-party code or text is in the repository. Field keys are this
project's own names.

## Confidence classes (ADR-0012 §2)

`documented` · `independently cross-checked` · `empirically corroborated` ·
`candidate` · `unsupported` · `contradicted`. A channel is produced only
from the first three; its canonical mapping is `verified` only for the
first two.

## What is decoded (`acevo-decoder-2`)

| Channels | Field | Class | Verified |
|---|---|---|---|
| speed, engine speed, gear, throttle, brake | physics 28, 20, 16, 4, 8 | cross-checked against MoTeC | yes |
| lateral acceleration | physics 44 | cross-checked (MoTeC G_LAT, in g) | yes |
| longitudinal acceleration | physics 52 | corroborated (speed derivative) | no |
| tyre pressures ×4, suspension travel ×4, slip ratio ×4 | physics 88, 184, 640 | cross-checked, wheel order LF RF LR RR | yes |
| tyre air temperature ×4 (no canonical id) | physics 152 | cross-checked (MoTeC TYRE_TAIR) | — |
| fuel | physics 12 | cross-checked | yes |
| TC intervening, ABS intervening | physics 204, 252 | cross-checked (every MoTeC intervention covered) | yes |
| brake bias (front fraction) | graphics 1880 (electronics block) | corroborated (one setting, equals the MoTeC torque split) | no |
| normalized steering input (no canonical id) | physics 24 | corroborated | — |

28 channels. Gear is the stored index minus one (reverse −1, neutral 0).
Session identity comes from the static region (interface, build, track,
layout) and the car model text of the graphics region.

**Never decoded:** driver name and surname, vehicle identifiers (marked
`personal`), and every `candidate` or `contradicted` field: vertical
acceleration, wheel loads, camber, slip angle, heading/pitch/roll,
velocities, contact points, vehicle coordinates, lap timing, pit and
lap-validity flags, the status field, electronics levels, ride height,
clutch, water temperature, the fields at 672/676.

## Observation policy facts the captures established

* **The update counter decides what is new.** While driving, every changed
  observation has an advanced counter (0 exceptions in 108,000 unique
  observations of the two GP captures). Bytes that change while the
  counter stands still occurred only around the two respawns (594
  observations): values ramp to zero and back. Such observations are
  counted and not decoded.
* **Respawns** show, in order: a stopped counter with ramping values
  (about 1 s), a zero-filled region with the counter running at about
  twice its rate (about 0.8 s), a stopped counter again (about 2 s), then
  normal data. The graphics status field is 3 during the first part and
  the vehicle coordinates jump (3,537 m and 2,431 m). The decoder reports
  `stale` for these intervals and produces no physics sample.
* **A 100 Hz capture is a subset.** The counter advances by 3 or 4 per
  observation: two thirds of the physics updates are not captured. This
  is reported per recording (`skipped producer updates`); nothing is
  called lossless.
* **Atomicity is unknown.** The counter is read before, inside and after
  each copy by the v0.0.4 reader; the v0.0.3 captures were made without
  that check. No torn observation was identified in them (speed against
  velocity vector, wheel data against MoTeC stay within noise), which
  does not prove there was none.

## Open points

| Topic | State |
|---|---|
| Steering angle | The physics field is a normalized input: MoTeC STEERANGLE = −258.00° × value for this car, the graphics degrees field = +336° × value. Two different factors, so no angle is published and no factor is ever applied to another car. |
| Brake bias | One setting only (0.57 natively; the MoTeC front torque fraction of the same run is 0.5707). The controlled change (runbook step 2) decides between `corroborated` and `cross-checked`. |
| TC / ABS levels (settings) | Candidate bytes in the electronics block changed in the capture where the owner changed settings; without notes they cannot be assigned. Runbook step 2. |
| Neutral and reverse against the HUD | Reverse is cross-checked against MoTeC (−1); neutral at standstill matches in few samples. Runbook step 1. |
| Longitudinal and vertical acceleration | Longitudinal: scale from the speed derivative (9.73 m/s² per unit); the 20 Hz MoTeC channel is too coarse. Vertical: no reference. |
| Lateral sign | Same sign as MoTeC G_LAT; which side is positive in road terms is not established. |
| Session status (pause, replay, menu) | 2 while driving, 3 during respawn transitions; everything else needs the lifecycle capture. Not used: the source reports `live` or `stale`. |
| Position and timing | Candidates with strong internal consistency (see the evidence); not used before SPEC-005B. On Touristenfahrten the lap timer and the last-lap value describe different stretches. |
| Other cars, other builds, multi-car sessions | Not covered. Another build is `untested_build`. |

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

1. Analyse private captures on think3 (never in CI):
   `simtel raw-decode FILE --dump-fields DIR`, then
   `research/acevo/analyze.py internal DIR` and, with a MoTeC dump of the
   same run, `analyze.py motec DIR DUMP`. Keep all output outside the
   repository.
2. Change `abi.rs`: offsets, units, validation text, confidence class;
   bump the ledger id (`ledger-N`) and, if channels or policy change,
   `DECODER_VERSION`.
3. Regenerate `docs/abi/<id>.md` with `simtel acevo-abi --markdown`
   (the test `published_ledger_matches_the_table` fails otherwise).
4. Adjust the synthetic producer (`synth.rs`) deliberately if a decoded
   field moved; its offsets are literals so the tests are not circular.
5. Run the private regression
   (`SIMTEL_ACEVO_CAPTURES=<dir> cargo test -p telemetry-acevo --test real_captures`)
   and record the evidence in `docs/evidence/SPEC-005A.md`.
