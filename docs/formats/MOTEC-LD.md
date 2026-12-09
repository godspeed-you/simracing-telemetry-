# MoTeC LD / LDX — reader notes, provenance and open ambiguities

Reader: `crates/telemetry-motec` (`ld.rs`, `ldx.rs`, `import.rs`), reader
version string `ld-reader-1`.

## Provenance

MoTeC does not publish the LD format. The reader was written from the
community-documented layout, cross-read in three independent open-source
readers. **No code was copied** from any of them.

| Project | License | Use here |
|---|---|---|
| gotzl/ldparser (Python) | GPL-3.0 | Layout read for comparison only. Not a dependency, no code copied (GPL is incompatible with the project's permissive distribution). |
| i3rs-core 0.4.0 (Rust) | MIT | Layout comparison; run-only reference in `tools/ld-crosscheck` (not shipped). |
| motec-i2 0.2.0 (Rust) | MIT | Layout comparison; run-only reference in `tools/ld-crosscheck` (not shipped). |

All three agree on the offsets used below. Where they disagree, the
disagreement is listed under *Ambiguities* and the reader flags affected
channels instead of guessing.

## Layout used (little-endian)

Header (0x6E2 bytes, first u32 = 0x40):
`0x08` channel-meta pointer, `0x0C` channel-data pointer, `0x24` event pointer,
`0x46` device serial (u32), `0x4A` device type [8], `0x52` device version (u16),
`0x56` channel count (u32), `0x5E` date [16], `0x7E` time [16], `0x9E` driver [64],
`0xDE` vehicle [64], `0x15E` venue [64], `0x624` short comment [64].

Event block: name [64], session [64], comment [1024], venue pointer (u16) at +1152.
Venue: name [64], vehicle pointer (u16) at +1098. Vehicle: id [64], weight (u32)
at +192, type [32] at +196, comment [32] at +228.

Channel record (≥ 84 bytes, linked list): prev, next, data pointer, sample count
(u32 ×4), counter (u16), datatype class @18, datatype size @20, rate Hz @22,
shift @24, mul @26, scale @28, decimal places @30 (i16), name @32 [32],
short name @64 [8], unit @72 [12].

Strings are NUL-terminated within their field and decoded losslessly: valid
UTF-8 is kept, other bytes are escaped as `\xNN`. No encoding is guessed.

## Datatypes

| class | size | decoded as | status |
|---|---|---|---|
| 3 or 5 | 2 | i16 | agreed by all references |
| 3 or 5 | 4 | i32 | agreed |
| 7 | 2 | f16 | agreed |
| 7 | 4 | f32 | agreed |
| 0 | 2 / 4 | i16 / i32 | **ambiguous**: decoded as integer like ldparser and i3rs-core, but flagged `DatatypeAmbiguous` because motec-i2 calls it "beacon" |
| other | — | — | unsupported; channel kept in the catalog without samples |

## Conversion

`value = raw / (scale · 10^dec) · mul + shift`, evaluated as one division by the
combined divisor (correctly rounded), with identity steps skipped so `-0.0`
survives. Raw values are stored unchanged; conversion parameters are stored per
channel (`SourceConversion::MotecLinear`).

## Ambiguities (flagged, not resolved)

1. **Order of `shift` and `mul`.** The references disagree on whether `shift`
   is applied before or after `mul`. When `shift ≠ 0` and `mul ≠ 1`, the
   channel gets `ConversionAmbiguous`.
2. **Datatype class 0.** See table. Decoded but flagged until verified.
3. **Signedness of `mul`/`scale`/`shift`.** motec-i2 reads `shift`, `mul` and
   `scale` as unsigned, while this reader and i3rs-core read them as i16. The
   two only differ for values ≥ 0x8000, which none of the real channels use
   (all have `mul 1, scale 1, shift 0`). `scale = 0` makes the conversion
   non-evaluable: the channel gets `ConversionInvalid`, and its samples are
   reported invalid, never replaced.
4. **Channel start time.** LD stores no per-channel start offset. All channels
   are assumed to start at t = 0, and every imported session carries a note
   saying so.
5. **LDX marker time unit.** Marker `Time` attributes carry no unit. The
   importer accepts a unit hypothesis (seconds or µs) only if exactly one fits
   the recording duration. Otherwise no laps are derived. Every derived lap is
   `Uncertain`, and laps at the recording edges are `complete = No`.
6. **LDX time precision.** In the owner's AC EVO exports, marker times are
   written with 6 significant digits (e.g. `1.85073e+09` µs). Late in long
   sessions that limits boundary precision to about 10 ms.

## Cross-check status (SPEC-001 F03)

* **Known fixture.** `tests/ld_import.rs::known_fixture_values_are_exact` uses
  hand-computed values for i16, i32, f16 and f32, scaling and decimal places,
  negative and extreme raw values.
* **Independent readers, real data.** `tools/ld-crosscheck` over all 66 LD files
  in the owner's archive: 5,048 channels and 154,161,756 samples are
  **bit-identical** to both i3rs-core 0.4.0 and motec-i2 0.2.0. Names, units
  and rates also match. See `docs/evidence/SPEC-001.md`.
* **Scope of that agreement.** Every channel in the real data is f32 with
  identity conversion (`scale 1, dec 0, mul 1, shift 0`). The real-data check
  therefore confirms layout and raw decoding for this exporter, not the
  ambiguous conversion paths above.
* **Synthetic fixture vs i3rs-core.** 20 of 25 channels are bit-identical. The
  4 scaled i16 channels differ by ≤ 7.2e-15 because i3rs divides in two steps.
  The deliberately unsupported f64 test channel is decoded by i3rs but refused
  here. motec-i2 rejects the whole synthetic file because of that channel.
* **Not done.** No comparison against MoTeC i2 itself (proprietary, Windows).
  That remains open, and no accuracy claim beyond the above is made.
