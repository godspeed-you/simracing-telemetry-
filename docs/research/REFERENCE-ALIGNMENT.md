# Distance, reference alignment and comparison metrics (SPEC-003A, Investigations C, D, E)

Status: research result, 2026-12-11. Not a product contract. All algorithms
here are research code (`research/simref/`) and are **not** part of the
product.

Reproduce: `python3 research/experiments/run_all.py` (needs the private dump
for real-data parts; `--synthetic-only` otherwise). Results:
`docs/research/results/{c_distance,d_align_synth,d_align_real,e_metrics,g_performance}.json`,
figures in `docs/research/figures/` (synthetic only).

## 0. The fundamental limitation

The recordings contain **no position channel** (no GPS, lap distance or track
progress; constraint D5). Every "position" below is reconstructed from SPEED
and ROTY. On real data nothing can be validated against true position. Real
results are therefore **consistency** measurements. Accuracy numbers come only
from the synthetic model, whose ground truth is exact by construction and
whose realism is limited (§1).

Terms: *travelled distance* = integral of SPEED over time along the driven
path (an odometer). *Centreline progress* = position along the track. They
differ by the driving line, by SPEED errors and by any off-track or reverse
motion.

## 1. Synthetic test bench

`research/simref/synth.py`: tracks from straights, clothoids and arcs
(closed tracks close exactly). Two tracks: `closed-6.7km` (12 corners) and
`closed-22.4km` (40 corners, a Nordschleife-like length). A quasi-steady speed
profile (lateral, braking and traction limits), a lateral driving-line
offset, first-order pedal dynamics and sensor models (SPEED scale error, slip
bias proportional to longitudinal acceleration, white noise, yaw noise and
bias). Truth is a 1 kHz grid of centreline progress, path length, speed and
pedals; channels are sampled at native rates (SPEED/pedals/steer 60 Hz,
ROTY/G 20 Hz) with a configurable phase. Driver perturbations are per
corner: brake earlier (m), later and harder braking (decel scale), lower
corner speed, later throttle (m).

Limits of the model: flat, no elevation, no kerbs or bumps, no tyre slip
angles, no traffic, no off-track, curvature exactly known. Real ROTY is
noisier and real lines differ more at corner entry and exit. This is why the
DTW result differs between synthetic and real data (§4.4).

## 2. Investigation C: distance reconstruction

### 2.1 Integration rule and rate (synthetic, noise-free, 22.4 km, 4 phases)

| Rate | rect_left worst lap error | trapezoid | Simpson |
|---|---|---|---|
| 20 Hz | 0.26 m | 0.023 m | 0.020 m |
| 60 Hz | 0.082 m | 0.003 m | 0.008 m |
| 100 Hz | 0.048 m | <0.001 m | 0.001 m |
| 200 Hz | 0.024 m | <0.001 m | <0.001 m |

Figure `figures/c-integration-rate.png`. The integration rule and rate are
irrelevant at 60 Hz (millimetres over 22 km). Real data agrees: on the six
complete laps, rect_left, trapezoid and Simpson differ by at most 0.012 m and
trapezoid at 20 Hz (every third sample) by at most 0.63 m from 60 Hz.
**Recommendation: trapezoid on native SPEED samples.**

### 2.2 Error sources (synthetic, 22.4 km lap)

| Source | Lap error | Comment |
|---|---|---|
| white noise 0.05 m/s | 0.12 m | random walk, negligible |
| white noise 0.2 m/s | 0.48 m | negligible |
| SPEED scale +0.5 % | 112 m | **dominant**: grows linearly with distance |
| slip bias 0.02 s × a_long | −0.2 m (max 0.7 m inside the lap) | cancels over a lap |
| driving line ±1.5 / 3 / 6 m amplitude | path +0.3 / +4.7 / +26 m (+0.001 / +0.02 / +0.12 %) | travelled ≠ centreline |
| 1 s gap, not bridged | −58 to −61 m | the whole gap is lost |
| 1 s gap, bridged linearly | 0.04 to 0.05 m | |
| 3 s gap, bridged, on a straight / in a braking zone | −17 m / +16 m | linear bridging fails under acceleration |
| reverse 10 m (SPEED is a magnitude) | +20 m | twice the reverse distance |
| standstill noise 0.1 m/s clipped at 0 | +0.43 m per 10 s | creep |

Gap-aware integration (`distance.gap_aware`) excludes or bridges gaps but
always reports the excluded span and an estimate of the unknown distance.
A naive trapezoid bridges silently.

### 2.3 Real data: consistency, not accuracy

| Check | Result | What it constrains |
|---|---|---|
| Lap distance of the 6 complete laps | 20,693.6 to 20,717.4 m, spread 0.115 % | line differences + SPEED consistency between laps; cannot separate them |
| SPEED vs mean of the four `WHEEL_GROUND_SPEED_*` (3 laps with these channels) | ratio 0.9996 to 0.9997 | SPEED and wheel ground speeds agree to 0.04 %; not independent of the game's own vehicle model |
| SPEED vs mean `WHEEL_SPEED_*` (ω·R) | ratio 1.0016 to 1.0021 | wheel speeds include slip and rolling radius |
| Δv over 2 s vs ∫G_LON·g dt | slope 9.64 to 9.93 per g, r = 0.983 to 0.998 | SPEED and G_LON agree within about 1 to 2 %; elevation (gravity component) is not modelled, so this bounds the SPEED scale only to about ±2 % |
| Standstill creep (SPEED < 0.5 m/s), all 42 recordings | 29.4 m over 2,687 s stopped | negligible per lap; SPEED is never negative (min 0.0) |
| Reverse gear (GEAR = −1) | 3 recordings, 17.8 s, 28.9 m, up to 7.2 m/s | counted as forward distance; none inside a complete lap |

Absolute SPEED scale cannot be validated: no independent distance or position
exists. The lap-to-lap consistency (0.115 %) is what alignment relies on.

## 3. Investigation D: alignment methods

Every method maps each current sample to a reference odometer value `u`; the
matched reference time is `τ = t_ref(u)` and `delta = t_cur − τ` (negative =
current faster). Nothing is extrapolated: outside the supported span `u` is
undefined. Code: `research/simref/align.py`.

| Method | Idea | Needs |
|---|---|---|
| `time` | same elapsed time = same place | start boundary; baseline only, delta ≡ 0 by construction |
| `distance` | same travelled distance from the start boundary | start boundary |
| `normalized` | distance scaled so both laps end together | both boundaries **validated** (refuses otherwise) |
| `anchored` | piecewise-linear distance map through matched curvature features (κ = ROTY/SPEED on a 2 m grid; local maxima of \|κ\| > 1/500 m⁻¹, same sign, refined by cross-correlation ±40 m in a ±150 m window, correlation ≥ 0.9, spacing to the previous anchor consistent within max(15 m, 2 %)) | start boundary; end boundary optional |
| `dtw_curv` | banded DTW on curvature (experimental) | both boundaries validated |
| `dtw_speed` | banded DTW on SPEED (**anti-pattern**: aligns the driving itself) | both boundaries validated |
| `deadreckon` | integrate x/y from SPEED and ROTY for both laps, project onto the reference path | start boundary, same start pose |

Signal separation: the anchored method uses only geometry (yaw rate and
speed → curvature). Pedals, steering, G and event metrics are **not** used for
alignment and remain available for evaluation. `dtw_speed` deliberately
violates this to demonstrate the failure.

### 3.1 Synthetic accuracy (position error of the matched reference point)

RMS / max (m). Scenarios: S01 identical; S02 time offset and sampling phase;
S03 driver perturbations (corner 3 brake 25 m earlier, corner 5 brake later
and 40 % harder, corner 7 10 % less lateral grip, corner 9 throttle 30 m
later); S04/S08 different lines (3 m / 6 m amplitude); S05 SPEED scale +0.5 %;
S06 slip bias; S07 combined (S03 + lines + scale +0.3 % + slip + noise + yaw
bias + offset); S09 3 s gap in all channels, not bridged / S09b bridged; S13
drift (scale +1.5 % + line); S10 end boundary 60 m early but declared valid;
S11 the same, declared invalid; S12 recording ends at 60 % of the lap.

22.4 km track:

| Scenario | time | distance | normalized | anchored | dtw_curv | dtw_speed | deadreckon |
|---|---|---|---|---|---|---|---|
| S01 identical | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 1.5 | 0.0 / 1.5 | 0.0 / 0.8 |
| S02 time offset | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 1.5 | 0.0 / 1.5 | 3.0 / 5.6 |
| S03 driver perturbations | 51.2 / 73.5 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 1.5 | 4.6 / 28.0 | 3.0 / 7.1 |
| S04 line 3 m | 3.8 / 6.9 | 1.8 / 4.6 | 1.7 / 4.2 | 0.6 / 1.3 | 0.6 / 1.8 | 0.7 / 2.5 | 2.8 / 7.4 |
| S05 scale +0.5 % | 0.0 / 0.0 | 64.8 / 112 | 0.0 / 0.0 | 0.6 / 1.0 | 6.4 / 24.9 | 6.3 / 25.4 | 11.5 / 23.0 |
| S06 slip | 0.0 / 0.0 | 0.4 / 0.7 | 0.5 / 0.9 | 0.4 / 0.7 | 0.4 / 1.5 | 0.4 / 1.5 | 0.3 / 1.2 |
| S07 combined | 53.6 / 79.3 | 40.6 / 72.0 | 1.5 / 4.1 | **0.5 / 1.7** | 2.6 / 11.0 | 5.0 / 25.8 | 49.1 / 119 |
| S08 line 6 m | 7.6 / 13.8 | 3.6 / 9.2 | 3.4 / 8.4 | 0.7 / 2.7 | 0.7 / 3.9 | 2.3 / 7.1 | 12.3 / 24.9 |
| S09 gap, not bridged | 51.2 / 73.5 | 117 / 158 | 45.0 / 91.4 | 48.3 / 158 | 2.9 / 157 | 4.8 / 94.2 | 690 / 2157 |
| S09b gap, bridged | 51.2 / 73.5 | 1.0 / 1.4 | 0.4 / 0.8 | 0.5 / 0.6 | 1.9 / 109 | 4.6 / 28.0 | 690 / 2157 |
| S13 drift | 53.6 / 79.3 | 194 / 336 | 1.7 / 4.2 | 0.6 / 1.4 | 18.7 / 73.2 | 23.3 / 83.9 | 35.3 / 69.9 |
| S10 end 60 m early, declared valid | 51.3 / 73.5 | 0.0 / 0.0 | 34.8 / 60.0 | 5.1 / 60.0 | 9.2 / 60.0 | 4.6 / 29.3 | 3.0 / 7.1 |
| S11 end 60 m early, declared invalid | 51.3 / 73.5 | 0.0 / 0.0 | refused | 0.0 / 0.0 | refused | refused | 3.0 / 7.1 |
| S12 partial (60 %) | 48.2 / 73.5 | 0.0 / 0.0 | refused | 0.0 / 0.0 | refused | refused | 0.9 / 2.6 |

The 6.7 km track gives the same ranking (`results/d_align_synth.json`).
Figure `figures/d-alignment-error-S07.png` shows error and delta along the
lap for S07.

Failure modes found:
- `time`: wrong whenever the laps differ, by construction.
- `distance`: drifts linearly with any SPEED scale difference (65 m at
  +0.5 % over 22 km); exact only if both laps have identical scale and line.
- `normalized`: removes a global scale error, keeps local line differences
  (≈ 2 to 4 m); wrong by up to the boundary error if an end boundary is
  wrong and declared valid (S10: 60 m).
- `anchored`: best or equal-best in every scenario with valid inputs. An
  undetected end-boundary error only affects the last segment (S10). An
  unbridged gap breaks it like every distance method (S09).
- `dtw_curv`: good on clean synthetic data, degrades with scale drift (S13
  max 73 m), and fails on real data (§4.4).
- `dtw_speed`: erases driving differences (§3.2).
- `deadreckon`: yaw bias integrates into heading error (S07: 119 m) and a
  gap in ROTY is unrecoverable (S09: 2.2 km). On real data it loses track
  (§4).

### 3.2 Are deliberate driving differences preserved? (A04)

Event position differences are measured on the reference odometer: the
current event's sample is mapped through the method, and the result is
compared with the reference event position. Max |measured − true| (m) over
corners 3/5/7/9 and all events with a true difference above 5 m:

| Track, scenario | time | distance | normalized | anchored | dtw_curv | dtw_speed | deadreckon |
|---|---|---|---|---|---|---|---|
| 6.7 km, S03 | 28.4 | 0.0 | 0.0 | **0.0** | 0.0 | 24.0 | 0.2 |
| 6.7 km, S07 | 14.2 | 16.2 | 2.6 | **1.8** | 1.6 | 21.3 | 9.1 |
| 6.7 km, S13 | 14.1 | 84.7 | 2.4 | **1.9** | 1.5 | 26.7 | 12.4 |
| 22.4 km, S03 | 22.0 | 0.0 | 0.0 | **0.0** | 0.0 | 28.0 | 0.8 |
| 22.4 km, S07 | 21.5 | 14.0 | 0.7 | **0.5** | 0.3 | 25.8 | 10.0 |
| 22.4 km, S13 | 21.4 | 64.2 | 0.6 | **0.7** | 1.3 | 24.1 | 42.3 |

True differences: brake onset −21 to −22 m (corner 3), +21 to +31 m (corner
5), throttle +30 m (corner 9). Figure `figures/d-event-preservation.png`.
**Anchored alignment preserves braking and throttle differences within 2 m.**
`dtw_speed` absorbs them (errors 21 to 28 m, i.e. the 25 to 30 m differences
nearly vanish) because it matches the speed trace, which is the driving
being measured. This is tested in
`test_anchored_preserves_braking_difference_dtw_speed_erases_it`.

Why anchoring does not erase differences: anchors are curvature features
(where the road bends), found from yaw rate and speed. Braking and throttle
change speed but not where the road bends. Speed changes do shift the
curvature estimate slightly (κ = ROTY/SPEED with a 20 Hz/60 Hz pair), which
is included in the errors above. A corner where the driver takes a very
different line moves its curvature peak; the spacing check limits this to
15 m or 2 % per anchor.

### 3.3 Parameter sensitivity (synthetic S07)

| Parameter | Range | Effect |
|---|---|---|
| anchor threshold k_min | 1/300 to 1/1000 m⁻¹ | none (all synthetic corners exceed it) |
| curvature smoothing | 0 / 10 / 30 m | RMS 0.51 / 0.53 / 0.53 m |
| correlation threshold, search tolerance | 0.7 to 0.95, 100 to 500 m | none with the current anchor locator |
| anchor locator | plateau centre (≥ 98 % of peak) vs \|κ\|-weighted centroid (≥ 50 %) | plateau centre + correlation 0.8 accepted an 80 m mis-association on the 6.7 km track (RMS 19.2 m, max 79.6 m); the centroid, or the spacing check, removes it |
| DTW band | 50 to 600 m | with penalty 0: RMS 21 to 136 m (fails); penalty ≥ 0.01: 2.6 m |
| DTW step penalty | 0 / 0.01 / 0.1 | see above; on real data larger penalties only pull DTW towards `normalized` (§4.4) |

The mis-association found during this study is kept in the sensitivity
record (`results/d_align_synth.json`, `anchor_centre: plateau`). It is the
main risk of anchoring: two similar corners within the search window. The
spacing check is the guard; it is cheap and needs no tuning beyond the
2 %/15 m tolerance derived from §2.

### 3.4 Partial recordings, invalid boundaries, resets, reverse motion

- Partial current lap (S12): `anchored` and `distance` work up to the last
  sample; `normalized` and DTW refuse (they need both ends).
- Invalid end boundary (S10/S11): declared valid, every end-normalising
  method is wrong near the end; declared invalid, `anchored` falls back to
  unit slope after the last anchor and stays correct.
- Resets: an interval with a reset is not a lap (Investigation A) and is not
  aligned as one. Segments before and after a reset can be compared as
  partial runs only.
- Reverse motion: SPEED is a magnitude, so reversing adds distance. Detect
  with GEAR = −1 (inferred meaning) and mark the span as unknown; do not
  align across it.
- Pit lane: no pit signal exists; on Touristenfahrten the limited zone is
  outside the crossing-to-crossing interval.

## 4. Real data: alignment consistency (6 laps, 15 pairs, 20 triples)

No ground truth. `results/d_align_real.json`.

| Check | Result |
|---|---|
| Matched anchors per pair | 63 to 77 (median 71); minimum shape correlation ≥ 0.90 |
| Anchor spacing | median 195 m; largest gap 1.5 to 2.4 km (long straights) |
| Leave-one-anchor-out (remove an interior anchor, predict it from its neighbours) | RMS 2.4 to 4.0 m, p95 4.8 to 8.4 m, max 6.9 to 14.0 m |
| Cycle consistency, anchored (A←B←C vs A←C) | RMS median 3.7 m (max 5.0 m), max 21 m |
| `normalized` vs anchored | RMS median 4.1 m (max 5.2 m), max 19 m; residual at the anchors 4.6 m RMS |
| `distance` vs anchored | RMS median 6.8 m (max 15.4 m), max 28 m |
| `dtw_curv` vs anchored | RMS median 20 m (max 34 m), max 275 m; residual at anchors 15 m; cycle RMS 22 m |
| `dtw_speed` vs anchored | RMS median 34 m (max 53 m), max 307 m |
| `deadreckon` | loses track: disagreement 2.4 km RMS median, up to 13 km |

Interpretation:
- The anchors are dense (one per ≈ 200 m) and self-consistent to a few
  metres. LOAO is a pessimistic estimate of the interpolation error between
  anchors because removing one doubles the spacing.
- On real laps, the simple `normalized` method is already within about
  4 to 5 m RMS of the anchored map. Anchoring adds local correction where
  lines differ.
- Cycle consistency is meaningless for `distance` and `normalized` (linear
  maps compose exactly) and only informative for the non-linear methods.
- Steering correlation on the aligned grid (auxiliary check; steering is not
  used by any method but depends on the same geometry): anchored 0.937,
  normalized 0.932, distance 0.925, dtw_curv 0.946. DTW scores highest
  because it warps onto curvature shape, which steering follows; this is
  over-fitting, not accuracy (its anchor residual is 15 m).

### 4.4 DTW on real data

DTW on curvature with the synthetic default (band 300 m, penalty 0.01) is
13 to 30 m RMS away from the matched anchors on real laps. Larger penalties
improve this only by pulling the path towards the diagonal, i.e. towards
`normalized` (penalty 1.0: 3.8 to 6.1 m). DTW therefore adds no accuracy over
`normalized`, costs 0.4 to 0.5 s per pair (Python), needs both boundaries and
is parameter-sensitive. **Not recommended.**

## 5. Investigation E: comparison metrics

### 5.1 Definitions (research implementation `research/simref/metrics.py`)

All detectors run on native samples of one channel. The only interpolation
is linear between the two samples that bracket a threshold.

| Metric | Definition | Thresholds |
|---|---|---|
| corner segment | from the midpoint between the previous and this anchor to the midpoint to the next | anchors from §3 |
| minimum speed | SPEED minimum in the segment, parabolic refinement through 3 samples; **undefined if the minimum is at a segment edge** (monotonic segment) | — |
| brake onset | last rising crossing of BRAKE through 5 % before the minimum, armed only after BRAKE < 2 % for ≥ 0.2 s | 5 % on, 2 % off, 0.2 s |
| brake release | first falling crossing below 2 % after onset, at least 0.15 s after it | 2 % |
| throttle reapplication | first rising crossing of THROTTLE through 30 % after the minimum | 30 % |
| full throttle | first rising crossing through 98 % after the minimum | 98 % |
| delta at matched progress | `t_cur − t_ref(u)` | from §3 |
| speed delta | `v_cur − v_ref(u)` on the reference odometer | — |
| segment time | time between two matched anchors in each lap | — |

### 5.2 Sample rate (synthetic, 22.4 km, 40 corners × 4 phases)

p95 |event position error| (m), pedal noise 0 / 0.5 %:

| Event | 20 Hz | 60 Hz | 100 Hz | 200 Hz |
|---|---|---|---|---|
| brake onset | 1.9 / 1.9 | 0.41 / 0.42 | 0.20 / 0.21 | 0.11 / 0.12 |
| brake release | 0.28 / 0.92 | 0.03 / 0.73 | 0.04 / 0.65 | 0.05 / 0.78 |
| throttle reapplication | 1.25 / 1.26 | 0.25 / 0.26 | 0.11 / 0.11 | 0.04 / 0.05 |
| full throttle | 0.29 / 0.99 | 0.03 / 0.67 | 0.03 / 0.68 | 0.04 / 0.69 |
| min-speed position | 3.4 | 1.1 | 0.65 | 0.33 |
| min-speed value (max error) | 0.14 m/s | 0.04 m/s | 0.02 m/s | 0.01 m/s |

Figure `figures/e-event-error-rate.png`. At the native 60 Hz the detection
error (≤ 1.1 m) is below the real-data alignment uncertainty (≈ 3 to 5 m), so
**alignment, not sampling, limits spatial metrics**. 20 Hz would make brake
onset and minimum-speed position the limiting factor. The min-speed
*position* is intrinsically uncertain (flat minimum); its *value* is robust.

Real data, 60 Hz versus every third sample (20 Hz), 6 laps: median |Δ| 0.04
to 0.25 m, p95 0.6 to 1.2 m for pedal events and min-speed position;
min-speed value p95 0.007 m/s.

### 5.3 Thresholds and hysteresis

- Threshold choice shifts event positions consistently in both laps: brake
  onset differences change by ≤ 0.22 m between 2 % and 20 %, throttle
  differences by ≤ 0.1 m between 30 % and 98 % (synthetic; at 10 % the synthetic maintenance throttle of 25 % gives no rising crossing). Absolute
  positions move by up to 6 m. **Report differences, label absolute
  positions with the threshold.**
- Real pedals are integer percent (step 1.0, 0 to 100), BRAKE exactly 0 in
  ≈ 70 % of samples: there is no pedal noise to suppress in this corpus.
- Synthetic noise stress test (spurious brake onsets over a lap with 40 true
  onsets): at 2 % noise, no hysteresis 186, release 2 % 174, release 2 % +
  0.2 s 110, onset 10 % + release 2 % + 0.2 s 40. With noise of the order of
  the onset threshold, the time-based arming becomes rate-dependent (more
  samples → fewer 0.2 s quiet periods). Onset thresholds must stay well
  above the noise floor; for this corpus 5 % is sufficient.
- Real throttle rarely rises through 30 % after a minimum (17 of 281 corner
  segments): drivers hold partial throttle through the minimum. Full-throttle
  onset (188 segments) is the more useful exit metric here.

### 5.4 Temporal versus spatial metrics

| Metric | Kind | Needs alignment? | Usable when position is uncertain? |
|---|---|---|---|
| lap/run time between validated crossings | temporal | no | yes (labelled unverified, Investigation A) |
| segment time between matched anchors | temporal | anchors only | yes, with anchor provenance |
| brake duration, brake-to-minimum time, throttle ramp time | temporal (within one corner) | no (segment from anchors) | yes |
| minimum speed value, max deceleration, max lateral g | value | no (segment) | yes |
| delta at matched progress | spatial | yes | only with an alignment confidence; a position uncertainty of 3 to 5 m is a delta uncertainty of about 0.1 s at 40 m/s and 0.3 s at 15 m/s |
| speed delta at matched progress | spatial | yes | with confidence; large errors in braking zones (steep speed gradient: 1 m error × 10 m/s² / v) |
| brake onset / throttle position relative to reference | spatial | yes | differences above ≈ 5 m (2 × alignment RMS) are meaningful; below that, report "within uncertainty" |
| steering, lateral/longitudinal acceleration traces vs reference | spatial | yes | as speed delta |
| lap consistency (spread of segment times across laps) | temporal | anchors only | yes |

Metrics that stay useful without reliable position: everything temporal or
per-segment. Spatial overlays need an alignment confidence and must state
the uncertainty.

## 6. Recommendation (input for SPEC-003B)

1. **Distance**: trapezoid on native SPEED, gap-aware with explicit unknown
   spans; reverse (GEAR = −1) and resets mark spans unknown. Label: derived,
   approximate odometer, not position.
2. **Alignment**: anchored curvature alignment, with `normalized` as the
   fallback where anchors are missing and both ends are validated, and
   `distance` with unit slope where only the start is validated. Per sample
   provenance: method, nearest anchors, local uncertainty (from LOAO-type
   statistics, e.g. "±5 m" near anchors, growing with distance to the next
   anchor). No DTW, no dead reckoning, no speed-based alignment.
3. **Refuse** rather than guess: no comparison across an unbridged gap > 1 s,
   across resets, or for intervals that are not at least `consistent` (or
   explicitly partial).
4. **Metrics**: event detection on native samples as in §5.1; show temporal
   and per-segment metrics always; spatial differences with uncertainty.
5. Keep everything versioned (`align-1`, `metrics-1`) so stored results can be
   invalidated.

What this study did **not** establish: absolute position accuracy on real
data, behaviour on closed circuits, other cars' signal quality (only 1
Porsche and 3 Ferrari recordings, none complete), and performance of a native
implementation (Python measurements only, §7).

## 7. Cost (A06, think3: Intel i7-6600U, 4 logical CPUs, 19.4 GiB, Python 3.12, numpy 2.4.6)

`results/g_performance.json`, one real 20.7 km lap pair (synthetic 22.4 km
in brackets):

| Step | Time |
|---|---|
| cut lap + integrate distance | 1.6 ms (1.5) |
| curvature grid (2 m) | 0.7 ms (0.7) |
| find anchors | 3.6 ms (2.7) |
| match anchors (both laps) | 75 ms (32) |
| anchored map given anchors | 0.19 ms (0.15) |
| normalized map | 0.03 ms |
| DTW curvature | 479 ms (441) |
| live lookup per current sample (Python scalar loop: interpolate anchor map, then reference time) | 6.6 µs (6.2) |

Memory: building one reference (native channels of the lap, distance,
curvature grid, anchors) peaks at 3.9 MiB in Python; the stored arrays are
1.6 MiB as float64, ≈ 0.8 MiB as float32. At 60 Hz the live lookup budget is
16.7 ms per sample, so the Python lookup already uses < 0.05 % of it.
The full experiment suite runs in 191 s; the largest process (semantics, all
200 Hz channels of 27 recordings in memory) peaks at 1.5 GiB RSS.
