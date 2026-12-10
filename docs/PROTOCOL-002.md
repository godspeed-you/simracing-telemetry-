# Server protocol v1 (SPEC-002)

Status: implemented by `crates/telemetry-server`, together with the TypeScript
client in `web/src/lib/protocol/`. Rationale: ADR-0004. This document is
normative for both sides. The protocol version is independent of the store
format, the telemetry schema version and the release version.

## 1. Endpoints

One TCP port serves everything. API paths are prefixed `/api/v1/`. Every API
response is JSON, including errors:
`{"error":{"code":"...","message":"..."}}`. Errors never contain filesystem
paths or secrets.

| Method | Path | Access | Purpose |
|---|---|---|---|
| GET | `/api/v1/health` | anyone (Host check only) | `{"status":"ok"}`, nothing else |
| GET | `/api/v1/capabilities` | viewer | protocol versions, build ID, limits, mode, TLS, control policy, speeds, rates |
| GET | `/api/v1/auth/session` | anyone | `{authenticated, role, csrf?, expires_at_unix?, mode, control_enabled, pairing_required}` |
| POST | `/api/v1/auth/pair` | anyone (rate-limited) | body `{"code":"..."}` → cookie + `{role, csrf, expires_at_unix}` |
| POST | `/api/v1/auth/logout` | session | invalidates the session and its WebSockets |
| POST | `/api/v1/auth/revoke-all` | operator | invalidates every session except the caller's |
| GET | `/api/v1/sessions?offset=&limit=&q=&non_empty=` | viewer | paginated catalog (default 50, max 200) |
| GET | `/api/v1/sessions/{id}` | viewer | metadata: redacted identity, notes, laps, channel summary, overlap hint |
| GET | `/api/v1/sessions/{id}/channels` | viewer | channel descriptors (public subset, §4) |
| GET | `/api/v1/sessions/{id}/laps` | viewer | lap intervals, all with certainty |
| GET | `/api/v1/replay/state` | viewer | authoritative source state (same body as the WS `state` message) |
| POST | `/api/v1/replay/commands` | operator + `--browser-control` | replay command (§3) |
| GET | `/api/v1/diagnostics` | viewer | bounded counters (§6) |
| GET (WS) | `/api/v1/stream` | viewer | WebSocket stream (§2) |
| GET | `/`, `/index.html`, `/assets/*`, `/favicon.svg` | Host check | embedded frontend |

"Viewer" means: any request that passes the Host check in local mode, or a valid
session cookie in LAN mode. Operator is the role obtained with the operator
pairing code. Any path not listed is a 404 JSON error (for `/api/*`) or a plain 404.

**Request checks, in order:** connection cap → header timeout (10 s) → exact
`Host` (including port) against the allowed set → for `POST` and the WS
upgrade: `Origin` present and exactly equal to an allowed origin (for other
`GET`s, `Origin` must match if present) → body ≤ 64 KiB (checked from
`Content-Length` before reading, and enforced while reading) → for `POST`:
`Content-Type: application/json` → authentication → for cookie-authenticated
`POST` (all except `pair`): `X-Simtel-CSRF` equal to the session's CSRF token → role.

Status codes: 400 malformed, 401 `auth_required`/`session_expired`,
403 `forbidden_host`/`forbidden_origin`/`csrf`/`role`/`control_disabled`,
404 `not_found`, 409 `stale_epoch`/`wrong_session`, 413 `too_large`,
415 `content_type`, 429 `rate_limited`/`busy`, 503 `too_many_sessions`/`too_many_clients`.

## 2. WebSocket stream

Upgrade checks: Host, Origin and authentication as above. Limits: max 8
streaming clients (`--max-clients`, 1..=64). Client messages may be at most
64 KiB, and the server never sends a message larger than 1 MiB. Text
messages are UTF-8 JSON objects with a `type` field. Binary messages are
telemetry frames (§5).

### Handshake

1. The client sends `hello` within 5 s, otherwise the server closes with 4400:

   ```json
   {"type":"hello","protocols":[1],"rate_hz":60,"channels":["motec.SPEED","motec.THROTTLE"]}
   ```
   `channels` is optional: `null` subscribes to all channels, up to the
   256-channel cap. The list holds stable channel IDs, never display names, and
   is applied to every later schema. Unknown IDs are reported as `unavailable`
   in `schema`, not as an error. `rate_hz` is 30 or 60.
2. If no protocol is supported, the server sends
   `{"type":"error","code":"unsupported_protocol","supported":[1],"fatal":true}`
   and closes with 4406. The client must **not** retry automatically; it tells
   the user to reload the app.
3. The server then sends, in this order: `welcome`, `state`, `schema` (if a
   session is selected), `snapshot` (if a session is selected), and after that
   frames and other messages.

### Server → client text messages

| type | Fields | Reliable |
|---|---|---|
| `welcome` | `protocol`, `build_id`, `role`, `rate_hz`, `heartbeat_ms` (1000), `limits` `{max_channels, max_points_per_block, frame_queue, reliable_queue}` | yes |
| `state` | see §3 `SourceState` | yes |
| `schema` | `epoch`, `generation`, `session` (catalog item, §4), `channels` (descriptor list, §4), `subscribed` (indices in frame order), `unavailable` (requested IDs not in the session) | yes |
| `snapshot` | `epoch`, `position_ns`, `latest`: `[{"ch":3,"t_ns":..., "v":12.5, "validity":"valid"}]`, the most recent sample per subscribed channel (value `null` if invalid) | yes |
| `heartbeat` | `epoch`, `position_ns`, `frame_seq` (last frame for this client's rate), `server_us` (monotonic), `lifecycle` | yes (sent ≥ 1/s, also while paused or idle) |
| `pong` | `nonce`, `server_us` | yes |
| `error` | `code`, `message`, `fatal` | yes |
| `notice` | `code` (`slow_client_frames_dropped`, `session_revoked`, ...), `message` | yes |

The reliable queue holds 32 messages per client. If it is full, the client is
disconnected with close code **4408** (`slow_client`). The client must
reconnect and resynchronize. Reliable messages are never dropped silently.
A client whose socket accepts no data for 5 s (for example, one that stops
reading while the kernel buffers absorbed the backlog) is dropped without a
close frame and counted in `write_timeouts`.

### Client → server text messages

| type | Fields |
|---|---|
| `hello` | see above (only once) |
| `subscribe` | `channels`, optional `rate_hz`. The server answers with a fresh `schema` and `snapshot` for the current epoch. |
| `ping` | `nonce` (u32): used for clock-offset estimation and latency |

Unknown `type`, malformed JSON, binary messages from the client or oversize
messages: close 4400 (`bad_message`). The 64 KiB limit is enforced by the
transport (frame and message size) before a message is parsed.

**Incoming budget.** Each connection may send a burst of 32 tokens' worth of
messages, refilled at 16 tokens/s. A message costs one token per started
4 KiB (at least one); a `subscribe` costs at least four. When the budget is
exhausted the server stops reading from that connection until it has
refilled. Messages are then processed late, in order; none is dropped and the
connection is not closed. Outgoing data (frames, state, pongs) continues
meanwhile. The dashboard sends a ping every 5 s and a subscribe only when its
channel set changes, far below the budget.

### Close codes

4400 bad message, 4401 session expired/logged out/revoked, 4403 forbidden,
4406 unsupported protocol, 4408 slow client, 4429 too many clients,
1001 server shutdown.

After sending a Close frame, the server keeps reading (and discards what it
reads) until the client's Close reply or the end of the stream, for at most
1 s, and only then closes the TCP connection (closing handshake, RFC 6455
§7.1.1). Closing with unread client data would make the operating system
reset the connection, and a reset can discard the Close frame before the
client reads it. Clients should answer a Close frame promptly; browsers do.

### Reconnect (client rules)

Exponential backoff with full jitter, from 0.5 s up to a 15 s cap. Close codes
4401, 4403 and 4406 stop the automatic reconnect and show an action (pair
again, reload). After any reconnect the client clears its history buffers (or
keeps them behind an explicit gap marker), then applies the fresh `schema` and
`snapshot`.

## 3. Replay state and commands

`SourceState`:

```json
{"type":"state","lifecycle":"playing","generation":3,"epoch":7,
 "session_id":"s-8f5e94f2564d4b48","position_ns":123456789,"duration_ns":2293360000000,
 "speed":1.0,"mode":"replay","synthetic":false,
 "control":{"enabled":true,"operators":1},
 "last_command":{"id":"c-12","op":"seek","result":"applied"},"error":null}
```

`lifecycle`: `idle` (nothing selected), `loading`, `ready` (loaded, not
started), `playing`, `paused`, `seeking` (seek accepted, not yet applied),
`ended`, `error`. `mode` is always `replay` in SPEC-002. Connection state is a
client-side concept and separate from this.

`POST /api/v1/replay/commands`:

```json
{"id":"c-13","op":"seek","session_id":"s-8f5e94f2564d4b48","epoch":7,"position_ns":60000000000}
```

| op | Extra fields | Effect |
|---|---|---|
| `select` | `session_id` | stops the current source, loads the session (`loading` → `ready`), new generation and epoch |
| `play` | `session_id` | if `ready`/`ended`: starts the replay (new generation if it had ended); if `paused`: resumes |
| `pause` | `session_id`, `epoch` | `try_send(Pause)` |
| `resume` | `session_id`, `epoch` | `try_send(Resume)` |
| `seek` | `session_id`, `epoch`, `position_ns` (0 ≤ x ≤ duration) | `try_send(Seek)`; the epoch increments when the engine applies it |
| `speed` | `session_id`, `speed` ∈ {0.25, 0.5, 1, 2, 5, 10} | `try_send(SetSpeed)` |
| `restart` | `session_id`, `epoch` | seek to 0 and resume |
| `stop` | `session_id` | `cancel()` (bypasses saturated queues), joins the engine off the async workers, new generation and epoch, lifecycle `ready` |

`id` is client-chosen (1–64 chars `[A-Za-z0-9_-]`). Response:
`{"id":"c-13","result":"accepted"|"rejected","reason":null|"busy"|"stale_epoch"|"wrong_session"|"invalid"|"not_ready"|"source_ended"|"too_large","state":{...}}`.
`accepted` means queued to the engine. The authoritative effect arrives as a
`state` message. `select` and `stop` complete before the response returns
(`result: "applied"`). Numbers must be finite. `epoch` is required for
`pause`/`resume`/`seek`/`restart`, and a command carrying an epoch other than
the current one is rejected with `stale_epoch`. Commands are serialized
server-side and rate-limited to 20/s per session.

## 4. Catalog and channel descriptors

Catalog item:
`{id, status, synthetic, non_empty, car, layout, duration_ns, channel_count,
available_channels, laps, uncertain_laps, rates_hz:[20,60,100,200],
overlap:{status:"unknown"|"possible", with:[ids], rule}}`. It contains no file
names (they can embed recording dates) and no paths. `driver` and `comment`
are never sent.
`overlap.status = "possible"` only when another session has the same car and
the same first lap boundaries (`start_ns`, `end_ns` of lap 0, from existing LDX
metadata). Otherwise it is `"unknown"`. Nothing is merged or hidden (D2).

Channel descriptor (public subset of `ChannelDescriptor`):
`{index, id, name, source_unit, si_unit|null, unit_caveat|null, nominal_hz|null,
cadence:"uniform"|"irregular"|"unknown", scope, provenance:"measured"|"derived",
status:"available"|"unsupported", unsupported_reason?, canonical_id|null,
mapping_verified:false, quality:["unit_unknown", ...], sample_count, kind:"continuous"|"discrete"}`.
`kind` is `discrete` for channels whose values are steps (the source unit `no`,
or IDs in a fixed list: `motec.GEAR`, `motec.ABS`, `motec.TC`, `motec.DRS`,
`motec.LAP_BEACON`). Discrete channels are drawn as step traces and are never
interpolated.

## 5. Binary telemetry frame (message type 1)

Little-endian, no padding. Every field is validated before any allocation.

Header, 48 bytes:

| Offset | Type | Field |
|---|---|---|
| 0 | u8 | protocol version = 1 |
| 1 | u8 | message type = 1 |
| 2 | u16 | flags: bit 0 `DECIMATED` (some block is decimated); other bits 0 |
| 4 | u32 | total length in bytes, header included |
| 8 | u32 | epoch |
| 12 | u16 | rate_hz (30 or 60) |
| 14 | u16 | block count *B* (≤ 256) |
| 16 | u64 | frame sequence for this rate stream (starts at 1, +1 per flush, never reused within a server run) |
| 24 | i64 | source position (ns) at flush |
| 32 | u64 | server monotonic time at flush (µs since server start) |
| 40 | u64 | server monotonic time at ingest of the oldest sample in the frame (µs), 0 if none |

Then *B* blocks, each a 12-byte header followed by *n* samples:

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | channel index (an index from the current `schema`) |
| 4 | u16 | sample count *n* (1..=64) |
| 6 | u8 | block flags: bit 0 `DECIMATED`; other bits 0 |
| 7 | u8 | reserved, 0 |
| 8 | u32 | represented samples *r* ≥ *n* (number of source samples and markers this block stands for) |

Sample, 17 bytes: `i64 t_ns` (session time; non-decreasing within a block),
`f64 value`, `u8 validity` (0 valid, 1 invalid, 2 stale, 3 gap marker).
`value` is finite for validity 0 and 2, and the canonical quiet NaN
(`0x7FF8000000000000`) for 1 and 3. A gap marker at `t_ns` means: do not
connect the samples before and after it. It is inserted for `Gap` and
`Disconnected` source events and for display-frame loss.

Decoders reject: wrong version or type, a length that differs from the
received size or exceeds 1 MiB, *B* > 256, a block that runs past the end, *n*
= 0 or > 64, *r* < *n*, a channel index outside the schema, a decreasing
`t_ns`, validity > 3, a non-finite value for a valid sample, nonzero reserved
bits, or trailing bytes. A frame whose epoch differs from the client's current
epoch is ignored, not treated as an error. A sequence jump (> previous + 1)
means that frames were replaced in this client's slot: the client inserts a gap
marker on every channel and counts the jump.

**Decimation.** A block is never larger than *K* = 16 samples. If more than
*K* samples arrived for a channel within one frame period, the block contains
real samples only, ordered by time, flagged `DECIMATED`, with *r* holding the
true count:

- The samples are split into runs of drawable samples (valid, stale) and runs
  of markers (invalid, gap).
- Every marker run keeps its first and last marker, so the client always
  breaks the line there and sees the extent of the invalid/gap region.
- Every drawable run keeps its first and last sample and, as the budget
  allows, the minimum and maximum of equal buckets inside it.
- If even that exceeds *K* (e.g. rapidly alternating valid/invalid samples at
  10x), the shortest drawable run lying between two marker runs is dropped
  and the three runs become one marker span, from its first to its last
  marker. Valid display data is lost (and flagged), but a line is never drawn
  across an invalid sample or gap.

Values are never interpolated, averaged or extrapolated. Golden vectors:
`crates/telemetry-server/testdata/protocol-v1-vectors.json`, used by the Rust
and TypeScript tests.

## 6. Diagnostics

`GET /api/v1/diagnostics` (all values are bounded counters or gauges):
`source` (lifecycle, generation, epoch, position, session), `samples_in`,
`frames` per rate (30/60), `decimated_blocks`, `channels` (nominal and
observed rate of up to 256 channels: samples per source second over the last
5 source seconds), `clients` (per client: role, rate, subscribed channels,
frames sent, frames replaced, reliable high-water, connected seconds),
`client_limit`, `clients_rejected`, `slow_disconnects` (reliable queue full,
close 4408), `write_timeouts` (a socket write blocked for 5 s; the client is
dropped without a close frame), `incoming_throttled` (times a connection's
incoming budget ran out and reading paused), `control_rejects` (`busy`, `stale_epoch`,
`other`), `source_reconnects`, `stop_timeouts`, `pairing_failures`,
`auth_sessions`, `last_frame_age_ms`, `process` (`rss_bytes`, `cpu_seconds`;
Linux `/proc/self`, `null` elsewhere). Nothing is logged per frame.

## 7. Limits and memory bound

| Limit | Default | Flag | Allowed |
|---|---|---|---|
| streaming clients | 8 | `--max-clients` | 1..=64 |
| channels per subscription | 256 | `--max-channels` | 1..=256 |
| JSON body / client WS message | 64 KiB | — | fixed |
| client WS message budget | burst 32, 16/s | — | fixed (see §2) |
| server WS message | 1 MiB | — | fixed |
| replaceable frame slot | 2 | — | fixed |
| reliable queue | 32 | — | fixed |
| concurrent HTTP connections | 64 | `--max-connections` | 4..=1024 |
| sessions (pairing) | 32 | — | fixed |
| session samples loaded | 200 M | `--max-session-samples` | 1..=1e9 |
| catalog page | 50 | `limit` | 1..=200 |

Hub memory beyond the loaded session: accumulators
`2 rates × C channels × 64 samples × 24 B`. Frames are shared by all clients,
and each holds at most `256 × (12 + 16 × 17) B ≈ 73 KiB`. Per client:
2 frame pointers + 32 shared reliable messages + one encode buffer ≤ 73 KiB.
With C = 84 and 8 clients that adds up to < 2 MiB plus the session itself. The
loaded session is `Σ samples × scalar width` + timestamps (uniform timestamps
are computed, not stored).
