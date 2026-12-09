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
