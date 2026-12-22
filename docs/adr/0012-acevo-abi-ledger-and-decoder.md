# ADR-0012: AC EVO ABI ledger, versioned decoder and compatibility policy (SPEC-005A)

Status: accepted for the SPEC-005A candidate, 2026-12-22 (owner
authorization of SPEC-005A). Amends ADR-0001 and replaces the "no ABI"
status of `docs/ACEVO-ABI.md`.

## Context

The owner recorded the first raw captures of the three named shared-memory
regions of Assetto Corsa EVO with the published v0.0.3 recorder. No
version-specific ABI document from the game vendor is pinned in this
repository; community descriptions exist and agree with the owner's
preliminary offsets. The decoder therefore has to be built on recorded
evidence, per field, and must say for every value how well it is
supported.

## Decisions

1. **The ledger is the contract, and it is data.** `telemetry-acevo::abi`
   holds one versioned table per supported interface version. Each field
   has: region, byte offset, representation and count, unit and scaling,
   sign convention, array order, missing/sentinel behaviour, provenance,
   validation method, uncertainty and a confidence class. The published
   ledger (`docs/abi/`) is generated from that table (`simtel acevo-abi`)
   and a test keeps the two identical. Layout facts never appear anywhere
   else in the code base: the canonical contract, the server and the
   dashboard see channels, not offsets.

2. **Confidence classes.** `documented` (vendor documentation pinned by
   revision), `independently_cross_checked` (agrees with an independent
   measurement of the same quantity, normally the MoTeC export of the same
   run, on recognizable events), `empirically_corroborated` (behaves as
   expected in controlled manoeuvres or internal consistency checks, no
   independent source), `candidate` (plausible, not validated),
   `unsupported` (present in a description, not usable), `contradicted`
   (evidence against the described meaning). Community descriptions alone
   never raise a field above `candidate`.

3. **What is decoded.** A channel is produced only from fields of class
   `empirically_corroborated` or better. Its canonical mapping is marked
   `verified` only for `independently_cross_checked` or `documented`
   fields; otherwise the channel carries the `mapping_unverified` quality
   flag. `candidate` fields are listed in the ledger and available to the
   diagnostic dump (`simtel raw-decode --fields`) but never reach the
   stream, the store or the dashboard. `unsupported` and `contradicted`
   fields produce nothing: a channel that is not produced is missing, not
   zero.

4. **Identity and compatibility.** The decoder identifies the producer
   from the static region only (interface version string and game build
   string at their ledger offsets, both required to be well-formed ASCII).
   * interface version in the ledger **and** game build in the ledger's
     tested list: `supported`;
   * interface version in the ledger, game build not tested:
     `untested_build`. Nothing is decoded unless the operator passes
     `--accept-untested-build`; then every channel is unverified and the
     session is labelled accordingly;
   * anything else (unknown interface version, unreadable or malformed
     static region, a region shorter than the ledger's extent):
     `unsupported`. Nothing is decoded.
   Raw acquisition and recording do not depend on the decoder and continue
   in all three cases, labelled with the compatibility result. Process
   enumeration is not used to identify the game (least privilege; no API
   beyond the three named mappings).

5. **Observation policy** (identical for live acquisition and raw replay;
   a pure function of the observation sequence):
   * regions are observed independently; a decoded sample carries the
     capture time of the observation it came from, never a time from
     another region;
   * an observation shorter than the ledger extent, or zero-filled behind
     its first word, produces no samples (`invalid observation`);
   * byte-identical to the previous observation of the region: duplicate,
     no samples;
   * update counter lower than before (other than a wrap of the 32-bit
     counter): producer reset, reported as a discontinuity; the stream
     starts a new epoch;
   * counter advanced by more than one: producer updates were not
     observed. This is counted and reported; it is not a gap in the
     recording and the capture is never called lossless;
   * a value outside the ledger's valid range, or NaN/Inf, is an `invalid`
     sample (never clamped, never replaced);
   * no new physics observation for longer than the stale threshold
     (500 ms) while the region is readable: `stale` (or `paused` /
     `game_replay` when the session-status field, once validated, says
     so). Stale data is never re-emitted as current.

6. **Versions.** `abi` (ledger id, e.g. `acevo-shm-1.0/ledger-N`) and
   `decoder` (`acevo-decoder-N`) are stored with every decoded session
   (`SourceInfo.parser`, `mapping_version`) and shown by `inspect`. Any
   change of an offset, scaling, range or policy bumps one of them.

7. **Steering.** The physics steering field is a per-car normalized input
   as far as the evidence goes; it is exposed as a source channel without
   a canonical mapping. `input.steering` (radians at the wheel) is mapped
   only from a field validated as an angle. A per-car calibration is never
   applied to other cars.

8. **Privacy.** The ledger marks personal fields (driver name and surname,
   vehicle identifiers). The decoder does not read them; diagnostics,
   logs, the API and the dashboard never contain raw region bytes. Raw
   recordings contain them and stay local (they are private data).

## Amendment 1 (2026-12-22, after the analysis of the first real captures)

The owner's captures of game build 0.10.2 changed three points; the
evidence is in `docs/evidence/SPEC-005A.md` §2–§3.

* **§5, new data is defined by the update counter.** An observation whose
  bytes changed while the counter did not advance is not a producer
  update: it is counted and not decoded. In the captures this happened
  only around respawns (values ramping through zero), never while
  driving. This replaces "bytes changed with the same counter are
  decoded".
* **§3, channels may come from the graphics region.** Each sample still
  carries the capture time of the observation of its own region. The
  brake bias is taken from the electronics block of the graphics region,
  because the physics copy ramps through zero at respawns.
* **TC and ABS.** The intervention indicators are the physics fields at
  204 and 252 (cross-checked against the MoTeC intervention channels) and
  are decoded as `assist.tc_active` / `assist.abs_active`. The fields at
  672 and 676 are `contradicted`. Settings (levels) remain candidates and
  are not decoded: indicator and setting stay separate.

Ledger `acevo-shm-1.0/ledger-1` and decoder `acevo-decoder-2` implement
this amendment; `ledger-0-provisional` and `acevo-decoder-1` existed only
in the first candidate build and in no recording that is kept.

## Consequences

Native channel ids are `acevo.<name>`; a decoded recording is a
`native_raw` session, never a MoTeC session. A game update makes the
build `untested_build` until the ledger is revalidated: this is visible
and deliberate. Third-party struct definitions are used as hypotheses
only; revisions and licenses are recorded in `docs/ACEVO-ABI.md`.
