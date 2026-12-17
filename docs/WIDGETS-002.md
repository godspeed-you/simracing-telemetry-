# Widget, layout and display-data contract (SPEC-002, v0.0.2)

This document describes the dashboard frontend contract as it is built:
- the typed widget registry,
- the layout/profile schema,
- display-data semantics (quality states, stale policy, history buffers, the plot envelope),
- the P1 wheel and G-G views.

The UX rules live in `docs/design/DASHBOARD-002.md`, which is normative. The wire format lives in `docs/PROTOCOL-002.md`. Source files are under `web/src/lib/`.

## 1. Telemetry store (one per tab)

`stream/telemetry.svelte.ts` holds the single WebSocket for the tab. Widgets never open sockets of their own. The store keeps:

- **Per-channel ring buffer** (`stream/ring.ts`)
  - Capacity 4096 points; covers the 60 source-second maximum history.
  - Stores actual received samples only: source timestamp (ns), value, validity.
- **Latest sample per channel**
  - Value, timestamp and validity of the newest sample.
  - Repeated display frames never create a new sample. A held value keeps its original timestamp.
- **Per-channel counters**
  - Valid, invalid, stale and gap counts.
  - Observed source rate: represented samples per source second, re-estimated every ≥ 2 source seconds.
- **Stream diagnostics**
  - Frames received and obsolete frames (old epoch).
  - Sequence gaps, decimated blocks, reconnects, bytes/s.
  - Render FPS and render-interval median/p95, long frames (> 50 ms).
  - Flush→receive p95, ingest→render p50/p95.
  - Clock round-trip, from the WebSocket ping/pong offset estimate. The minimum-RTT sample is used; its uncertainty is ±RTT/2.

**Reactivity.** Buffers and maps are deliberately non-reactive. One `tick` counter is bumped at most once per animation frame, and only when data changed. It is also bumped at least every 250 ms, so ages and stale labels advance while no frames arrive. Widgets read through `tick`. This avoids per-sample reactive churn and DOM growth.

**Epochs and reconnect.**
- A new `schema` (source change, seek, restart, renegotiation) or a new epoch clears and rebuilds all rings and latest values atomically.
- Frames whose epoch differs from the current one are counted as obsolete and dropped.
- A sequence gap inserts an explicit gap marker (validity 3) into every subscribed ring, so lines break instead of bridging.
- Reconnect timing:
  - Connection state `stale` after 2 s of wall-time silence (frames or heartbeat).
  - `disconnected` after 5 s.
  - Reconnect with exponential backoff, 0.5–15 s with full jitter.
- Close codes 4401 (auth), 4403 (origin/host), 4406 (version) and 4400 (the server rejected a client message) stop retrying and show an action instead.
- The subscription is cut to the server's advertised `max_channels`; a change made during the handshake is sent once `welcome` arrives.

**Hidden tabs.** While the tab is hidden, the animation-frame loop is not scheduled. On return, the render clock is reset so the hidden interval is not counted as a long frame, and state is re-evaluated.

## 2. Quality states (F209)

Every displayed value goes through `valueState()` in `stream/quality.ts`. The states, in precedence order:

| Kind | Meaning | Shown as |
|---|---|---|
| `noconn` | stream connecting/disconnected/failed | “disconnected”, no value |
| `idle` | no session selected / no schema | “no session”, no value |
| `missing` | channel ID not in this session’s schema | “not in session” |
| `unsupported` | descriptor present, status not available | “unsupported[: reason]” |
| `nodata` | in schema, no sample received yet | “no data” |
| `invalid` | source marked the sample invalid | “invalid”, no value (never 0) |
| `stale` | source-marked stale, connection stale, or no new sample within the stale window while playing | value dimmed + “stale” |
| `held` | valid, but source paused / ended / ready, or local freeze | value + “paused”/“ended”/“frozen” |
| `valid` | current measurement | value |

Two details:
- A valid zero is `valid`, with value 0. It can never look like `invalid`, `missing` or `nodata`.
- The age of the shown sample (position − sample time) is available to every widget.

**Stale policy.** While the source is playing, a channel's value is stale once no newer sample has arrived within `max(3 × nominal interval, 250 ms)` of source time.
- If the descriptor has no nominal rate (unknown cadence), the window falls back to a fixed **1 s** of source time (`UNKNOWN_CADENCE_STALE_NS`).
- Transport silence is handled separately, in wall time: connection stale after 2 s, disconnected after 5 s (section 1).

## 3. Plot data: envelope, gaps and interpolation

**Display envelope** (`Ring.push`):
- Valid samples are grouped into source-time buckets of 60 s / 2048 ≈ 29.3 ms. Each bucket keeps at most two actual samples: the minimum and the maximum, each with its own original timestamp, in time order.
- Channels slower than about 34 Hz are therefore never thinned.
- Invalid samples and gap markers are always kept, and they close the bucket. Valid data is never merged across them.
- `merged` counts dropped samples and `evicted` counts history truncation. When a channel's ring has merged samples, the time-series legend marks it “min/max envelope”. The data-quality widget shows the decimated blocks and replaced frames on the server side.

**Server decimation.** The server sends at most K = 16 samples per channel per frame, as timestamped min/max picks (see PROTOCOL-002). Blocks marked decimated are counted and shown as “display-decimated”. Native samples in the store are unchanged.

**Drawing** (`plot/draw.ts`):
- The x axis is source time (elapsed session time). Playback speed changes wall-clock arrival only.
- Continuous channels connect adjacent actual points. The legend labels this visual interpolation “lines join samples”; step channels are labelled “step”.
- Lines break at gap markers, invalid samples and source-marked stale samples. Invalid samples are drawn as ticks at the pane's bottom edge, never as values; a stale sample is drawn as a hollow square at its value; a gap is a dashed vertical line.
- Discrete channels (integer/bool, e.g. gear) are drawn as step traces.
- Nothing is extrapolated past the newest sample.
- Each unit gets its own pane, and every pane has a unit label.
- The legend shows channel name, unit, provenance (measured/derived/raw) and nominal rate.

**Interaction** (`plot/view.svelte.ts`). All plots in a tab share one view:
- **Cursor.** One shared time cursor. It clears on `pointerleave`, `pointercancel` and touch end, so it never sticks.
- **Freeze.** Local freeze takes a bounded snapshot: a clone of the rings (at most 4096 points per channel) and of the latest value per channel, so numeric widgets freeze together with the plots and show “frozen” with the freeze-time value. It does not pause the shared replay or other viewers.
- **Zoom and pan.** Limited to the retained buffer, with a span between 0.5 s and 60 s.
- **Reset.** Returns to live follow.

The canvas device-pixel ratio is clipped to 2.

## 4. Widget registry (`widgets/registry.ts`)

One typed registry declares every widget. Each entry has:
- `type` and `version`,
- category, priority, and minimum/maximum/default grid span,
- typed config fields with defaults and validation,
- a function that derives the subscribed channel IDs from the config.

The tab subscribes to the union of channels across all widgets in the active layout, through one subscription.

Renderers live in `widgets/components.ts`. Unknown types or versions render as a safe **Unsupported widget** tile, and the config is kept unchanged.

| Type | P | Purpose | Notes |
|---|---|---|---|
| `value.numeric` | P0 | one channel, large number + unit, optional range bar | unit conversion at view boundary only |
| `gear` | P0 | gear indicator | raw value; no R/N mapping until verified |
| `rpm` | P0 | RPM number + segmented bar | bar scale is display-only, no shift point |
| `input.bar` | P0 | ratio channel 0–100 % bar | only `si_unit = ratio` channels offered |
| `plot.timeseries` | P0 | 1–4 channels over source time | history 5/10/20/60 s, default 20 s |
| `session.status` | P0 | lifecycle, epoch, connection, age, metadata | always shows REPLAY |
| `session.catalog` | P0 | paginated session browser, filter, refresh, select | select requires operator role |
| `session.timeline` | P0 | metadata, uncertain lap intervals, seek | intervals labelled `Uncertain`; seek requires operator |
| `data.quality` | P0 | nominal vs observed rate, provenance, validity counters, publish/render rates, envelope counters | |
| `reference.delta` | P0 | disabled SPEC-003 placeholder | never shows a number |
| `wheel.tyre` | P1 | per-wheel pressure and L/C/R surface temperature | see §6 |
| `wheel.suspension` | P1 | per-wheel travel + short trend | raw sign convention |
| `plot.gg` | P1 | lateral/longitudinal acceleration scatter | see §6 |

Channels are bound by stable descriptor ID (for example `motec.SPEED`), never by label. A configured channel can be absent from the current session. The widget then shows “not in session” for that channel. It is never removed or replaced silently.

`validateConfig()` drops unknown keys and applies defaults. It rejects these values:
- channel IDs outside `[A-Za-z0-9_.:-]{1,128}`,
- non-finite or out-of-range numbers,
- text with control characters, or longer than its limit,
- unknown enum values,
- a min ≥ max pair.

Widget text is always rendered as text. No configuration value can inject HTML, CSS or script.

## 5. Layout schema and profiles (`layout/`)

**Schema v1.** A profile is `{schema: 1, id, name, builtin, variants}`. `variants` holds a `wide` and a `compact` variant, and optionally a `portrait` variant.
- Each variant is `{mode: fit|scroll, rows, widgets[], sidebar?}`.
- Each widget instance is `{id, type, version, x, y, w, h, config}` on a 12-column grid.

**Limits:**
- 64 rows, 32 widgets per variant.
- 20 profiles, 64-character names.
- 64 KiB per serialized profile, 2 MiB total.
- Config: nesting depth ≤ 4, ≤ 32 keys, strings ≤ 256 characters, arrays ≤ 16 items.
- `__proto__`, `prototype` and `constructor` keys are rejected.

**Breakpoints:**
- `portrait`: viewport width < 700 and height > width.
- `compact`: width < 1200.
- `wide`: everything else.

If there is no portrait variant, the compact variant is reflowed into a single column at runtime. The stored profile is not changed.

**Fit mode** divides the available height by `rows`. If a row would be shorter than 8 px, the grid falls back to scrolling.

**Sidebar (CR-006).** A variant may name its leftmost 1–6 columns as a collapsible `sidebar`. Every widget lies fully inside or fully outside it; validation, drag, keyboard moves (which jump across the edge) and “add widget” all keep that rule.
- **Wide screens.** The top bar's **Sidebar** button (keyboard and touch; `aria-expanded`) collapses the sidebar. Its widgets are removed and the remaining widgets use the full width on a grid of `12 − sidebar` columns, with no empty column. The other widgets stay mounted (keyed by id), so plot history, zoom, cursor, freeze and the session selection are unchanged.
- **Compact and portrait screens.** The remaining widgets always use the full width, and the button opens the sidebar widgets in a drawer. The drawer closes with **Close**, Escape, or when the window grows to wide.
- **Collapsed state.** Kept per profile in `simtel.prefs.v1` (`collapsedSidebars`, at most 50 IDs). It is never stored in the profile, so a view preference cannot change a layout.
- **Editing.** The editor always shows the full layout including the sidebar. The editor's **Sidebar** field sets or removes it, and refuses a width that would cut a widget.
- **Compatibility.** The field is optional within schema 1. Profiles without it render as before, and older builds ignore it.
- **Preset.** Analysis uses a 3-column sidebar (session catalog, data quality) on wide and compact screens.

**Edit mode (CR-007).** Each widget gets a bar above its content holding the move handle, the widget name and size, and the resize handle. It is 30 px high, or 44 px on touch (coarse-pointer) screens. The widget content starts below the bar, so handles never cover its title, values or badges.

**Collision policy.** A move or resize that would overlap another widget or leave the grid is rejected, the widget keeps its original position, and the editor says why. Placement is never resolved by pushing other widgets.

**Presets.** Drive, Engineer and Analysis are built from the same schema and registry. They are read-only:
- Editing a preset creates a user copy named “… custom”.
- “Reset” restores the preset geometry.

**Persistence** (browser `localStorage` only; nothing is written to the telemetry store):

| Key | Content |
|---|---|
| `simtel.profiles.v1` | all user profiles, one JSON document written atomically |
| `simtel.active.v1` | active profile ID |
| `simtel.recovery.v1` | a profile document that failed validation on load, kept for manual recovery/export |
| `simtel.prefs.v1` | display rate (30/60), safe palette, controls strip open, profiles with a collapsed sidebar |

**Loading.** Each profile is validated on load: the layout schema and, for every known widget, the registry's typed `validateConfig` (so a stored or imported layout cannot carry, e.g., an out-of-range segment count into a renderer). An invalid profile is skipped and moved to recovery, and the remaining profiles still load. Corrupt JSON falls back to the presets. A dangling active ID falls back to Drive. Skipped or unreadable data is appended to the recovery copy (bounded to 2 MiB), never silently dropped. If browser storage is unavailable (e.g. blocked), the Settings panel warns that layouts last only for the tab.

**Migration.** Schema 0 is migrated to schema 1. Any other schema version is rejected with a message.

**Export/import (P1, F213).** The format is `{format: "simtel-layout", version: 1, profile}`. Import runs the same validation and migration as loading. It never imports credentials, recordings or paths, because the schema has no such fields. Imported names are de-duplicated.

## 6. P1 vehicle views

### Tyres and suspension

Default channel bindings come from the MoTeC export names:
- `TYRE_PRESS_{LF,RF,LR,RR}`,
- `{L,C,R}_SURF_TEMP_{wheel}`,
- `SUS_TRAVEL_{wheel}`.

Every binding is configurable per wheel. Two caveats are shown in the widgets themselves:
- The wheel suffix and the L/C/R zone orientation are taken as exported. Whether “L” means the inside or outside of the tyre on each axle is not verified.
- Suspension travel uses the raw source sign convention.

No load, slip or contact-patch value is derived.

### G-G scatter

- **Axes.** Lateral acceleration on x, longitudinal on y, both in the source sign convention, which is labelled unverified.
- **Pairing.** Each valid lateral sample is paired with the nearest valid longitudinal sample within a configurable tolerance (default 25 ms, maximum 100 ms). Unpaired samples are dropped. Values are never interpolated or extrapolated, and each point uses its actual timestamp.
- **Units.** Values are never converted (SPEC-003B, ADR-0008 §4). With `unit_interpretation` (rule `acevo-motec-g-1`) both axes are labelled "g (inferred, export label m/s², unverified)"; otherwise "source unit … (unverified)". The SPEC-002 behaviour (dividing m/s² by 9.81) was removed because the export labels values in g as m/s2. The pair count is shown; channels with different source units are refused.

## 7. Privacy

Layouts contain only these fields:
- widget geometry,
- channel IDs,
- labels and display settings.

They never contain these:
- session IDs or file names,
- paths,
- credentials or pairing codes.

The CSRF token is held in memory only. The session cookie is HttpOnly and not readable by script.

## 8. Reference widgets (SPEC-003B candidate, ADR-0008)

Registry additions (no parallel dashboard; ordinary grid/editor/profile
widgets):

| Type | Version | Content |
|---|---|---|
| `reference.delta` | 2 | estimated elapsed-time delta of the primary reference (large) and the overlays (small), optional speed delta (km/h), the state in text next to the number, the reason when unavailable, the last finished interval's delta (marker-to-marker, unverified). The SPEC-002 v1 placeholder migrates to v2 on load |
| `reference.trace` | 1 | estimated delta or speed against reference distance for primary and overlays; current solid, primary dashed, overlays dotted / dash-dot / long dash with stable colours and legend; unavailable spans break the line, provisional spans are faint, revised spans are marked; optional reference-only lookahead (speed); hover readout |
| `reference.events` | 1 | offline comparison of one interval of the loaded session: events per matched anchor (`A<n>`, never corner names), segment times between matched pairs, significance caveat ("within estimated alignment uncertainty" below 2 × the heuristic scale), missing reasons; export of the versioned report and CSV files |
| `reference.select` | 1 | the shared selection (primary + up to three overlays), eligible and excluded references with reasons, the loaded session's intervals with class, reasons and boundary provenance, layout identity and duplicate family; operator-only actions (apply selection, create from a consistent interval, retire, layout assignment) with explicit confirmation |

Presentation rules live in one module (`web/src/lib/reference/format.ts`)
shared by the widgets: `Select a reference` without a selection (no
number); em dash plus reason when unavailable or incompatible; stale on
disconnect; `provisional` (muted, no direction); `Estimated · unverified
timing` for anchored estimates; lower-confidence labels for normalized and
distance-only estimates. Numbers are rounded to a resolution from the
heuristic time scale (0.1 s at sigma <= 0.05 s, 0.5 s at <= 0.25 s, 1 s at
<= 1 s, otherwise no number); the time scale is `h / max(v_ref, 5 m/s)`
with `v_ref` = current speed - speed delta. A direction ("slower/faster
than reference (estimated)") is stated only for anchored estimates whose
difference is at least twice the scale. Colour never carries a state
alone; no PB, valid-lap or Bridge-to-Gantry wording exists.

The comparison store (`stream/comparison.svelte.ts`) applies the protocol-2
ordering rules (`docs/PROTOCOL-003.md` §2-3): state, snapshot, frames,
revision-checked corrections, run boundaries; histories are bounded
(40,000 points per slot).

Units: acceleration channels are never converted by default (`m/s²` is
the first display unit); with `unit_interpretation` (rule
`acevo-motec-g-1`) values are shown as "g (inferred)" without conversion.
Channels flagged `all_zero_unavailable` show "not exported in this
session".

The **Compare** preset (wide, compact, portrait) holds selection and
evidence in the collapsible sidebar, the delta, both traces and the event
table. Drive keeps its delta tile and still fits 800×480 without
scrolling.

## 9. Track map (`track.map`, SPEC-003B CR-018, ADR-0010)

Category *Track*; in the Drive preset (landscape: 4 columns at the right
over the metrics and pedals; portrait: full width below the delta). Data:
the `track_state` message and position frames of the track-1 extension
(`docs/PROTOCOL-003.md` §7), kept in `stream/track.svelte.ts`:

- frames are accepted only for the current `track_state` epoch, session
  and geometry tag; a reset frame, a discontinuity, a stale or a missing
  sample breaks trails and interpolation;
- trails are bounded per vehicle (60 s, 1,200 points);
- markers are interpolated only between two continuous valid samples, one
  frame interval behind;
- stale markers (no sample for > 1 s) are hollow with a *stale* badge;
- the geometry is fetched once per content id (bounded cache of 4).

Options and states: `docs/TRACK-MAP.md`. The unavailable state is the
normal case for real MoTeC recordings. Test hooks on the widget root
(`data-own-xy`, `data-own-px`, `data-vehicles`, `data-cursor`) let the e2e
suite check positions against the documented transform.
