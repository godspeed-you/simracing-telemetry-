# Assetto Corsa EVO shared-memory ABI — status and blocker (SPEC-001 req. 6, F07)

**Status: BLOCKED / unverified.** The gaming PC was unavailable, and no official,
version-specific ABI document from Kunos was found. `crates/telemetry-acevo`
therefore contains no AC EVO struct layout, mapping name, region size, unit or
sign convention. Decoding is deferred to SPEC-005 (native gates).

## What exists

* `RegionSpec` / `RecorderConfig`: the owner describes the regions to read in a
  JSON file. Nothing is built in.
* `RegionSource` with two implementations:
  * `MemRegion`, in memory, used by the synthetic tests.
  * `windows::NamedMapping` (`cfg(windows)`): `OpenFileMappingW(FILE_MAP_READ)`
    plus `MapViewOfFile`, read-only. The view size comes from `VirtualQuery`
    and is capped by `max_bytes`. Copies use volatile reads. `unsafe` is
    confined to this module, and every block carries a `SAFETY:` comment.
* `recorder::record`: a bounded snapshot loop. It records a monotonic
  timestamp and a sequence number per frame, and uses an optional packet
  counter at a configured offset. The counter is read before, during and after
  the copy, with retries; the result is `CounterStable`, `Inconsistent` or
  `Unchecked`. Explicit `CounterGap`, `Unchanged`, `Unavailable` and `Overrun`
  frames are written, and size and duration limits apply.
* Raw format `STRAW001` (`raw.rs`): a JSON header (schema label, game build,
  region specs, host OS) followed by checksummed, optionally zstd-compressed
  frames. The reader reports a truncated tail or corruption explicitly.
* CLI: `simtel raw-record --config cfg.json --out x.straw` (Windows) and
  `simtel raw-inspect x.straw`.

Tests:
* `crates/telemetry-acevo/tests/recorder.rs` runs synthetic regions on all
  platforms: counter gaps, unchanged frames, overruns, unavailable regions,
  stop and limits, truncation and corruption.
* A Windows-only test there creates a named mapping, records it and verifies
  it.
* `region.rs::counter_consistency_and_retries` covers torn reads: the counter
  moves during the copy, and the snapshot ends `Inconsistent` after the
  retries are used up.

## Unverified leads (NOT used in code)

Community projects (MIT-licensed Rust crates `acevo-shared-memory` 0.2.0 and
`kerb` 0.4.0) describe:

* mapping names `Local\acevo_pmf_physics`, `Local\acevo_pmf_graphics`,
  `Local\acevo_pmf_static`
* struct names `SPageFilePhysics`, `SPageFileGraphicEvo`, `SPageFileStaticEvo`
* `packetId` as the first `int` of the physics page

Neither crate cites an official source or a game build. The AC EVO 0.5 release
notes mention that shared memory is disabled while the setup page is open.
That should be checked on the rig, and the recorder records it as
`Unavailable` frames.

## Example config (owner-supplied; names are the unverified leads above)

```json
{
  "schema_label": "unverified-community-lead",
  "game_build": null,
  "regions": [
    { "id": "physics",  "mapping_name": "Local\\acevo_pmf_physics",  "counter": { "offset": 0, "width": 4 }, "max_bytes": 1048576 },
    { "id": "graphics", "mapping_name": "Local\\acevo_pmf_graphics", "max_bytes": 1048576 },
    { "id": "static",   "mapping_name": "Local\\acevo_pmf_static",   "max_bytes": 1048576 }
  ]
}
```

Using it records raw bytes only. Whether the counter at offset 0 actually
guards writes is unknown, so `CounterStable` is not proof of consistency.

## What is needed to unblock (SPEC-005)

1. On the gaming PC: game build, and whether the mappings exist and their real
   sizes (`raw-record` reports `Unavailable` and the view size).
2. Raw recordings of known manoeuvres (stationary, pit limiter, full lock,
   known gear changes) to derive and verify offsets, units and signs against
   the MoTeC export of the same run.
3. An ADR that fixes the decoded layout with evidence, then a decoder and a
   mapping version.
4. Session-0 / service-isolation question from ADR-0003: run as an ordinary
   user process first.
