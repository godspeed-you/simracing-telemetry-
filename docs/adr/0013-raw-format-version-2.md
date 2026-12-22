# ADR-0013: Raw recording format version 2 (SPEC-005A)

Status: accepted for the SPEC-005A candidate, 2026-12-22.

## Context

`STRAW001` version 1 (v0.0.1 to v0.0.3) assumes that every region is open
when recording starts: the header carries the observed size of each
region, and the recorder writes synchronously in the sampling loop.
SPEC-005A needs two things version 1 cannot express:

* a recording that starts **before** the game (regions appear, disappear
  and reappear, possibly with another size), and
* recording **concurrently** with the live dashboard through a bounded
  queue, where a slow disk must not block acquisition, so the recording
  can miss observations that the live path saw. That loss has to be in
  the file.

Version 1 readers stop at an unknown frame kind as `corrupt`, so new
frame kinds in a file that claims version 1 would be wrong.

## Decisions

1. **Version 2 keeps the container.** Magic `STRAW001`, the 14-byte
   prefix, the JSON header, the 49-byte frame header, the checksum rule
   and the codecs are unchanged. The version field is `2`.
2. **New frame kinds** (version 2 only):
   * `7 RegionOpened`: a region became readable. Payload: observed size
     and captured size (two u64 LE). Written at the first successful open
     and after every reopen.
   * `8 RecorderGap`: the recorder did not store observations that were
     acquired (queue overflow or a write error that was recovered).
     `region` is the region index or `0xFFFF` for all. Payload: number of
     lost observations (u64 LE), capture time of the first and of the
     last lost observation (two u64 LE).
3. **`Unchanged` in version 2** means: the captured bytes are identical
   to the previous `Snapshot` of this region in the file (exact byte
   comparison, independent of any counter). A reader reconstructs the
   observation from that snapshot. Version 1 semantics (counter equal)
   are kept for version 1 files.
4. **`Unavailable`** is written when a region becomes unreadable and then
   at most once per second while it stays so (version 1 wrote one per
   tick). The absence of frames for a region between an `Unavailable` and
   the next `RegionOpened` means "still unavailable".
5. **Header additions** (optional JSON fields, ignored by version 1
   readers of version 1 files and required for nothing): `requested_hz`,
   `capture_mode` (`unchecked` or `dedup`), `compat` (compatibility
   result of ADR-0012 at start, if known), `abi`. Region sizes in the
   header may be `0` (not open at start); sizes are then taken from
   `RegionOpened`.
6. **Reading.** The reader accepts versions 1 and 2 and reports the
   version. Limits are unchanged (header 1 MiB, frame 64 MiB, caller
   size limit); a streaming reader is added so that inspection and
   decoding do not hold a whole recording in memory. Unknown versions
   and unknown kinds are refused, never skipped.
7. **Writing.** v0.0.4 writes version 2 only (`raw-record` and the
   recorder of `serve --source acevo`). Version 1 files stay readable
   forever; there is no in-place conversion.
8. **Interrupted recordings.** Every frame is self-checksummed and
   appended; the writer flushes at least once per second. After a crash
   or power loss the reader returns all complete frames and reports the
   truncated tail (unchanged rule). A file without an `End` frame is
   reported as `incomplete`.

## Consequences

The released v0.0.3 binary refuses version 2 files with
`unsupported raw format version 2` (explicit, by design). The owner's
existing version 1 captures remain valid inputs for the decoder and all
tools.
