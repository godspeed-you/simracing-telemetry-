# SPEC-004 — Dynamics & Coaching (v0.0.4)
Status: planned, not authorized; depends on SPEC-003. Rescheduled 2026-12-22 behind native validation (SPEC-005A/B/C); it is no longer the v0.0.4 milestone and will be split into SPEC-004A (driver analysis and coaching) and SPEC-004B (vehicle dynamics, balance and setup recommendations). Content unchanged. Observational indicators only until native/A-B validation.

Research constraints from SPEC-003A are normative for the next revision of this specification: `docs/design/SPEC-004-RESEARCH-ADDENDUM.md` (not an authorization to implement SPEC-004).

Compute capability-aware G-G scatter, corner segmentation, braking/trail braking, throttle timing, speed loss, repeatability, load transfer, tyre pressure/temperature and suspension trends where available. Segment entry/mid/exit using documented steering/curvature and pedal thresholds, confidence flags and configurable smoothing. Avoid classifying straight lines, low-speed manoeuvres, spins and invalid frames as normal cornering. Balance hypotheses may use yaw response to steering/speed, front/rear slip angles with verified conventions, lateral acceleration and wheel loads; no universal slip-angle difference threshold or fabricated percent understeer. Distinguish tyre saturation from driver inputs, banking, bumps and assists; single channel insufficient for causal diagnosis. ABS/TC settings and active interventions separate; unknown remains unknown.

Coaching findings include source laps, segment, measured difference, repetition count, uncertainty, confounders and proposed next test. Setup guidance only as labeled hypothesis and one variable at a time; don't recommend exact absolute settings without known setup/range. No automatic changes. Defer validated setup recommendations until controlled A/B evidence. No visual overload during driving; analysis after lap or stopped.

## Gates
- D01: analytic synthetic cases for acceleration, corner phases, braking onset, units and signs; missing input disables associated metric.
- D02: robust to noisy, sparse, invalid and banked/bumpy segments; confidence/limitations visible.
- D03: each real-data finding traceable to sample/lap and algorithm version; reproducible with same input.
- D04: compare at least two real laps if available, identify repeatability without claiming causality; unsupported channels listed.
- D05: coaching view readable at tablet and desktop sizes; no distracting modal while driving.
