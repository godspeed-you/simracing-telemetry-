# Channel semantics for SPEC-004 preparation (SPEC-003A, Investigation F)

Status: research result, 2026-12-11. Not a product contract. **Every
semantic statement here is inferred from the internal consistency of the
MoTeC exports.** Nothing is confirmed by AC EVO documentation, MoTeC i2 or a
controlled in-game test. The product must keep `mapping_verified: false`
for all of them until such evidence exists.

Reproduce: `research/experiments/f_semantics.py` (27 unique-driving
recordings, moving samples; six consistent-complete laps where stated).
Output: `docs/research/results/f_semantics.json`.

## 1. Summary

| Channel(s) | Export label | Finding | Evidence strength |
|---|---|---|---|
| `G_LAT`, `G_LON` | m/s2 | values are in **g** (standard gravity), not m/s² | strong (two independent relations) |
| `ROTY` | rad/s | yaw rate; **positive = counter-clockwise (left turn)** seen from above | medium (relies on the Nordschleife being driven clockwise) |
| `G_LAT` sign | — | positive = acceleration towards the left | medium (via ROTY sign) |
| `G_LON` sign | — | positive = forward acceleration, negative = braking | strong (Δv) |
| `STEERANGLE` | deg | steering-wheel angle (not road-wheel angle), positive = left, range ±258° | medium |
| `SPEED` | m/s | ground/body speed, not a wheel speed; a magnitude (never negative) | strong for "not a wheel speed"; medium for "body forward velocity" |
| wheel suffixes `LF/RF/LR/RR` | — | L = left, R = right, F = front, R = rear | medium-strong |
| `SUS_TRAVEL_*` | mm | increases with compression | medium (three consistent relations) |
| `WHEEL_SPEED_*` / `WHEEL_ANG_SPEED_*` | m/s, rad/s | WHEEL_SPEED = ω·R; R ≈ 0.337 m front, 0.349 m rear (BMW) | strong for the ratio, R value derived |
| `WHEEL_GROUND_SPEED_*` | m/s | ground speed at the wheel; mean of four ≈ SPEED (−0.04 %) | medium |
| `WHEEL_SR_*` | .. | roughly (ω·R − v_ground)/v_ground, positive = wheel faster than ground | weak-medium (not reproduced exactly) |
| `ABS`, `TC` | .. | binary 0/1 "intervention active" flags, not setting levels | medium |
| `GEAR` | no | −1 appears (3 recordings): reverse (inferred); 0 = neutral (inferred) | weak |

## 2. Accelerations are in g

- Lateral: centripetal acceleration from independent channels is
  `v · ω` (SPEED × ROTY). On the six complete laps (53,093 samples at 20 Hz)
  G_LAT against `v·ω / 9.80665` has slope 0.953 (y on x) and 0.994 (inverse
  regression), correlation 0.979. Over all unique recordings, including
  spins and resets, the correlation drops to 0.80 (slopes 0.74 / 1.15).
- Longitudinal: the speed change over 1 s windows against the integral of
  `G_LON · 9.80665` has slope 0.994 / 1.039, correlation 0.979 (7,880
  windows). Integrating avoids the noise of differentiating SPEED. The
  residual few-percent mismatch is consistent with road gradient (an
  accelerometer sees gravity on slopes; the Nordschleife has large
  elevation changes) and is not separable here.
- |G_LAT| p99.9 = 3.06, which is plausible in g for a GT3 car and impossible
  in m/s².

Consequence: the product must not display G_* as m/s². SPEC-002's G-G widget
labels the axes with the source unit; for these exports that label is wrong
by a factor of 9.81. A verified unit override (or a `unit_caveat`) is needed.

## 3. Signs and orientation

- **Heading.** Integrated ROTY over each of the six complete runs is
  −1.000 to −1.028 turns. The Nordschleife is driven clockwise (public track
  fact), so a negative integrated yaw is clockwise and **positive ROTY is
  counter-clockwise (a left turn)**.
- **G_LAT** correlates positively with v·ROTY, so **positive G_LAT points
  left** (towards the centre of a left turn). Whether the export means the
  acceleration or the felt (inertial) force is decided by this sign: it is
  the acceleration.
- **STEERANGLE** correlates positively with ROTY (r = 0.64 over all moving
  samples, 0.47 with curvature; slip and speed effects reduce the
  correlation), so **positive is steering left**. At low speed (< 25 m/s)
  steering is proportional to curvature with 2,500 to 3,100° per m⁻¹
  (r = 0.90). For a road-wheel angle the factor would be about 57.3 × the
  wheelbase (≈ 150 to 170 for 2.6 to 3.0 m). The observed factor is 15 to 21
  times larger, a typical steering ratio, so the channel is the
  **steering-wheel angle**. Range −258° to +254°.
- **Wheel ordering.** Over a clockwise loop the left wheels are on the
  outside and travel 2π × track width further. Integrated
  `WHEEL_GROUND_SPEED` over three complete laps: left − right = +11.5 to
  +11.7 m (front) and +11.0 to +11.4 m (rear), implying a track width of
  1.78 to 1.86 m front and 1.75 to 1.77 m rear (plausible for a GT3 car).
  This uses only the track direction, not the ROTY sign. Independently, the
  left − right ground-speed difference correlates with ROTY at −0.84 (front)
  and −0.86 (rear): in a left turn the right wheels are faster.
  **L/R/F/R suffixes mean left/right/front/rear.**
- **Suspension travel.** The left − right travel difference correlates with
  G_LAT at −0.89 (outer side travels more), front − rear with G_LON at −0.44
  (front travels more under braking), and mean travel with speed at +0.60
  (aero load). All three agree with **travel increasing in compression**.
  Absolute zero and the bump-stop channels are unverified; `BUMPSTOPDN_*` is
  all zero on LF in 27 and RF in 29 of 42 recordings.

## 4. SPEED

- During front-wheel lock-ups (front `WHEEL_SPEED` below 70 % of SPEED while
  G_LON < −0.5 g, 513 samples) SPEED / mean `WHEEL_GROUND_SPEED` = 1.0015,
  while SPEED / front `WHEEL_SPEED` ≈ 2.0. SPEED is therefore **not derived
  from wheel rotation**.
- SPEED is never negative (minimum 0.0 over the corpus, also while GEAR =
  −1): it is a magnitude.
- During spins SPEED can drop by 6.4 m/s within one 60 Hz sample, which fits
  a velocity component along the car's heading better than the magnitude of
  the velocity vector. **Unverified**; it matters for distance in spins and
  off-track excursions (they are not inside any complete lap).
- Over complete laps SPEED and the mean of the four ground speeds agree to
  0.04 %; mean `WHEEL_SPEED` is 0.16 to 0.21 % higher (slip, rolling radius).

## 5. Wheels and slip

- `WHEEL_SPEED / WHEEL_ANG_SPEED` is constant per wheel: 0.3372 m (LF),
  0.3373 m (RF), 0.3491 m (LR), 0.3492 m (RR) median. So `WHEEL_SPEED` = ω·R
  with a fixed radius per axle (the BMW in this corpus has larger rear
  tyres). Whether R is the loaded or unloaded radius is unknown.
- `WHEEL_SR` against `(WHEEL_SPEED − WHEEL_GROUND_SPEED) / WHEEL_GROUND_SPEED`
  (ground speed > 15 m/s): slopes 0.70 to 0.95 (y on x) and 0.92 to 1.00
  (inverse), correlation 0.87 to 0.97. The sign and order of magnitude match
  "positive = wheel faster than ground (traction slip)", but the definition
  is not reproduced exactly (different reference velocity, filtering or
  rate). **Do not compute slip from other channels and call it WHEEL_SR.**
- Slip angles: no channel. SPEC-004 balance hypotheses that need front/rear
  slip angles cannot be computed from these exports.

## 6. Assists, discrete and environment channels

| Channel | Values | Inference |
|---|---|---|
| `ABS` | 0/1; non-zero in a median 0.7 % of samples; all zero in 10 recordings | intervention active; whenever ABS = 1, BRAKE > 5 % (median fraction 1.0) |
| `TC` | 0/1; non-zero in a median 1 %; all zero in 7 recordings | intervention active |
| ABS/TC **settings** | not present | unknown |
| `GEAR` | 8 distinct integer values including −1 and 0 | −1 reverse, 0 neutral (inferred) |
| `CLUTCH` | integer percent | all zero in 1 recording |
| `LSD_PRELOAD` | constant within 32 of 42 recordings; 4 distinct values over the corpus | a setup value (inferred) |
| `AERO_BALANCE` | varies continuously | dynamic (ride-height dependent), not a setup value |
| `AIR_TEMP` | constant in 33 of 42 recordings | environment |
| `ROAD_TEMP` | constant in all 42 recordings | environment |
| tyre surface temperatures (`L/C/R_SURF_TEMP_*`) | all zero in 33 of 42 recordings | not exported for most sessions; "zero" must be shown as unavailable, not as 0 °C |
| `LAP_BEACON` | all zero in all 42 | unknown (LAP-BOUNDARIES.md) |

## 7. Metadata available for setup and condition warnings

| Item | Available? |
|---|---|
| car | yes (event venue vehicle id; export folder) |
| vehicle weight field | yes, one constant value per car (a static specification; unit not stated) |
| layout | **only from the export folder**; the LD venue field is identical for both layouts |
| setup (springs, wings, pressures set, brake bias, ABS/TC level) | **no**, apart from channels that are constant within a session (`LSD_PRELOAD`) |
| tyre compound | no |
| fuel | `FUEL` channel (litres) |
| weather | no; `AIR_TEMP`, `ROAD_TEMP` channels only |
| driver, session type, comments | empty |
| date and time | yes, in the header (private: personal activity metadata) |

SPEC-003's "warn about differing setup/weather/fuel or unknown conditions"
can therefore only compare fuel load, air/road temperature and a few
constant channels; everything else must be shown as **unknown**.

## 8. What needs native AC EVO data or controlled tests

| Question | Test that would settle it |
|---|---|
| G_* unit and sign | stationary car on flat ground (G ≈ 0), constant-radius left circle at known speed |
| ROTY / STEERANGLE sign | slow left circle, steering held left |
| STEERANGLE = steering-wheel angle, steering ratio | full lock both ways at standstill, compare with the in-game wheel |
| SPEED definition in slides and spins | controlled spin, compare with GPS-like world position (native API) |
| Wheel suffix and tyre zone orientation (L/C/R = inside/outside?) | heat one side with sustained one-direction corners; compare zones |
| Suspension zero and bump stops | static car with known ride height; kerb strike on one wheel |
| WHEEL_SR definition | straight-line launch and lock-up with known wheel and ground speeds |
| ABS/TC as flags vs settings | change the in-game ABS/TC level, record both |
| LAP_BEACON | drive closed-circuit laps; check whether it ever changes |
| Track position | native position or lap-distance channel (SPEC-005) |

No balance classification and no setup recommendation was attempted.
