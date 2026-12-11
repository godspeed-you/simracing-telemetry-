# ADR-0006: Reference alignment, causal replay and uncertainty (SPEC-003B)

Status: accepted for SPEC-003B implementation, 2026-12-11 (owner decision
1: curvature-anchored alignment with conservative fallbacks and causal
constraints). Normative for `crates/telemetry-analysis`. Research inputs:
`docs/research/REFERENCE-ALIGNMENT.md`, `LAP-BOUNDARIES.md`,
`SESSION-OVERLAP.md`.

## Context

There is no position channel (D5). Alignment can only use an odometer
integrated from SPEED and curvature features from ROTY/SPEED, both with
inferred semantics. The research showed anchored curvature alignment is
best on synthetic ground truth and self-consistent on real laps, but its
real accuracy cannot be validated. SPEC-003 revision 2 requires one engine
for offline comparison and causal replay, no future-data leakage, bounded
retrospective corrections, and uncertainty that is never presented as a
calibrated confidence interval.

## Decisions

### 1. Crate

`telemetry-analysis` is pure Rust: no I/O, no async, no platform code, no
new third-party dependency (it depends on `telemetry-core` and `serde`
only). Inputs are native samples `(t_ns, value, validity)`; nothing is
globally resampled. Every arithmetic result that feeds an output is
checked for finiteness; invalid inputs produce typed missing/invalid
states, never NaN outputs. Allocations are bounded by the input sizes and
explicit caps (`Limits`).

### 2. Versioned algorithms and parameters

| Version | Rule | Parameters (baseline from research) |
|---|---|---|
| `odometer-1` | trapezoid on native SPEED (SI m/s required; source unit must resolve to m/s) | step limit 0.1 s; a missing/invalid span ≤ 1.0 s is bridged linearly **as an estimate** and recorded as an unknown span; > 1.0 s is a discontinuity; `GEAR = −1` spans (inferred reverse) are discontinuities; SPEED < 0.5 m/s spans are recorded as stationary plateaus; a repeated or decreasing timestamp invalidates that sample |
| `curvature-1` | κ = ROTY / SPEED at ROTY timestamps (SPEED interpolated between the two bracketing valid samples ≤ 0.1 s apart), undefined for SPEED ≤ 5 m/s | 2 m grid by linear interpolation in odometer distance (equal distances collapsed to their mean); 10 m moving average (5 cells, a cell needs > 50 % finite neighbours) |
| `anchors-1` | regions of \|κ\| ≥ 1/500 m⁻¹; anchor = \|κ\|-weighted centroid of the cells ≥ 50 % of the region peak, with the sign of κ there; 80 m skip after a region | matching: same sign, predicted position (current position + running offset) within 250 m, nearest candidate, refinement by normalized cross-correlation of ±150 m windows over ±40 m shifts, **correlation ≥ 0.9**, **spacing guard**: the spacing to the previous accepted pair (the start boundary is pair 0) must agree within max(15 m, 2 %); additional predeclared guards: a correlation window needs ≥ 50 % finite cells (missing yaw, standstill); two candidates within max(15 m, 2 %) of the prediction are **ambiguous** and both are rejected |
| `align-1` | piecewise-linear map through (0, 0), the accepted pairs and, for an interval whose end is a crossing in both laps, the end pair (also subject to the spacing guard) | provisional horizon 300 m, halved after a rejected (ambiguous or spacing) match in the current segment |
| `laps-1` | interval boundaries and classes (ADR-0005 §4) | markers: unit µs (inferred), resolution from significant digits; edge crossing: SPEED[0] > 10 m/s and \|SPEED − limiter\| < 1.5 m/s (start), \|SPEED[end] − limiter\| < 1.5 m/s and no marker within 0.5 s (end); reset: FUEL jump > 0.3 L between consecutive samples and RPM ≤ 1 within ±1 s; heading closure \|turns\| within 1 ± 0.05; distance within ±0.5 % of the layout median (≥ 3 closed candidates) |
| `overlap-1` | relations (ADR-0005 §2) | 60-sample blocks, 600-sample minimum run, dynamic range 0.5 m/s |
| `metrics-1` | research §5.1 definitions | brake onset 5 % rising after ≥ 0.2 s below 2 %; release < 2 % ≥ 0.15 s after onset; throttle reapplication 30 %, full throttle 98 % rising after the minimum; minimum speed with parabolic refinement, undefined at a segment edge (within 1.5 samples) |

Changing any parameter changes the version string, so cached results and
reference identities change (ADR-0005 §5–6). Speed-shape or pedal
alignment, DTW and dead reckoning are not implemented.

### 3. One causal engine for replay and offline

`CausalAligner` consumes current samples in time order and is the only
mapping implementation. Offline comparison runs the same aligner over the
whole interval, then calls `finish()`; therefore the finalized replay
result and the offline result are produced by identical arithmetic in
identical order and must be **bit-identical** on the common anchored
domain (test tolerance 1e-9, R06). The reference side is precomputed
(allowed: it is a stored past recording).

What the aligner may know at emitted time *t*: current samples with
timestamp ≤ *t*, boundaries whose time is ≤ *t*, and the reference. It
never uses: future current samples, the current interval's total length
or end boundary before it is reached, its retrospective class, or
`normalized` scaling. Candidate search therefore uses scale 1.0 (research
used `ref_len / cur_len` when both ends were valid; the difference is
reported in the evidence).

Per current SPEED sample the output is `{t_ns, d_cur, u, quality, h_m,
delta_s?, speed_delta?, revision}`:

* **Before a start boundary** of a comparable interval (an LDX marker or
  a limiter-speed start edge): `unavailable (no_start)`.
* **Provisional**: within the horizon after the start boundary or the
  last accepted anchor, `u = u_a + (d − d_a)` (unit slope). Beyond the
  horizon: `unavailable (horizon)`. Beyond the reference length:
  `unavailable (beyond_reference)`.
* **Anchor confirmation** happens only when the current grid is final
  through the anchor's full right-hand window: region closed **and**
  smoothed curvature known through centroid + 150 m + 40 m (+ smoothing
  half-width). An anchor is never claimed at its apex.
* **Correction**: when pair *b* is accepted after pair *a*, every sample
  with `d_a ≤ d ≤ d_b` is re-mapped through the new segment
  (`anchored`), the samples after `d_b` up to now are re-emitted as
  provisional from *b*, and the revision counter increments. A correction
  carries `(revision, t_from, t_to, points)`; it covers exactly one
  segment plus the provisional tail, at most `max_correction_points`
  (default 4096 native samples, decimated on the wire). Corrections are
  never issued across a reset, an unbridged gap, a reverse span or an
  interval change; stale revisions are rejected by the consumer.
* **Interval end**: when the end boundary is reached and both intervals
  end at a crossing, the end pair is tested and, if accepted, closes the
  last segment as a correction. Otherwise the tail stays provisional (and
  offline it is reported as `distance-only`).
* **Discontinuities** (reset, gap > 1 s, reverse, decreasing time):
  output becomes `unavailable (<reason>)` until the next start boundary;
  nothing is bridged by a correction.
* **Seek / epoch change**: the engine is rebuilt by a bounded prefix
  reconstruction: the aligner runs from the last start boundary at or
  before the seek target up to the target, using only samples ≤ target
  (≤ `max_prefix_s`, default 1,200 s; otherwise unavailable until the next
  boundary). Pause, speed changes and reconnects do not change results.

### 4. Offline fallbacks (lower confidence, separately labelled)

Offline only, for a complete current interval: if fewer than two anchors
are accepted, the whole interval may use `normalized` (both ends must be
crossings; `normalized estimate`). For partial or open-ended intervals
the part after the last accepted anchor is a `distance-only estimate`.
Neither is used live. Different methods are never mixed silently: every
sample carries its method.

### 5. Quality, uncertainty and significance

Three independent dimensions are always reported: interval/timing status
(ADR-0005 §4), channel semantics and validity (TELEMETRY-SEMANTICS), and
alignment state ∈ {`anchored`, `provisional`, `normalized`,
`distance-only`, `unavailable`} (+ a reserved `position` state for a
future verified position provider, SPEC-005; interface only).
`anchored` means "matched curvature features", never verified position.

The local **heuristic scale** `h` (metres) is a documented heuristic, not
a statistical confidence interval and not a bound on truth:

| State | h |
|---|---|
| anchored | 3 m + 1 % of the distance to the nearer accepted anchor |
| provisional | 3 m + 3 % of the distance since the last anchor |
| normalized | 6 m (research: normalized vs anchored RMS ≤ 6 m on real laps) |
| distance-only | 3 m + 2 % of the distance since the last anchor (SPEED scale bound ±2 %) |

The 3 m base and 1 % growth come from the real-data leave-one-anchor-out
RMS (2.4–4.0 m, p95 ≤ 8.4 m at doubled spacing); they are diagnostics of
self-consistency, not accuracy. Time scale `σ_t = h / max(v_ref(u), 5
m/s)`; speed-delta scale `|dv_ref/du| · h + 0.05 m/s` with the gradient
taken over ±h on the reference.

Display policy (enforced in the server payload, the UI and exports):

* Delta resolution: σ_t ≤ 0.05 s → 0.1 s; ≤ 0.25 s → 0.5 s; ≤ 1 s → 1 s;
  otherwise no number (`uncertain`). Never hundredths.
* Directional spatial statements (earlier/later, faster/slower at a
  place) only for `anchored` with |difference| ≥ 2 · h (combined
  root-sum-square for two locations). Otherwise "within estimated
  alignment uncertainty". Provisional, normalized and distance-only never
  produce directional text.
* Temporal per-segment metrics (segment time, brake duration, minimum
  speed value) are shown with their boundary caveat; segments crossing a
  bridged gap or unknown span are unavailable.

### 6. Tests that guard this ADR (R01, R02, R06)

Prefix invariance (any suffix change after *T*, including an injected
future reset, leaves every output ≤ *T* unchanged, including readiness,
quality, h and correction history); first-anchor delay ≥ 190 m after the
apex; provisional range ≤ horizon; offline = finalized replay; the 80 m
plateau-centre negative control (the guard must reject it, the disabled
guard must reproduce it); similar-turn ambiguity; held-out synthetic
tracks and parameters not used for tuning; lookahead leakage negative
control (an aligner that peeks at future samples must fail the prefix
test).

## Consequences

Causal output is sparser than offline output: unavailable spans appear on
long straights beyond the horizon and before the first confirmed anchor.
This is intended; the UI states why. Live provisional values are not
expected to equal the final offline values.

## Amendment 1 (implementation, before first release): localization guard

Status: implemented as part of `anchors-1` (the rule set has not been
released, so the version name is unchanged). It is an additional
conservative rejection, not a relaxation; it is recorded here for the
acceptance review.

Finding. A seed search over 199 generated closed tracks (S07 settings,
`crates/telemetry-analysis/tests/evidence_sweep.rs`) found anchored
errors of 17.7 m and 24.4 m with the accepted parameters on two tracks.
Root cause: a long constant-radius arc (≈ 570 m, R ≈ 211 m) is longer
than the ±150 m correlation window, so the window is featureless and the
(uncentred) correlation is ≈ 1.0 at every shift; the refinement slid
38 m. The research tracks contain no such arc.

Rule. A refinement is rejected (`flat`) when the best shift lies at the
edge of the ±40 m search range, or when any shift at least 10 m away from
the best correlates within 0.002 of the best (flat peak). The anchor is
then not used; the segment is bridged by the neighbouring pairs (anchored
interpolation) or, live, by the provisional horizon.

Result. Over the same 199 tracks the accepted parameters now give a
maximum anchored error of 3.1 m (worst RMS 1.18 m); the research fixture
gates (R01) are unchanged. The negative control (plateau locator,
correlation 0.8, no spacing/ambiguity/localization guard) reproduces
81.9 m and 93.0 m mis-associations on generated tracks 152 and 66, which
the accepted parameters refuse.

Measured consequence (not a parameter change). On the research tracks
the live output is available for 27.1 % (6.7 km class) and 23.5 %
(22 km class) of the lap; the rest is unavailable until the next anchor
is confirmed (≈ 195-202 m after it), after which corrections make the
final output 100 % anchored. Synthetic provisional error grows from RMS
1.34 m (max 3.86 m) at 200-300 m since the last pair to RMS 3.17 m
(max 5.42 m) at 800-900 m. The horizon stays at the specified 300 m; a
longer horizon would need an owner decision and real-data evidence.
