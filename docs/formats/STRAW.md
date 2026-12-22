# Raw recording format `STRAW001` (versions 1 and 2)

Implemented in `crates/telemetry-acevo/src/raw.rs`; decisions in ADR-0013.
A raw recording stores what the reader copied from the simulator's
shared-memory regions, before any decoding. It is private data (it can
contain player names and vehicle identifiers) and never belongs in Git.

## Container (both versions)

```text
file  := "STRAW001" version(u16 LE) header_len(u32 LE) header_json frame*
frame := "FRM1" kind(u8) region(u16) consistency(u8) seq(u64) mono_ns(u64)
         counter(i64; i64::MIN = none) raw_len(u32) stored_len(u32)
         codec(u8) checksum[8] payload(stored_len)
```

All integers are little-endian. `checksum` is the first 8 bytes of SHA-256
over the frame header (checksum zeroed) followed by the uncompressed
payload. `codec` is 0 (stored) or 1 (zstd; payloads of 64 bytes or more).
`seq` counts frames in the file; `mono_ns` is the monotonic capture time
of the recorder. Neither ever decreases. `region` is an index into
`header.regions`, or `0xFFFF` for frames that belong to no region.

Limits enforced by the reader whatever the file says: header 1 MiB, 16
regions, frame payload 64 MiB, total size as given by the caller.

## Header (JSON)

`format`, `producer`, `schema_label`, `game_build`, `host_os`,
`sample_rate_hz` (the requested polling rate), `regions[]` (`index`, `id`,
`mapping_name`, `observed_size`, `captured_size`, `counter`), `notes[]`.
Version 2 adds the optional `capture_mode` (`unchecked` or `dedup`),
`compat` and `abi`. In version 2 the region sizes in the header are 0;
sizes come from `RegionOpened` frames. Sizes are mapping view sizes
(page rounded), not structure sizes.

## Frame kinds

| Kind | Version | Meaning | Payload |
|---|---|---|---|
| 1 `Snapshot` | 1, 2 | bytes of one observation | the bytes |
| 2 `CounterGap` | 1 | the configured counter advanced by more than one | previous counter (i64) |
| 3 `Unavailable` | 1, 2 | the region could not be read. Version 1: one per tick. Version 2: at the transition, then at most one per second | reason (UTF-8; error kind and OS code, never a path) |
| 4 `Overrun` | 1, 2 | the sampling tick was late by more than one period | lateness in ns (u64) |
| 5 `Unchanged` | 1, 2 | no payload. Version 1: counter equal to the previous snapshot. Version 2: bytes identical to the previous `Snapshot` of the region (exact comparison) | — |
| 6 `End` | 1, 2 | the recording ended in an orderly way | reason (UTF-8) |
| 7 `RegionOpened` | 2 | the region became readable (first open, or reopened with another size) | observed size, captured size (u64, u64) |
| 8 `RecorderGap` | 2 | observations were acquired but not stored (recorder queue full or a recovered write problem) | count, capture time of the first and last lost observation (u64 x 3) |

`consistency` of a snapshot: 0 unchecked (no counter configured), 1 the
counter was identical before, inside and after the copy, 2 the counter
moved during every attempt (kept, flagged, not decoded). A stable counter
is evidence, not proof, of a consistent copy.

## Reading rules

* Versions 1 and 2 are accepted; any other version is refused. Kinds 7
  and 8 in a version 1 file are corrupt.
* Reading stops at the first frame that is incomplete (`truncated tail`)
  or fails its structure or checksum (`corrupt`); everything before it is
  returned and the problem is reported. Nothing is skipped.
* A file without an `End` frame is `incomplete` (interrupted recording):
  all complete frames are valid.
* In version 2, the observation of an `Unchanged` frame is the previous
  `Snapshot` of that region. Between an `Unavailable` and the next
  `RegionOpened` the region is unavailable.

## Writing

v0.0.4 writes version 2 (`simtel raw-record`, `simtel serve --source acevo
--record`). The writer flushes at least once per second, so a crash loses
at most about one second. The v0.0.3 discovery recorder
(`recorder::record`, version 1) is kept in the code for backward-reading
tests. The released v0.0.3 binary refuses version 2 files with
`unsupported raw format version 2`.

## What a recording does and does not prove

It contains the observations the recorder polled, with their capture
times. Producer updates between two polls are not in it: at 100 Hz
polling of a producer that updates about 333 times per second, most
physics updates are not captured. `raw-inspect` reports the polled rate,
the rate of new data and the producer's counter rate so that this is
visible. Regions are copied one after the other, not simultaneously.
