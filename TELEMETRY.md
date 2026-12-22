# Telemetry contract
Status: proposed canonical model; source mappings unverified until inventory/spike.

Each channel descriptor has stable ID, display name, unit, scalar type, scope, source name, source unit, mapping version, expected cadence (if known), and provenance (measured / derived). Each sample has session ID, source epoch, sequence, monotonic timestamp ns, optional source time, validity and value. Missing, stale, invalid and unsupported are distinct; NaN/Inf rejected or marked invalid; zero is a valid measurement. Asynchronous channels keep native timestamps, not fabricated uniform samples. Store source metadata and conversion version. Derived channels include algorithm version, dependencies, quality flags. Use SI internally, conversion at UI boundary. Define axis and sign conventions and verify from fixtures; unknown sign must not be assumed.

| Canonical channel | Unit | Notes |
|---|---|---|
| vehicle.speed | m/s | nonnegative magnitude |
| input.throttle, input.brake, input.clutch | ratio 0..1 | not brake pressure |
| input.steering | rad | steering wheel angle vs road wheel explicitly separate |
| engine.rpm | rpm | nonnegative |
| gearbox.gear | integer | canonical reverse -1, neutral 0, forward 1+; map source |
| accel.longitudinal, accel.lateral, accel.vertical | m/s² | forward, left, up proposed; verify gravity convention |
| pose.x/y/z | m | source coordinate frame metadata required |
| pose.yaw, yaw_rate | rad, rad/s | sign documented |
| track.distance | m | circuit progress, not odometer; origin/layout explicit |
| lap.elapsed | s | lap boundary source, valid flag tri-state |
| wheel.{fl,fr,rl,rr}.load | N | vertical load |
| wheel.*.slip_angle | rad | source definition required |
| wheel.*.slip_ratio | ratio | source definition required |
| wheel.*.force_long/lat | N | tyre frame metadata |
| wheel.*.travel | m | compression direction explicit |
| wheel.*.pressure | Pa | gauge/absolute metadata |
| wheel.*.temp_inner/middle/outer | °C | surface/core distinction |
| wheel.*.brake_torque | N·m | source convention |
| vehicle.ride_height_front/rear | m | measurement point metadata |
| assist.abs_active, assist.tc_active | bool | distinguish settings from intervention |
| setup.brake_bias | ratio | front fraction only after verification |
| fuel.remaining | L | if available |

Additional source channels preserved in namespaced catalog, even if mapping unknown. Unknown units are not normalized by guessing. Source capability report records available/missing/ambiguous channels and sampling frequencies. Session identity includes simulator/build, car, layout, conditions, setup identifier if known, source file hash; unknown fields remain unknown. Tourist layout is point-to-point timing unless verified otherwise; do not assume start equals finish. Lap detection can use explicit markers, source lap IDs or validated boundaries; uncertain laps labeled, not PB candidates by default.

## Alignment
Use validated monotonic track-progress coordinates; unwrap only for confirmed closed circuits. If only travelled distance exists, label approximation, do not claim precise position alignment. Position projection onto reference polyline must consider heading, continuity, branch ambiguity, pit lane and resets. Interpolate continuous channels only within configured max gap; discrete channels use previous valid sample within TTL. Never extrapolate missing reference segments. Delta = current elapsed minus reference elapsed at same progress (negative faster). Compare only compatible car/layout by default; warn on unknown/different conditions. Multi-rate and missing data test cases required.

## Derived quantities of the reference engine (SPEC-003B candidate)

None of these is a measured channel; each is versioned and stored with its
rule version, and none is presented as a verified position or time.

| Quantity | Rule | Inputs | Notes |
|---|---|---|---|
| distance (odometer) | `odometer-1` | `motec.SPEED` (m/s, native samples) | gap-aware trapezoid; steps > 0.1 s up to 1 s are bridged and flagged as estimates; longer gaps break the run |
| curvature on a 2 m grid | `curvature-1` | `motec.ROTY` / `motec.SPEED` (speed > 5 m/s) | 10 m smoothing; undefined cells where points are > 10 m apart |
| anchors and matched reference progress | `anchors-1`, `align-1` | curvature grids of both recordings | "anchored" = matched curvature features; heuristic scale h = 3 m + 1 % of the distance to the nearer anchor (provisional: 3 m + 3 % since the last anchor) |
| estimated elapsed-time delta | `align-1` | current elapsed time, reference time at matched progress | positive = current slower; time scale h / max(v_ref, 5 m/s); not a confidence interval |
| interval classes | `laps-1` | LDX markers (unit inferred), SPEED, ROTY, FUEL, RPMS, GEAR | `consistent (unverified)` at best; `verified` reserved for independent evidence |
| recording relations | `overlap-1` | SPEED raw bit patterns, all channels for prefixes/identical data | sample-by-sample verified |
| events and segments | `metrics-1` | SPEED, BRAKE, THROTTLE (native samples) | brake on 5 % after >= 0.2 s below 2 %, release below 2 %, throttle 30 % / 98 % after the minimum; no crossing = unavailable |

Role mapping (`roles-1`) names the MoTeC export channels and the source
units it accepts; a channel with another unit is refused, never guessed.

## Native AC EVO channels (SPEC-005A, ADR-0012)

Native channels are produced by the versioned decoder from the fields of
the ABI ledger (`docs/ACEVO-ABI.md`), never from offsets elsewhere. They
are source channels (`acevo.<name>`) with the unit the ledger states and a
canonical mapping where one exists; the mapping is `verified` only when
the field's confidence class allows it. Each sample carries the capture
time of the observation it came from (a monotonic clock, irregular
cadence); there is no game clock. A value outside the ledger's valid
range, NaN or Inf is an `invalid` sample; an observation that is too
short, zero-filled or inconsistent produces no samples; a duplicate
observation, or one whose update counter did not advance, produces none
either. Unknown or unsupported fields produce no channel: missing, never
zero. Canonical gear is the stored index minus one (reverse −1, neutral
0, forward 1+; cross-checked against the MoTeC export). The steering
field is a normalized, car-specific input without a canonical mapping.
`assist.tc_active` / `assist.abs_active` are the game's intervention
indicators (cross-checked); the TC/ABS levels are settings and are not
decoded. `setup.brake_bias` is the front fraction from the electronics
block (one setting observed; unverified). Accelerations are in g without
gravity; the lateral sign equals the MoTeC export's, the road-side
meaning of the sign is not established. Positions, heading, lap times and
track distance are not provided by the native source in this version.

## Vehicle positions and track geometry (SPEC-003B CR-018, ADR-0010)

Positions are a separate source capability with their own provenance and
quality (`synthetic`, `unverified` native, `verified`). Per vehicle: map
x/y in metres of the geometry's coordinate system, optional heading (rad,
convention of the coordinate system), optional normalized progress,
racing position and pit state, sample age, stale (> 1 s) and
discontinuity flags. Missing values are explicit, never zero coordinates.
Positions are taken only from channels named in an explicit per-source
mapping; the only mapping today is the synthetic one (`SIM_POS_X`,
`SIM_POS_Y`, `SIM_HEADING` in synthetic sessions). The current MoTeC
exports contain no world-coordinate or verified track-position channel,
so their positions are unavailable. Travelled distance and curvature
alignment remain estimated progress, never geographic position. Native
AC EVO coordinate semantics (axes, units, heading, vehicle ids) are
unverified until SPEC-005.
