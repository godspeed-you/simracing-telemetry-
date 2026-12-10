# Dashboard design contract — SPEC-002

Revision 2 | 2026-12-09 | Normative companion to SPEC-002. These are layout requirements and wireframes, not screenshots of implemented software or measurements.

## Design intent

A calm, technical, dark-first interface designed for a tablet attached to a sim rig, with dense desktop inspection when stationary. Use the viewport rather than decorative headers and cards. Stable positions, large critical values, high contrast, no flashing, no distracting alerts while driving. Color supports meaning but never conveys it alone. Default throttle green, brake red, speed blue, steering amber; use labels and line styles, optional color-safe palette. All illustrations below are structural only; the actual UI starts with unavailable data until the stream is ready.

Use CSS viewport dimensions, not device hardware pixels. Support browser fullscreen where available, with normal browser fallback; do not rely on secure-context PWA APIs. Use safe-area padding. Minimum supported landscape viewport 800x480 CSS px. Test 1280x800, 1920x1080, 2560x1440; portrait 480x800 is functional with scrolling. Test browser chrome, DPR 1/2, resize, touch and keyboard. Do not equate physical tablet resolution with CSS dimensions. Real tablet validation is deferred to SPEC-005.

## Common shell

- Compact top bar: source status (`REPLAY`, never live AC EVO), car/layout if known, elapsed time, connection and data-quality state; preset switch, fullscreen and editor access. Collapse less important labels at compact sizes, not critical state. A persistent disconnected/stale/frozen indication remains even fullscreen.
- Playback controls: compact strip or expandable panel with play/pause, stop, session selection, speed, seek slider and elapsed/duration; visible authorization state. Seek on release, show pending/error state, keyboard accessible. Hidden/collapsed controls must have a discoverable way to reopen. No accidental global pause when freezing a graph. Controls outside Drive content may collapse automatically by chosen preset, not automatically based on movement.
- Drive mode and fullscreen default to no edit handles; editor is explicit. Editing and browsing sessions may scroll. No required interaction while driving. Avoid hover-dependent controls, touch targets >=44 CSS px for actionable buttons, WCAG AA contrast target, focus-visible and semantic labels. Numeric values use tabular figures and adaptive font size.

## Default presets

All presets are immutable templates serialized with the same versioned layout schema as custom profiles. Creating or editing a preset creates a user copy. The rectangles below define grouping and relative prominence, not hardcoded pixels. Use a 12-column grid per breakpoint; vertical allocation in Drive is viewport-based and in Engineer/Analysis may scroll where necessary. A preset must not rely on unsupported channels to fill critical slots.

### Drive (default tablet)

```text
┌──────────────────────────────────────────────────────────┐
│ REPLAY • car / layout       source status    mode / edit │
├─────────────────┬──────────────────┬─────────────────────┤
│ SPEED           │ GEAR             │ DELTA               │
│ large + unit    │ large / RPM      │ SPEC-003 unavailable│
├─────────────────┴──────────────────┴─────────────────────┤
│ RPM band / numerical RPM                                 │
├────────────────────────────┬─────────────────────────────┤
│ THROTTLE bar               │ BRAKE bar                   │
├────────────────────────────┴─────────────────────────────┤
│ Compact pedal traces • last 10 source seconds            │
├──────────────────────────────────────────────────────────┤
│ connection/quality • elapsed • playback controls toggle  │
└──────────────────────────────────────────────────────────┘
```

Top metrics 4/4/4 columns; pedal bars 6/6; traces full width. At 800x480 allocate approximately 32% of content to primary metrics, 10% RPM, 17% pedals, 41% traces/remaining status; compact header/footer outside grid, adjust with CSS based on actual rendered bounds. Critical numeric speed/gear must dominate, approximate minimum 44 CSS px at compact viewport, pedal and status labels readable (aim >=12 CSS px). No page scroll, clipped critical text or overlap in default Drive at any supported landscape viewport outside editing; a custom layout that cannot fit must be rejected for that breakpoint or clearly use an explicitly scrollable custom layout. Optional tyre row may be added by user, not at expense of default legibility. Delta placeholder never a fake zero and can be removed or replaced with another widget.

### Engineer (tablet landscape / desktop)

```text
┌──────────────────────────────────────────────────────────┐
│ REPLAY • status            session / source / controls  │
├─────────────────────────────────────┬────────────────────┤
│ Speed trace                         │ Speed / gear / RPM │
│ Pedal traces                        │ Tyre summary (P1)  │
│ Steering trace                      │ Wheel travel (P1)  │
│ Longitudinal / lateral G traces     │ G-G scatter (P1)   │
├─────────────────────────────────────┴────────────────────┤
│ Shared elapsed-time axis / cursor / freeze / reset       │
└──────────────────────────────────────────────────────────┘
```

Wide layouts use 8/4 columns. At compact landscape use 8/4 where text fits; allow 12-column stacked panels or optional scrolling rather than unreadable shrink. Default plot history 20 source seconds, synchronized time axes and cursor. Wheel widgets adapt to actual channels, show unavailable individually; do not show synthetic vehicle balance. P1 items explicitly disabled/omitted if approved deferred, with remaining widgets expanding. Use common time scale for aligned panels; don't use one numerical y-axis for unlike units. Show raw wheel channels only with verified labels/units and scope. G-G scatter uses actual matched long/lat acceleration, default nearest time within documented max gap, no extrapolation; document convention, conversion to g, and alignment tolerance. No invented friction circle or grip limit.

### Desktop Analysis (single-session inspection)

```text
┌────────────────────────────────────────────────────────────────┐
│ REPLAY • session picker • playback controls • profile / editor │
├──────────────────┬─────────────────────────────────────────────┤
│ Sessions        │ Session metadata / timeline / seek          │
│ Filter / refresh│ Speed                                       │
│ Empty/uncertain │ Gas / brake                                 │
│ lap intervals   │ Steering                                    │
│ Channels/rates  │ Longitudinal / lateral acceleration         │
│ Quality/status  │ Configurable additional traces              │
├──────────────────┴─────────────────────────────────────────────┤
│ Shared cursor • zoom • freeze • reset • elapsed session time   │
└────────────────────────────────────────────────────────────────┘
```

3/9 columns on desktop, with collapsible session/channel sidebar (approximately 240–320 CSS px). Use available height/width on 1920x1080 and 2560x1440 instead of a fixed max-width centered dashboard. Prefer plots taking at least 70% of remaining width when sidebar open; use CSS flex/grid, no horizontal overflow. At tablet widths sidebar becomes drawer; portrait stacks. Session listing: car/track if known, source duration, sample availability, uncertainty labels, search/filter, select and refresh; no full lap classification/PB. Display session timeline using metadata and seek. User can freeze/zoom retained data, replay other portions; no claim of arbitrary full-session plot until later spec. No reference overlay, track map, or setup recommendations yet.

## Widget registry and configuration

| Widget ID (illustrative stable IDs) | Priority | Default settings / behavior |
|---|---|---|
| `value.numeric` | P0 | Select one channel, unit conversion if known, decimals, label, optional min/max range for color-independent context, native rate/quality available. |
| `gear` | P0 | Canonical R/N/forward only with verified mapping, otherwise raw/unavailable. |
| `rpm` | P0 | Numeric RPM and segmented/linear bar, configurable scale; no fabricated shift point/redline. |
| `input.bar` | P0 | Verified pedal ratios 0–100%, vertical/horizontal orientation; show label and number; no guessed brake pressure. |
| `plot.timeseries` | P0 | 1–4 selectable channels, compatible units per axis or separate panes, time window 5/10/20/60s, configurable legend/range, shared cursor, freeze/zoom. |
| `session.status` | P0 | Source state, epoch/connection/age, metadata, uncertainty. Global critical status also outside registry. |
| `session.catalog` / `session.timeline` | P0 | Paginated selection, uncertain intervals and replay controls with authorization. |
| `data.quality` | P0 | Native rate, provenance, validity, stale/invalid/gap counters; distinguish cadence from display. |
| `reference.delta` | P0 placeholder | Unavailable until SPEC-003; no actual delta computation. |
| `wheel.tyre` | P1 | 4-wheel layout, pressure and available I/M/O temperatures, verified units, no invented ideal thresholds. |
| `wheel.suspension` | P1 | 4-wheel current/trend travel, verified conventions, raw labels if unknown. |
| `plot.gg` | P1 | Actual matched acceleration pairs, bounded history, axis sign and g convention documented. |

Every widget defines min/max spans, allowed configuration fields, capability predicate, default config, renderer and version. Unknown widget type/version produces a safe unsupported tile, not a crash or silent data loss; retain its config for future migration where safe. No arbitrary HTML/CSS/JS, URLs, external assets or remote plugin loading. Use safe text rendering. Profiles with unsupported channels remain intact for other sessions; bindings are not auto-remapped by display name. Future registry can add reference comparison, setup and coaching widgets via capability providers and schema migrations, not custom per-preset code.

## Editor workflow

1. Select an existing profile or duplicate a built-in template; edit explicitly.
2. Add a widget from searchable/category palette; choose channels from actual schema, showing units, native rate and availability (include known absent channels only if explicitly labeled). Add into first valid free area or new row in scrollable layouts.
3. Drag from dedicated handle or move via directional/grid controls; resize from dedicated handle or explicit width/height controls. Snap to grid. Preview placement; deterministic collision resolution or reject invalid move and retain original; never overlap or lose another widget. Touch editing must work without hover and avoid conflict with plot gestures. Keyboard add, move, resize, configure and remove must be usable without dragging.
4. Open settings panel with typed validation; update preview, undo/redo (bounded 20 actions), remove with undo; save or cancel the draft. No control commands issued by preview/edit actions. Reset restores preset or confirmed initial profile. Switching breakpoint must preserve other variants and unsaved state or prompt to save/discard.
5. Save, rename, duplicate or delete a user profile. Save is explicit and atomic from user's perspective: invalid/quota failure retains previous saved layout and draft with recoverable error. Reload selects last active valid profile. A corrupted profile never blanks the app; fallback to built-in and offer recovery/reset. No credentials in layout data. No cross-client edits unless user imports a layout deliberately.

### Persistence contract

Browser-local per origin, persistent across reload/reconnect/restart on that browser (not guaranteed after clearing browser storage). Choose localStorage or IndexedDB with documented bounded storage; no credentials or telemetry frames in profile storage. Profiles not synced across devices; same tablet URL/origin recommended. Versioned format with profile ID, name, layout schema version, preset origin optional, breakpoint variants (`compact`, `wide`, optional `portrait`), ordered widget instances and configs. Explicit compact/wide editing; predictable auto-reflow for missing variants, no destructive overwrite. Bound 20 profiles, 32 widgets per layout, 64 KiB serialized profile, 64-character names, total saved data <=2 MiB; bounds may be reduced with rationale. Stable unique IDs, validated finite integer grid coordinates/spans, no negative or overflowing positions, reject duplicate IDs/invalid config. Max row count (e.g. 64) documented. Default Drive fits viewport even with browser chrome at tested CSS dimensions. Unknown layout versions safely reject or migrate with tests. P1 JSON export/import is explicit; validate size before parse, reject unsupported schema/unsafe values, import as new profile, never overwrite without confirmation. Document privacy, origins and recovery.

## Plot behavior

- Elapsed source seconds on x-axis. Separate y-axes/panes for incompatible units; clear units and legend. Only actual timestamped data or explicitly documented display envelope; no fake reference. For unknown channels show raw units rather than guessing.
- Live window scrolls in source time; pause of global replay stops source clock, local freeze snapshots bounded data independent of other clients. Zoom/pan within retained window; reset restores live view. Any seek or source change resets/cuts history with marker.
- Shared transient cursor across charts in same profile; nearest valid sample within tolerance or unavailable. Clear on pointerleave, pointercancel, touchend, Escape, tab switch/unmount and schema/epoch changes; a deliberately pinned cursor is visually distinct with explicit clear. No persistent vertical-line bug. Touch tap/drag or explicit controls; no hover-only critical information.
- Do not redraw all DOM nodes for every message. Render at most one update per animation frame; offscreen/hidden views pause rendering, bounded history continues or resets with visible gap. Canvas sizing respects logical pixels and DPR; resize without leaks. Accessible current-value summary for charts, keyboard focus and textual states.

## Evidence deliverables

Capture screenshots from actual running application, not mockups, at four required landscape viewports plus portrait fallback: Drive, Engineer, Analysis, editor (palette and settings visible), unsupported state and reconnect state. Name viewport/DPR/browser/fixture. Test screenshots and geometry assertions together; screenshots alone do not prove accessibility or no overflow. Demonstrate layout persistence by reload, keyboard and touch movement, drag/resize, plot cursor cleanup, browser control roles, and independent clients. Use synthetic fixtures for public CI; private real screenshots/logs stay outside tracked repo unless sanitized and owner-approved. No published private driver metadata or file paths.
