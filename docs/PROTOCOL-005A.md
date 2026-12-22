# Protocol additions for the live source (SPEC-005A)

No new protocol version: protocols 1 and 2 (`docs/PROTOCOL-002.md`,
`docs/PROTOCOL-003.md`) are unchanged on the wire for replay. A server
started with `--source acevo` adds the following JSON fields and values
(ADR-0014 §7). Binary frames are identical. Clients that ignore unknown
JSON fields keep working; a client that treats `mode` as always `replay`
shows live data as a playing replay without transport.

## `state`

```json
{ "type": "state", "mode": "live", "lifecycle": "playing", "epoch": 3,
  "session_id": "s-…", "position_ns": 81234000000, "duration_ns": 81234000000,
  "speed": 1.0, "synthetic": false, "source_connected": true,
  "source": { "kind": "acevo", "state": "live", "detail": "…",
              "compat": "supported", "abi": "acevo-shm-1.0/ledger-…",
              "decoder": "acevo-decoder-1", "recording": "on", "synthetic": false },
  "control": { … }, "last_command": null, "error": null }
```

* `mode`: `"live"` (replay servers send `"replay"` as before).
* `source` exists only in live mode. `state` is one of `waiting`, `live`,
  `paused`, `game_replay`, `stale`, `disconnected`, `unsupported`.
  `recording` is `off`, `on` or `stopped: <reason>`.
* `lifecycle` keeps its existing values: `waiting` → `idle`;
  `live`/`stale`/`game_replay` → `playing`; `paused` → `paused`;
  `disconnected` → `ended` (or `idle` before any session);
  `unsupported` → `error` with the reason in `error`.
* `duration_ns` equals `position_ns` (a live stream has no end).
  `position_ns` is capture time since acquisition started and advances
  with the server clock between samples, so clients age silent channels
  with their existing stale rule.
* `session_id` names the live session of the current epoch. It is not in
  the catalog: `/api/v1/sessions/{id}` answers 404 for it.

## `schema`

`aliases` (optional object): requested channel id → channel index, for
requested ids that are not channel ids of the session but resolve through
a canonical role (`aliases-1`): the id itself if it is a canonical id, or
the canonical id of a known MoTeC export id. Resolved channels are
subscribed; unresolved ids are listed in `unavailable` as before. The
channel descriptors are unchanged (own id, unit, `canonical_id`,
`mapping_verified`, quality flags). `session.status` is `"live"`.

## Commands

`POST /api/v1/replay/commands` on a live server answers `409` with
`"result":"rejected","reason":"live_source"` for every operation.

## Capabilities

`source_modes` is `["live"]` and `native_sources` is `["acevo"]` on a live
server (`["replay"]` and `[]` otherwise). `aliases` names the alias table
version.

## Comparison and positions (protocol 2)

A live session has no comparison (`comparison_state.status` =
`inactive`) and no positions (`track_state.status` = `unavailable` with a
reason). Both arrive as usual so clients show the reason.

## Diagnostics

`GET /api/v1/diagnostics` contains `live` (null for replay); see
`docs/NATIVE-SOURCE.md` §7.
