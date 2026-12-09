# SPEC-003 — Reference Engine (v0.0.3)
Status: planned; depends on SPEC-001/002.

Import/select valid reference laps from same layout/car; PB only from confidently valid complete laps. Support Tourist point-to-point timing and circuit laps separately. Alignment per TELEMETRY, with confidence and ambiguity labels. Build distance-indexed traces, compute delta at matched progress, multiple reference overlays; no comparison during unknown position or invalid reference. Speed, throttle, brake, steering, G and available channels; consistent axes, units, zoom, hover/touch synchronization. Compute braking onset, throttle reapplication, min speed and segment time using documented threshold/hysteresis; report resolution and interpolation limits. Configurable references; warn about differing setup/weather/fuel or unknown conditions. Export reproducible comparison report. Offline comparison and live replay use same engine.

## Gates
- R01: identical lap delta zero within numeric tolerance; known synthetic time offset recovered within sampling/interpolation tolerance; sign tested.
- R02: variable rates, missing samples, resets, reverse motion, pit lanes, ambiguous geometry, point-to-point and closed layouts tested; no extrapolation.
- R03: real BMW comparisons with channel coverage and lap-boundary evidence; manual check against source timing if available, otherwise explicitly unresolved.
- R04: multi-reference traces, shared cursor, touch/desktop interaction, no stuck crosshairs; gaps displayed.
- R05: benchmark reference lookup and replay at 60 Hz with bounded memory; report actual results.
