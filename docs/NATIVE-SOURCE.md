# Native AC EVO source: architecture, lifecycle, operation (SPEC-005A)

Status: v0.0.4 candidate. The decoder and its ledger are validated on the
owner's real captures of game build 0.10.2 (`docs/ACEVO-ABI.md`); the
acquisition, recording and live path are tested with a synthetic game on
Linux and (CI) Windows. **The candidate itself has not run against the
real game yet**: the rig evidence is tracked in
`docs/evidence/SPEC-005A.md`.
Decisions: ADR-0012, ADR-0013, ADR-0014. ABI: `docs/ACEVO-ABI.md`.

## 1. What it is

`simtel serve --source acevo` shows live telemetry of a running Assetto
Corsa EVO in the existing dashboard and can record the raw data at the
same time. One ordinary user process; no service, no installer, no
administrator rights, no change to the game, its files or the firewall.

```text
 AC EVO (writes 3 named mappings)
        |  read-only views
 acquisition thread ---- observation ---> recorder queue (2048) -> writer thread -> .straw
        |                                   full: RecorderGap, counted
        +-- decoder (ledger, policy) --> event queue (4096) -> hub pump -> hub -> WebSocket clients
                                           full: samples dropped, Gap{overflow}, counted
```

* **Acquisition** (`telemetry-acevo::acquire`) polls each region at the
  requested rate (default 200 Hz), copies it, classifies the copy with the
  update counter, compares it with the previous copy and hands it to its
  sinks. It never waits for the disk, the hub or a browser.
* **Decoder** (`decode`) is the same pure state machine for live data and
  for recordings; it produces samples, epochs and source states.
* **Recorder** (`capture`) writes format version 2 through a bounded
  queue; when the queue is full or the disk stalls, the loss is counted
  and written into the file, and closing is bounded (3 s).
* **Hub**: the live source replaces the replay; clients, pairing, roles,
  CSRF, LAN policy, frame format and slow-client handling are unchanged.
  The hub lock is never held while decoding.

## 2. Source states

Shown in the top bar and in `state.source.state`:

| State | Meaning | Dashboard |
|---|---|---|
| `waiting` | no region seen yet, or the game runs without a loaded session | banner; values `—` "waiting for game" |
| `live` | new physics data arrives | values current |
| `stale` | regions readable, no new physics update for 0.5 s (pause, menu, frozen game, respawn transition) | values age and are marked stale by the existing rule |
| `paused`, `game_replay` | reserved: reported only once the session-status field is validated | — |
| `disconnected` | the regions disappeared after having been readable | banner; last values held and labelled "game disconnected" |
| `unsupported` | interface version or game build not accepted (ADR-0012 §4) | red banner with the reason; no data |

Nothing is ever re-sent as new, and there is no synthetic fallback: without
native data the widgets show the state. The track map and the reference
comparison are `unavailable` for the live source in this version.

## 3. Lifecycle details

* The server may start before the game. Missing regions are retried once
  per second.
* A mapping stays alive while any handle is open, so a reader would keep a
  dead game's memory readable forever. A region whose bytes did not change
  for 2 s is closed and reopened every 2 s; if the name is gone the region
  is reported unavailable. The static region therefore is reopened
  routinely; that is silent while it succeeds.
* **Other readers.** If another program holds the same mappings open
  (a second `simtel`, or another telemetry tool), they do not disappear
  when the game exits. The source then stays `stale` instead of becoming
  `disconnected`, and continues when a new game instance writes into the
  same mappings. Both states mean the same for the dashboard: nothing
  shown is current.
* Only an advanced update counter makes a physics observation new. At a
  respawn the game stops the counter, zero-fills the region and ramps
  some values; none of that is decoded, and the source shows `stale` for
  those one to four seconds.
* A session starts when the static, graphics and physics regions carry
  session data. The car model text of the graphics region is waited for
  up to 2 s; if it never becomes readable the session starts with an
  unknown car (a later readable text starts one new epoch).
* A new **epoch** (fresh schema and snapshot, all buffers of the old epoch
  discarded) starts when the source becomes live after `waiting` or
  `disconnected`, when the producer's counter restarts, and when car,
  track, layout or build change.
* Session time is the capture time since acquisition started (a monotonic
  clock), not a game clock.
* Shutdown (Ctrl-C) stops acquisition, ends the recording with an `End`
  frame and closes clients, each step bounded.

## 4. Recording while serving

`--record DIR` creates `acevo-<UTC date>-<time>.straw` (one per run).
Identical consecutive observations are stored as markers (lossless).
Recording stops, and the top bar shows `REC stopped`, when the file
reaches `--record-max-mib` (default 4096), when less than 2 GiB are free,
or on a write error; the live view continues. Files are never deleted or
overwritten by the server. Check a file with `simtel raw-inspect`.

Rough size (synthetic, 200 Hz, dedup): about 70 kB/s, i.e. about 250 MB
per hour; real data compresses differently and must be measured.

## 5. Channels and the existing dashboard

Native channels are `acevo.<name>` with their own units and quality
flags: speed, engine speed, gear, throttle, brake, lateral and
longitudinal acceleration, fuel, TC and ABS intervening, four tyre
pressures, tyre air temperatures, suspension travels and slip ratios
(all from the physics region, at the polling rate), the front brake bias
(from the graphics region, at about 60 Hz) and the normalized steering
input. Layouts and stored profiles keep naming the MoTeC export ids
(`motec.SPEED`, ...); the server resolves a requested id to the channel
with the corresponding canonical id (`aliases-1`, ADR-0014 §8). A widget
whose channel has no native counterpart (steering angle, tyre surface
temperatures, yaw rate, ...) shows "not in session". Gear is shown as
R/N/1..; channels whose mapping the ledger does not call verified keep an
"unverified" note.

## 6. Security and privacy

* Read-only: `OpenFileMappingW(FILE_MAP_READ)` and `MapViewOfFile` on the
  three names of the ledger; volatile reads; no write, no injection, no
  hooks, no process access, no scanning of other names.
* The shared memory contains the player's name and vehicle identifiers.
  The ledger marks them `personal`; the decoder never reads them; the API,
  the stream, diagnostics and logs contain no raw region bytes. **Raw
  recordings do contain them**: keep them local.
* The network surface is unchanged from v0.0.3 (`docs/OPERATIONS.md`):
  loopback by default, LAN only with `--lan` on a private address, PIN
  pairing, no browser endpoint that controls the game or the recorder.
* Replay commands are rejected on a live server (`live_source`).
* Raw files are untrusted input for the reader: bounded header, frame and
  total sizes, checksums, no allocation from unverified lengths beyond
  the limits.

## 7. Diagnostics

`GET /api/v1/diagnostics` gains a `live` object: state, compatibility,
requested rate, acquisition counters (ticks, overruns, opens, tick
interval p50/p95/p99/max of the last 4096 ticks), decoder counters
(unique observations, duplicates, skipped producer updates, resets,
zero-filled or short observations, invalid samples, stale periods), event
queue drops and the recorder's frames, bytes, losses and queue high-water
mark. No raw bytes, no paths, no names.

## 8. Development and CI: the synthetic game

`--acevo-synthetic "start=S,pause=A-B,exit=S,restart=S,build=X"` (hidden
option of `serve` and `raw-record`) replaces AC EVO by a synthetic
producer: on Windows through real named mappings under a non-game name
prefix, elsewhere in process. Everything it yields is marked synthetic in
the session, the state and the top bar. It exists to test the live path
without the game; it is not evidence about the game.

## 9. Not in this version

Native track map and positions, lap times, personal bests,
Bridge-to-Gantry, reference comparison on live data (SPEC-005B); Windows
autostart or service, tablet and WLAN acceptance, gaming-performance
acceptance (SPEC-005C); coaching and setup recommendations (SPEC-004A/B).
