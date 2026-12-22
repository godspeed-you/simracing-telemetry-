# ADR-0014: Native live source, lifecycle and protocol additions (SPEC-005A)

Status: accepted for the SPEC-005A candidate, 2026-12-22. Amends
ADR-0003 (ordinary user process confirmed as the first topology) and
ADR-0004 (the hub gains a second source kind).

## Context

Until v0.0.3 the hub had exactly one source: the replay of a stored
session. `simtel serve --source acevo` adds a live source that exists
before the game runs, survives game restarts and may record raw data
while it feeds the dashboard. Acquisition must never wait for the disk, a
browser or the hub.

## Decisions

1. **Layers and threads** (each stage only pushes into a bounded
   structure and never waits for the next one):

   ```text
   acquisition thread  -- poll regions at the requested rate, read-only
        |  observation (region, capture time, bytes or state)
        +--> recorder queue (bounded) --> writer thread --> .straw (ADR-0013)
        |         full: observation not recorded, RecorderGap, counted
        +--> decoder (ADR-0012, inline, allocation-free per field)
                  |  source events
                  +--> event queue (bounded) --> hub pump thread --> hub
                            full: samples dropped, Gap{overflow}, counted
   ```

   The hub lock is taken only by the pump (to append samples) and by the
   60 Hz tick, as before; decoding happens before the lock.

2. **One process, ordinary user, read-only.** `OpenFileMappingW` with
   `FILE_MAP_READ` on the three names of the ledger and nothing else: no
   other simulator's names, no process access, no elevation, no service.
   The mapping names come from the ledger; a development option can
   replace the name prefix for tests with a synthetic producer and marks
   the source as synthetic.

3. **Source states** (`source.state` in the state message):
   `waiting` (no region ever opened), `live`, `paused`, `game_replay`,
   `stale` (regions readable, no producer update), `disconnected`
   (regions gone after having been open), `unsupported` (ADR-0012
   compatibility refusal; the reason is shown). `paused` and
   `game_replay` are reported only once the session-status field is
   validated; until then the state is `live` or `stale` and says so.

4. **Handle lifetime.** A mapping stays alive while any handle is open,
   so the reader would keep a dead game's memory readable forever. While
   a region is stale the reader closes and reopens it every 2 s; if the
   name no longer exists the region is gone (`disconnected`). Opening is
   retried once per second while waiting. A reopened region with a new
   size is a new observation stream (`RegionOpened`).

5. **Epochs.** Every transition into `live` from `waiting` or
   `disconnected`, every producer reset and every change of car, track
   or layout starts a new source epoch with a fresh schema and snapshot.
   Frames, snapshots and pending results of earlier epochs are discarded
   exactly as for replay discontinuities. Session time keeps counting
   from the start of acquisition; it is the capture time, not a game
   clock.

6. **Mapping onto the existing lifecycle** (so protocol 1 and 2 clients
   keep working): `waiting` -> `idle`; `live`, `stale`, `game_replay` ->
   `playing`; `paused` -> `paused`; `disconnected` -> `ended`;
   `unsupported` -> `error`. In live mode the hub advances the stream
   position with the monotonic clock between events, so a channel
   without new samples ages and is shown as stale by the existing
   client rule; nothing is re-sent as new.

7. **Protocol additions (no version bump; additive JSON only).**
   * `state.mode` is `"live"` for the native source (was always
     `"replay"`).
   * `state.source` (object, live only): `kind`, `state`, `detail`,
     `compat`, `abi`, `decoder`, `recording` (`off`, `on`, `stopped` and
     a reason), `synthetic`.
   * `schema.aliases` (object, optional): requested channel id ->
     channel index, for requested ids that are not channel ids of the
     session but resolve through a canonical role (below).
   * replay commands on a live source are rejected with reason
     `live_source`; `select` is rejected the same way.
   * capabilities: `source_modes` and `native_sources` list what the
     running server provides.
   Binary frames are unchanged.

8. **Channel resolution by canonical role.** A requested id resolves, in
   this order, to: a channel with that id; a channel whose canonical id
   equals the requested id; for the MoTeC export ids of `roles-1` and of
   the dashboard defaults, a channel with the corresponding canonical id.
   The table is `telemetry-server::roles` and versioned (`aliases-1`).
   Layouts and stored profiles are unchanged. A resolved channel keeps
   its own id, unit and quality flags; unit conversion stays at the view
   boundary.

9. **Recording while serving.** `--record DIR` writes one version-2 file
   per server run, with a size limit and a free-space floor. When either
   is reached, or a write fails, recording stops and says so in
   `state.source.recording`; the live view continues. Recordings are
   never deleted by the server.

10. **Not in the live path:** reference comparison and the track map.
    Their states say `unavailable` with the reason (native positions and
    timing are not validated; SPEC-005B). No synthetic fallback exists:
    without native data the widgets show the source state.

## Consequences

The server is no longer replay-only when started with `--source acevo`;
without the option nothing changes. A live session is not in the store:
its id is not listed in the catalog. Stored replay of the same data goes
through `simtel import FILE.straw` and the unchanged replay path.
