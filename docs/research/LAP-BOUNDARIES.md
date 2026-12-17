# Lap boundaries and timing (SPEC-003A, Investigation A)

Status: research result, 2026-12-11. Not a product contract.
Inputs: the 42 non-empty MoTeC LD recordings of the owner archive and their
LDX sidecars (`docs/data/MOTEC-INVENTORY.md`). Recordings are named by the
SHA-256 prefix already published in the inventory.
Reproduce: `research/experiments/a_b_corpus.py`. Aggregated output:
`docs/research/results/a_b_corpus.json`.

Evidence labels used below:

| Label | Meaning |
|---|---|
| **measured** | value read from the file, no interpretation |
| **derived** | computed from measured values by a stated rule |
| **inferred** | hypothesis that explains the data; not confirmed by documentation, MoTeC i2 or the game |
| **unverified** | no evidence either way |

No independent timing source exists. MoTeC i2 is not available on think3, the
game's own lap times are not in the files, and the driver's remembered lap
times are not used as ground truth.

## 1. Corpus

| Fact | Value | Label |
|---|---|---|
| LD files / non-empty | 66 / 42 | measured |
| Layout of the non-empty files (export folder) | all `NurburgringTouristenfahrten` | measured |
| Cars (non-empty) | BMW M4 GT3 Evo 38, Ferrari 296 GT3 3, Porsche 992 GT3 R 1 | measured (folder) |
| `NurburgringGp Strecke` files | 5, all header-only (no samples) | measured |
| LD header venue field | one identical value for both layouts | measured (hash compared) |

Consequence: the corpus contains **no closed-circuit data at all**. Every
statement below is about the Touristenfahrten (TF) layout. Closed-circuit
behaviour (start = finish, lap wrap, pit lane) cannot be studied with this
archive and stays untested on real data. The layout identity comes only from
the export folder name, not from the LD header (§7).

## 2. `LAP_BEACON`

`LAP_BEACON` (100 Hz, unit `..`) is **zero in every sample of all 42
recordings** (measured). It carries no information in this corpus. Its
semantics remain unknown (constraint D7). It must not be used for boundaries.

## 3. LDX markers

| Fact | Value | Label |
|---|---|---|
| Sidecars with timed markers | 15 of 42 | measured |
| Markers | 50, all `ClassName=BCN`, `Flags=13`, group `Beacons`, id 99 | measured |
| Time field precision | 6 significant digits, so the quantization step is 0.1 ms to 10 ms depending on magnitude | measured |
| Time unit | microseconds; fit 0.99999695 µs per raw unit over 38 coincidences | inferred, strong |
| Time origin | the recording start (sample 0 of every channel) | inferred, strong |
| SPEED at markers | median 59.0 km/h, min 43.2, max 59.4 (n = 50) | derived |
| Integrated distance from a standstill recording start to the first marker | 100 to 123 m | derived |

**Unit and offset evidence.** Many recordings are truncated exports of longer
ones (Investigation B). A truncated export ends at a time the longer sibling
lists as a marker. Over 38 such pairs the marker time (raw × 1e-6 s) lies
0.67 to 20 ms (median 6.8 ms) after the last sample time of the short file
(n/60 s). That is within one 60 Hz sample plus the marker quantization (0.1,
1 or 10 ms). A linear fit of end time against raw marker value gives
0.99999695e-6 s per unit. Unit µs and zero offset explain all 38 pairs; no
other simple unit does. This is still an inference from internal consistency,
not a documented format fact.

**What a marker is (inferred).** All markers sit at about 59 km/h, which is
the speed limit of a limited zone (the SPEED plateau at 16.395 m/s ≈ 59.0
km/h). A recording that starts at standstill reaches the first marker after
100 to 123 m. The markers are therefore consistent with **one beacon line in
the speed-limited entry/exit zone of the TF layout**, crossed at the start and
end of every run. Only one marker kind exists. There is no second line, so
**Bridge-to-Gantry timing cannot be reconstructed** from these files: the
bridge and gantry points are not marked, and integrated distance is not a
position (Investigation C).

## 4. Recording edges

Exports cut at crossings. 12 truncated files end at a time their longer
sibling marks with a marker. Their last sample is 17 to 37 ms before the
sibling's marker, and the interval classification (§5) is the same with the
edge or the marker in 12 of 12 cases (derived). The edge rule used:

- a recording **start** is a crossing if SPEED[0] > 10 m/s and |SPEED[0] − 16.395| < 1.5 m/s;
- a recording **end** is a crossing if |SPEED[end] − 16.395| < 1.5 m/s and no marker is within 0.5 s.

Edge crossings are **inferred** boundaries with a known early bias (17 to 37
ms here) and a resolution of one SPEED sample (16.7 ms). They are labelled as
such and never upgraded to markers.

## 5. Intervals and their classification

Boundaries (markers and edge crossings) split each recording into intervals.
Each interval is classified by the following rules, in order. The rules use
structure, not duration: a plausible duration is never sufficient.

1. **partial**: one boundary is a recording edge without crossing evidence
   (spawn, abandoned run, cut export).
2. **respawn-interrupted**: a respawn/reset lies inside. Signature (derived):
   FUEL jumps up by more than 0.3 L between two 20 Hz samples, RPM drops to 0
   within ±1 s; 25 of 26 unique resets show RPM = 0, 19 of 26 a standstill
   before. A driver cannot refuel within 50 ms, so this is a reset of the car
   (inferred). Fuel after reset varies (30.0 to 39.75 L), so it is not a fixed
   value.
3. **inconsistent**: both boundaries are crossings and there is no reset, but
   the heading change is not one full turn (|turns| outside 1 ± 0.05; heading
   = integrated ROTY) or the integrated distance is outside ±0.5 % of the
   median of all closed candidates.
4. **consistent-complete**: two crossing boundaries, no reset, heading change
   of one full turn, distance within ±0.5 % of the median. It carries the
   reasons "no independent timing source" and, where applicable, "boundary
   inferred from a recording edge".
5. **verified**: would need independent timing (MoTeC i2 or game timing) or a
   verified position channel. **No interval reaches this level.**

Results over the 45 intervals of the 27 unique-driving recordings (duplicates
removed by Investigation B):

| Class | Count | Notes |
|---|---|---|
| verified | 0 | no independent source |
| consistent-complete | 6 | all BMW; boundaries ldx→ldx 3, ldx→file-end 2, file-start→file-end 1 |
| inconsistent | 3 | 2.6 to 3.0 km between crossings, heading −0.02 to −0.20 turns, 2 stops each: short runs from the line and back, not laps |
| respawn-interrupted | 21 | durations 50 to 652 s, distances 1.4 to 20.8 km |
| partial | 15 | spawn → first crossing, last crossing → end, or no crossing |

The six consistent-complete laps:

| Recording | Boundaries | Boundary resolution | Duration | Distance (trapezoid) | Heading | Dead-reckoning closure |
|---|---|---|---|---|---|---|
| 1a37c102… | ldx → file-end | 0.1 ms / 16.7 ms | 436.74 s | 20,698.5 m | −1.019 turns | 144 m |
| 6690a7b5… | ldx → ldx | 1 ms / 1 ms | 442.84 s | 20,710.7 m | −1.000 | 128 m |
| 6e572d0a… | ldx → ldx | 0.1 ms / 1 ms | 440.80 s | 20,693.7 m | −1.011 | 208 m |
| 8f5e94f2… | ldx → ldx | 10 ms / 10 ms | 453.31 s | 20,707.3 m | −1.028 | 130 m |
| 8f5e94f2… | ldx → file-end | 10 ms / 16.7 ms | 442.60 s | 20,717.5 m | −1.012 | 132 m |
| 9042784e… | file-start → file-end | 16.7 ms / 16.7 ms | 438.23 s | 20,704.3 m | −1.009 | 142 m |

Median distance 20,710.4 m; spread 0.115 % (23.8 m). Heading −1 turn means
one clockwise loop if positive ROTY is counter-clockwise (Investigation F).
Dead-reckoning closure (integrate SPEED along the ROTY heading, distance
between start and end point) is 128 to 208 m, i.e. 0.6 to 1.0 % of the lap.
It shows that heading and speed are consistent with a closed loop. It is not
a position accuracy.

**Duration traps (why duration is not used).** Two respawn-interrupted
intervals have 506.7 s / 20,780 m and 530.0 s / 20,797 m. Their distance is
within +0.4 % of the median and the duration looks like a slow lap. Without
the reset rule they would pass a distance-only test. The earlier inventory
(`MOTEC-INVENTORY.md`) counted 65 BMW marker intervals as "laps (all
uncertain)". After deduplication and classification, 6 remain as
consistent-complete.

## 6. Touristenfahrten versus closed circuits

| Question | Answer from this corpus |
|---|---|
| Is a TF run start = finish? | The six complete runs start and end at the same beacon line (one marker kind, heading closes to one turn, distances agree within 0.115 %). So for this layout a crossing-to-crossing run is a closed loop. **inferred** |
| Is the beacon line the game's official timing line? | **unverified** |
| Bridge-to-Gantry timing | **not available**: no bridge or gantry marker; distance is not position |
| Start/finish boundaries reliable? | Marker times: quantization 0.1 to 10 ms, unit/offset inferred. Edge crossings: bias 17 to 37 ms early, 16.7 ms resolution. **Consistent, not validated** |
| Complete timed runs reliable? | 6 consistent-complete runs. Their durations are internally consistent but **no lap time is verified** |
| Out-laps / in-laps | spawn → first crossing (≈100 to 123 m, partial); last crossing → end (partial). Pit lane: no pit-lane signal exists; on TF the limited zone plays that role (inferred) |
| Closed circuits | **no data** (all GP-Strecke files are empty). Closed-circuit lap wrap, pit lane and timing remain untested on real data |

## 7. Track and vehicle identity

| Field | Populated | Distinguishes |
|---|---|---|
| LD header `venue`, event name, event venue name | yes, 66/66 | **nothing**: one identical value for TF and GP-Strecke |
| Event venue `vehicle` id and weight | yes, 66/66 | the car (one value per car) |
| Header `driver`, `vehicle_id`, short comment, event session/comment | empty in all 66 | — |
| Export folder names (layout, car) | yes | layout and car, but they are file-system context, not file content |

So **layout identity cannot be taken from the LD file alone**. SPEC-003B
needs an explicit layout identity with provenance (import folder, owner
choice, or later a native source), and a reference must not be offered across
layouts whose identity is only "same venue string".

## 8. Lap-boundary confidence classification (proposal for SPEC-003B)

| Level | Requirements | Allowed use |
|---|---|---|
| `verified` | independent timing or verified position at both ends | PB candidate, reference, lap time |
| `consistent` | both ends crossings (marker or edge rule), no reset, heading closure, distance agreement; provenance of each end recorded | reference (labelled), comparison, lap time labelled "unverified" |
| `inconsistent` | both ends crossings but geometry or distance fails | no reference; shown as interval |
| `interrupted` | reset inside | no reference, no lap time; shown with the reset |
| `partial` | at least one end not a crossing | segment comparison only (Investigation D, partial mapping) |

PB: none of the 45 intervals is a PB candidate under SPEC-003 ("PB only from
confidently valid complete laps") until an independent check exists.

## 9. What remains unverified without MoTeC i2 or independent timing

- The marker time unit (µs) and zero offset. Strong internal evidence only.
- That the beacon line is the game's timing line, and its physical position.
- Any lap time. Boundary quantization (≤ 10 ms marker, 16.7 ms edge) is far
  below lap-to-lap differences, but systematic offsets cannot be excluded.
- Whether `LAP_BEACON` is ever non-zero (for other cars, layouts or game
  versions).
- Closed-circuit behaviour: no real data.
- The reset signature on other cars and game versions (3 cars in this corpus,
  26 resets).
