# ADR-0008: Reference widgets, comparison preset, profile compatibility and G-G units (SPEC-003B)

Status: accepted for SPEC-003B implementation, 2026-12-11. Extends
ADR-0004 and `docs/WIDGETS-002.md`; UI contract
`docs/design/REFERENCE-DASHBOARD-003.md`.

## Decisions

### 1. Registry additions (no parallel dashboard)

The four reference widgets are ordinary entries of the typed registry and
use the existing grid, editor (drag handle, resize, keyboard, touch) and
profile persistence:

| Type | Version | Notes |
|---|---|---|
| `reference.delta` | 2 | replaces the v1 placeholder; estimated delta + speed delta, state, method, heuristic scale; opt-in on Drive |
| `reference.trace` | 1 | 1–4 channels against reference distance; current solid, primary dashed, overlays dotted/dash-dot with stable colours; shared cursor; gaps and revisions visible; optional lookahead within reference coverage |
| `reference.events` | 1 | matched segment metrics and event differences with significance caveat; scrolls inside the widget |
| `reference.select` | 1 | primary/overlays, interval evidence, exclusion reasons, operator actions |

### 2. Profile compatibility

* The layout schema stays `1`. Widget-level migration: a stored
  `reference.delta` v1 instance becomes v2 with default config (shows
  "Select a reference"); unknown future versions stay "unsupported"
  tiles as today. Profiles without reference widgets are unchanged
  byte-for-byte after load/save.
* A new built-in preset **Compare** (Analysis-style workspace with
  select, trace, events and delta) is editable like every preset.
  Drive keeps its delta tile and still fits 800×480 without scrolling.
* Overlay visibility and trace channel choice are widget config
  (browser-local). The shared selection is never stored in a profile.

### 3. Presentation rules

The states and text of `REFERENCE-DASHBOARD-003.md` are implemented as
a single formatter module shared by widgets and export
(`web/src/lib/reference/format.ts`): unselected, incompatible/unavailable
(em dash + reason), provisional (muted, label, no direction), anchored
estimate ("Estimated · unverified timing"), normalized/distance-only
(lower-confidence label), stale on disconnect. Colour is never the only
carrier: every state has text and a line pattern. No PB, valid-lap or
Bridge-to-Gantry label exists anywhere in the UI.

### 4. G-G unit correction

* The server adds `unit_interpretation` to channel descriptors when an
  explicit rule applies. Rule `acevo-motec-g-1`: channel IDs
  `motec.G_LAT`/`motec.G_LON` with source unit `m/s2` **and** the session
  simulator asserted as Assetto Corsa EVO → `{unit: "g", status:
  "inferred", rule, evidence}`. Raw values and the source unit are
  unchanged.
* G-G shows the inferred interpretation as "g (inferred, export label
  m/s², unverified)" without numeric conversion. Without a rule it plots
  raw source values labelled "source unit m/s² (unverified)" and never
  converts to g. The previous behaviour (dividing source values by
  9.81) is removed. Other widgets show the source unit with the same
  caveat.
* Tyre surface temperatures that are all-zero within a session of the
  affected source are flagged `all_zero_unavailable` per channel by the
  server (not a global rule) and shown as unavailable; ABS/TC remain
  "intervention flag (inferred)", never settings.

## Consequences

Existing dashboards load unchanged; users opt in to reference widgets.
Screenshot evidence uses deterministic synthetic sessions only.
