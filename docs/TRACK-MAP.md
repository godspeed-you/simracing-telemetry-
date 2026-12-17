# Track map (v0.0.3 candidate; ADR-0010)

The `track.map` widget shows the track geometry, the own vehicle and, where
the source provides them, opponents. It is part of the **Drive** preset
and can be added to any layout from the editor palette (category
*Track*).

## What you see with your current recordings

**Real MoTeC recordings show "Position data unavailable".** The exported
MoTeC channels contain no world coordinates and no verified track
position. The map does not derive positions from anything else:

- Dead reckoning from speed and yaw rate drifts by kilometres over a lap
  (SPEC-003A research), so it is not used.
- The integrated travelled distance and the curvature alignment of the
  reference comparison are estimates along a lap, not geographic
  positions; they are not drawn on a map.
- No track geometry of a real circuit is bundled or downloaded.

So the map stays explicitly unavailable for these recordings, and the
widget stays compact (you can resize or remove it in the editor).

## Seeing the map work: synthetic demonstration

```sh
# a synthetic multi-lap session with synthetic world coordinates, and the
# matching synthetic geometry (test data, not a real circuit)
mkdir -p "demo/Synthetic GT/Synthetic Circuit"
simtel synth-ld --profile laps --out "demo/Synthetic GT/Synthetic Circuit/laps.ld" --geometry-out demo/geometry.json
simtel import "demo/Synthetic GT/Synthetic Circuit/laps.ld" --layout-from-folder
simtel track import demo/geometry.json
simtel serve --session <session id printed by import> --autoplay
# optional: 19 synthetic opponents (synthetic sessions only)
simtel serve --session <id> --autoplay --synthetic-field 20
```

Everything synthetic is labelled **SYNTHETIC** in the widget. The
synthetic laps contain a respawn (a 400 m teleport) and a 3-second
position dropout in lap 2, so the map shows the stale state and never
connects positions across the jump.

## Widget options (editor → select the map)

| Option | Values | Notes |
|---|---|---|
| View | Full track, Follow own vehicle | also toggled with the **Full / Follow** button in the widget |
| Zoom | 1-20 | follow view; **+ / −** buttons in the widget |
| Orientation | Fixed (north up), Heading up | heading up only while the own heading is valid; otherwise north up with the note "heading unavailable" |
| Show opponents, labels | on/off | labels show racing positions where the source provides them |
| Marker size | 3-16 px | |
| Trails | Off, Own vehicle, All vehicles; 0-60 s | trails are bounded and break at every discontinuity |
| Show pit lane and other sections | on/off | open sections are never closed |
| Contrast | Normal, High | |

Clicking a point on the own vehicle's trail pins the plot cursor at that
time; hovering a time-series plot marks the own position at the cursor
time on the map (only where positions exist for that time).

## States

| State | Meaning |
|---|---|
| Live marker (filled) | the newest position sample is at most 1 s old |
| **stale** (hollow marker, badge) | no new position for more than 1 s (source dropout); never interpolated or extended |
| Position data unavailable | the session has no position source (all current real recordings) or no compatible geometry is stored |
| **partial** badge | the stored geometry covers only part of the layout |
| No session / Loading track… | nothing loaded yet / geometry being fetched |

Markers move smoothly between two valid consecutive samples. They are never
interpolated across a seek, a session or geometry change, a respawn or
teleport, a gap longer than 1 s, or a stale sample.

## Track geometry files

`simtel track import FILE` validates and stores a `simtel-geometry-1` JSON
file in `<store>/tracks/` (named by its SHA-256 content id; `simtel track
list` shows them). A geometry has:

- identity: simulator, track and layout slugs, display name, aliases
  (layouts such as Nordschleife Touristenfahrten, closed-circuit
  Nordschleife, GP and combined are different layouts);
- a coordinate system id, metres, axis and heading conventions;
- up to 16 sections (racing, pit, other; open or closed; 2-D points,
  optional original 3-D points), up to 64 markers (start/finish, timing
  lines, pit entry/exit);
- completeness and provenance (`verified`, `imported`, `learned`,
  `partial`, `synthetic`).

A geometry is used for a session only when its layout identity matches the
session's layout and its coordinate system matches the position source.
Limits: 8 MiB per file, 20,000 points per section, 60,000 in total, 64
files per store.

## Native integration (not in this version)

Positions from AC EVO need the native adapter (SPEC-005): the coordinate
fields, vehicle identification, axes, units, heading convention, layout
identity, update rate and respawn/pit/replay behaviour must be validated
on the installed game first. The provider interface for that, and for
learning geometry from driven laps, is in place
(`crates/telemetry-track`); no native position is shown today, and no
statement is made that the map supports AC EVO.

Future analytical overlays (delta, speed, brake/throttle, segment time,
balance, tyre maps) are defined as interfaces only.
