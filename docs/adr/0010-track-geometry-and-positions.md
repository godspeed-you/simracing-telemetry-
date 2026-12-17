# ADR-0010: Track geometry, vehicle positions and the track map (CR-018)

Status: accepted for the SPEC-003B final phase, 2026-12-17. Extends
ADR-0007 (protocol v2) with an opt-in position stream; extends ADR-0008
(widgets) with `track.map`. Normative wire format: `docs/PROTOCOL-003.md`
§7; user documentation: `docs/TRACK-MAP.md`.

## Context

A track map is a standard part of the driving dashboard. The production
MoTeC recordings contain no world coordinates and no verified track
position; SPEC-003A showed that dead reckoning from speed and yaw rate
drifts by kilometres, and curvature alignment yields an estimated
distance, not a position. Native AC EVO coordinates are not validated
(SPEC-005). The subsystem must therefore be complete and testable now
with explicitly synthetic data, honest about unavailability on real data,
and ready for future native providers without a frontend redesign.

## Decisions

### 1. Separate concepts

1. **Track and layout identity** (`TrackIdentity`): simulator, canonical
   track, canonical layout (SPEC-003 layout slugs; Nordschleife
   Touristenfahrten, closed-circuit Nordschleife, GP and combined layouts
   are different layouts), display name, aliases.
2. **Static geometry** (`Geometry`, format `simtel-geometry-1`): identity,
   coordinate system, units, sections, markers, bounds, provenance and
   quality; content id = SHA-256 of the canonical encoding.
3. **Dynamic positions** (`PositionFrame`): per vehicle, with explicit
   validity, freshness, discontinuity and provenance.
4. **Quality and provenance** on both: `verified`, `imported`, `learned`,
   `partial`, `synthetic`. Nothing is called verified without independent
   evidence; no current source is.
5. **Overlays** (future): Delta, Speed, Brake/Throttle, Segment Time,
   Balance, Tyre maps as interfaces only, each carrying the quality of its
   data. None is implemented in v0.0.3.

### 2. Geometry model (crate `telemetry-track`, pure)

* Coordinate system: an id string (e.g. `simtel-synthetic-xy-1`), axes
  description, unit `m`, handedness, heading convention. No assumption
  about AC EVO axes, units or heading is encoded anywhere.
* Sections (<= 16): id, kind (`racing`, `pit`, `other`), `closed` flag,
  2-D projected points (<= 20,000 per section, <= 60,000 total), optional
  original 3-D points. An open section is never closed implicitly;
  sections are never joined.
* Markers (<= 64): start/finish, timing lines, pit entry/exit, each a
  segment in map coordinates.
* Bounds are computed, not trusted. Loading validates finiteness, limits
  and references; the JSON file is limited to 8 MiB.
* Stored locally under `<store>/tracks/<id>.json` via
  `simtel track import FILE` (validated, written atomically); no
  proprietary asset is bundled and nothing is downloaded.

### 3. Position model

* Up to 60 vehicles per frame; vehicle id 0-254; own vehicle flagged.
* Per vehicle: map x/y (f32, metres in the geometry's coordinate system),
  optional heading (rad), optional normalized progress (0-1), optional
  racing position, optional pit state, sample age, flags `valid`, `stale`,
  `discontinuity`. Missing values are flags, never zero coordinates.
* Frame: session, epoch, replay time, geometry tag, sequence.
* A position is **stale** when its newest source sample is older than 1 s
  at the frame time; stale markers are drawn hollow and never interpolated.
* **Discontinuity**: the first frame of an epoch, a session or geometry
  change, a source gap > 1 s, or a jump larger than physically plausible
  (> 120 m/s times the elapsed time plus 25 m). Clients never interpolate
  or draw a trail across a discontinuity.

### 4. Providers

* `GeometryProvider`: local store files; synthetic generator (tests,
  `simtel synth-ld --geometry-out`); future learned geometry (interface
  only: partial sections, discontinuities, simplification, provenance,
  versioning).
* `PositionProvider`: world-coordinate channels of a session, mapped by an
  explicit per-source table (channel ids → x, y, z, heading, progress,
  coordinate system). Only the synthetic table exists now: synthetic
  sessions (`synthetic = true` in the catalog) with the `SIM_POS_X`,
  `SIM_POS_Y`, `SIM_HEADING` channels in `simtel-synthetic-xy-1`. A
  development/benchmark field generator (`simtel serve
  --synthetic-field N`) adds N-1 synthetic opponents, only on synthetic
  sessions with synthetic geometry.
* Normalized progress is drawn on a geometry only through a validated
  progress-to-geometry mapping; none exists yet, so progress alone gives
  no marker.
* Real MoTeC sessions have no provider: the map state is `unavailable`
  with reason `no_position_source` ("This recording contains no world
  coordinates or verified track-position channel"). Speed/yaw dead
  reckoning, integrated distance and curvature alignment are never used as
  positions.

### 5. Transport (protocol v2 extension `track-1`)

* Opt-in, v2 only: `hello`/`subscribe` field `positions: true` and
  optional `positions_hz` (10 or 20, default 20). On v1 the field is
  rejected (`bad_message`); clients that do not opt in never receive the
  new messages.
* Reliable `track_state` (epoch, status `available`/`unavailable`,
  reason, geometry descriptor without points, source descriptor) is sent
  before any position frame of an epoch, on opt-in, on every epoch, session
  or geometry change, and on reconnect, together with the current position
  frame (no history replay).
* Geometry points are fetched once per geometry id with
  `GET /api/v2/track/geometry/{id}` (viewer access, immutable, cached by
  the browser by id).
* Position frames: binary message type 3 (36-byte header, 24 bytes per
  vehicle, <= 1,476 bytes), produced at the requested rate from replay
  time with the latest source sample at or before that time (no future
  sample), delivered through a separate replaceable slot of one frame per
  client (slow clients lose old positions, never reliable messages).

### 6. Widget and dashboards

`track.map` in the generic registry: full-track or player-centred view,
zoom, fixed or heading-relative orientation (only with a valid heading;
otherwise fixed with a note), opponents, marker size, labels, bounded
trails (<= 60 s, <= 1,200 points per vehicle), section visibility,
contrast. Canvas rendering; geometry cached per id. Interpolation only
between two valid, non-stale samples of the same vehicle, epoch and
geometry with no discontinuity. The Drive preset includes the map; the
unavailable state is compact. Graph and map cursors are linked through a
shared replay-time cursor only where positions exist for that time.

## Alternatives considered

* Speed/yaw dead reckoning for real sessions: rejected by SPEC-003A
  (kilometre drift).
* Positions inside telemetry frames: would resend per-vehicle data at the
  telemetry rate and mix provenance; rejected.
* A protocol v3: unnecessary; an explicit opt-in inside v2 keeps v1 and
  existing v2 clients unchanged.
* SVG rendering: simpler hit-testing, but 60 markers with trails at 60 FPS
  favour one canvas.

## Consequences

The map works end to end on synthetic data and says "unavailable" on the
real corpus. Native AC EVO (`car_coordinates`, `npos`, vehicle ids, axes,
units, heading) and learned geometry are SPEC-005 investigation targets
that plug into the provider interfaces.
