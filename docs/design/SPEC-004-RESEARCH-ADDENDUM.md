# SPEC-004 research constraints — to incorporate before implementation

This addendum is normative for the next specification revision, not authorization to implement SPEC-004.

- Source-specific G_* evidence suggests g rather than exported m/s². Keep raw source values and metadata immutable; explicitly label inferred mapping or unresolved units. Verify signs/scales in controlled native tests before physical claims.
- Candidate ROTY yaw rate and steering sign, steering wheel angle, wheel ordering, suspension compression, SPEED scale and ABS/TC activity are inferred, not verified. Do not infer settings from activity. Record controlled-test procedure from TELEMETRY-SEMANTICS §8 and independently validate each source/version.
- No slip angle or wheel load in current MoTeC corpus; no slip-angle-based balance or wheel-load diagnosis on unavailable channels. Use observed timing/value metrics, not invented causal balance percentages or setup recommendations. Treat all-zero surface temperature streams from affected source as unavailable/ambiguous; never generalize to all sensors.
- Alignment quality and timing status propagate from SPEC-003 to every corner/segment metric. No named corner claims without validated mapping. No definitive brake/throttle direction if uncertainty or provisional state prevents it.
- No verified setup/environment metadata. Controlled A/B runs and native synchronized capture remain required for causal setup suggestions. Collect closed-circuit and multiple-car runs, complete and invalid runs, and explicit ABS/TC state changes in SPEC-005. Preserve native samples and compare against independent game timing and position; MoTeC i2 cross-check is additional evidence, not automatically ground truth for game timing.
