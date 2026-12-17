# Reference dashboard design contract — SPEC-003B

Revision 2. Integrate with the SPEC-002 widget registry, responsive grid and profile editor. No independent dashboard implementation. All examples below describe proposed behavior, not measured output.

## User journey

1. Open Analysis; select source session and interval. Show classification and why, timing domain, car/layout, provenance, family/duplicate relation and unknown conditions. Show inferred marker-to-marker duration separately from official lap time (unavailable). Do not advertise a personal best.
2. Select a consistent compatible interval as primary; optionally choose up to three further independently aligned references. Default no reference; user can save choice/labels, with reference availability checked on load. Owner/operator may set layout and family overrides with clear confirmation and undo. Viewer cannot change shared replay or metadata.
3. Inspect overlay of speed, pedal inputs, steering, acceleration if compatible; optionally use reference lookahead in a local distance window. Distinguish current solid, primary dashed and overlays by stable colors + patterns. Legend displays reference labels/status. No future current data in replay mode. Offline inspection can show full current trace with explicit Offline mode.
4. View event table (brake onset/release, throttle reapplication/full, minimum speed, segment time, brake duration). Use matched anchor/segment IDs rather than invented corner names. Show both values, difference, quality and missing reason. Spatial comparisons below significance policy display 'within estimated alignment uncertainty' rather than directional advice; uncalibrated estimate never shown as a confidence interval.
5. Export versioned report; include timing status, source/algorithm, selected references, units/thresholds, missing reasons and correction state. Never export private paths by default.

## Widgets

| Type | Content | Default behavior |
|---|---|---|
| reference.select | Primary, overlays, interval metadata, status, comparison mode | Analysis sidebar; compatible intervals only, explain excluded items |
| reference.delta | Estimated elapsed-time delta and optional speed delta, method/quality | Drive opt-in; clear estimated status adjacent to number, no PB |
| reference.trace | 1–4 channels, current + independent refs, progress axis, shared cursor and gap marks | Engineer/Analysis; units explicit, provisional line style |
| reference.events | Matched segment metrics, event differences and confidence caveat | Analysis, touch-friendly scroll inside widget |

Preserve existing widget editor, sizing, drag handle, keyboard and touch interactions; profiles with no reference widgets remain unchanged. Deliver editable comparison preset; Drive landscape fits 800x480 CSS viewport without scrolling. Analysis sidebar collapses with reclaimed width. Validate 800x480,1280x800,1920x1080,2560x1440 and 480x800 portrait at DPR1 and DPR2, plus unsupported/missing/uncertain states.

## Presentation states

- Unselected: `Select a reference` (no numeric placeholder).
- Incompatible or unavailable: em dash and reason (e.g. unknown layout, gap, reset, no match).
- Provisional: estimated number with prominent provisional label, visually muted; no directional coaching. Use stale status on disconnect rather than retain apparently live values.
- Anchored retrospective estimate: `Estimated · unverified timing`; show method and heuristic scale via tap/keyboard accessible details. Corrections replace only corresponding revision/segment; mark updated trace without moving cursor unexpectedly.
- Normalized/distance-only: lower confidence label, distinct styling, suppress directional spatial coaching.
- No independent timing: never PB, valid-lap badge or BTG label. No fabricated zero, speed difference or event.

For Drive use few glanceable fields; do not make precision or uncertainty disappear in compact mode. Display estimated delta at sensible resolution (e.g. 0.1 s when justified, coarser/none when uncertain). For Engineer align axes, preserve zoom/freeze and cursor; freeze is browser-local. For Analysis use plot workspace and collapsible selection/sidebar. User-facing uncertainty explanation must distinguish synthetic accuracy from real-data consistency and systematic unknowns. Keep layout readable with long labels and four references; ensure no horizontal page overflow or obscured handles. Test color-independent state recognition and both keyboard and touch.
