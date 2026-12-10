# ADR-0004: Telemetry server, LAN security, widget profiles and embedded frontend (SPEC-002)

Status: accepted for implementation of SPEC-002 revision 2, 2026-12-10. It refines
ADR-0002, which covers storage and transport. The wire format is specified in
`docs/PROTOCOL-002.md`. Widgets and profiles are covered in `docs/WIDGETS-002.md`.

## Context

SPEC-002 adds a long-running server process that serves a dashboard. The
dashboard runs in a browser on the same host or on a tablet on the LAN, and it
shows replayed MoTeC sessions. SPEC-001 provides the contracts the server
builds on: a store with per-operation write locks and read-only handles (CR-001),
and a replay engine with a bounded control queue and an out-of-band cancel
(CR-002). The constraints document
(`docs/SPEC-002-003-CONSTRAINTS.md`, D1–D9 and S1–S7) applies in full.

## Decisions

### 1. Crate and runtime

* A new crate, `telemetry-server`, owns HTTP, WebSocket, TLS, the source hub,
  auth and the embedded assets. `telemetry-core`, `telemetry-storage` and
  `telemetry-replay` get **no** HTTP, browser or async dependencies.
* The stack is Tokio (multi-thread runtime, 2 worker threads by default),
  Axum 0.8 for routing and WebSocket upgrades, and hyper-util for the
  connection loop. The server runs its own accept loop, so it can enforce a
  connection cap, a header-read timeout and optional TLS before any request
  reaches the router.
* TLS is built in and optional: `--tls-cert`/`--tls-key` take PEM files, via
  rustls with the `ring` provider. This adds the **ISC** license (rustls-webpki,
  ring) to the cargo-deny allow list. ISC is permissive, OSI-approved and
  compatible with Apache-2.0. The rationale is recorded in
  `docs/DEPENDENCIES.md`. There is no automatic certificate generation, ACME or
  reverse-proxy trust: `Forwarded`/`X-Forwarded-*` headers are ignored.
* `simtel serve` is a subcommand of the single `simtel` executable (ADR-0003).

### 2. Source orchestration (one shared source, isolated clients)

* The **hub** owns at most one active replay, of one loaded session. Clients
  only subscribe; they never own an engine.
* A dedicated OS thread (the *source pump*) drains `ReplayHandle::next_event`
  into bounded per-channel accumulators. Holding the hub lock only appends to
  those accumulators, so the pump never waits for a client. The replay engine's
  own output queue therefore stays drained, and a slow browser cannot apply
  backpressure to the replay (S6).
* A Tokio interval *tick task* runs at 60 Hz. On every tick it flushes the
  60 Hz accumulator into an immutable `Arc<HubFrame>`, and on every second tick
  it flushes the 30 Hz accumulator. Every frame is pushed into the
  **replaceable slot** of each client that uses that rate (capacity 2; the
  oldest frame is replaced and counted). Each client's writer task encodes only
  that client's subscribed channels.
* Reliable messages go through a separate bounded per-client queue (capacity 32):
  state, schema, snapshot, errors and heartbeats. If a push into it fails, the
  hub disconnects that client with close code 4408 ("slow client, resync"). It
  never drops a reliable message silently.
* **Epoch and generation.** `generation` increments whenever the source is
  replaced: select, play after stop, or stop. `epoch` increments at every
  discontinuity: a generation change, an applied seek (`Seeked`), a restart, a
  reconnect `Header`, or a loop. The pump does this under the hub lock in four
  steps: (a) clear the accumulators and every client's frame slot, (b) increment
  the epoch, (c) enqueue `state` (and `schema` if it changed) into every
  reliable queue, (d) only then accept samples of the new epoch. Each writer
  drains its reliable queue before frames, so a client always receives the new
  `state`/`schema` before any frame of the new epoch. Clients also drop frames
  whose epoch does not match the epoch they currently hold.
* **Controls (S4/S5).** HTTP commands are serialized by one async mutex. They
  validate role, CSRF, session ID, epoch, position and speed, and call
  `ReplayController::try_send` only. A `ControlError::Full` answer becomes
  `rejected: busy` (HTTP 429), and `Closed` becomes `rejected: source_ended`.
  Seeks are not coalesced: the UI sends one seek, when the slider is released.
  Stop, source switch and shutdown use `cancel()`, which works even when the
  queues are saturated. The engine thread is joined on a blocking worker with a
  bounded wait (5 s), and a timeout is reported. Session loads run on a
  blocking worker behind a single-permit semaphore. A second load attempt
  while one is running is rejected as `busy`, so at most one session is held in
  memory.
* **Storage (S1–S3, S7).** The server opens only `Store::open_read_only`, takes
  no write lock and does not import over the network. The catalog cache is
  invalidated when `PRAGMA data_version` changes, so a CLI import becomes
  visible without a restart.

### 3. Transport

* JSON text messages carry control, status, schema, snapshot and heartbeat.
  Binary little-endian frames carry samples. Both are versioned independently
  of the store format (protocol version 1).
* Display decimation happens only in the hub's accumulators (D4). If a channel
  has more than *K* = 16 samples within one frame period, the frame carries a
  subset of actual samples: per run of drawable samples its first and last
  sample and per-bucket minimum and maximum; per run of invalid/gap markers its
  first and last marker. When over budget, valid samples between markers are
  dropped rather than bridged (`docs/PROTOCOL-002.md` §5). Each one keeps its own
  timestamp, and the block carries the number of samples it represents. No
  values are interpolated or invented. A sample that is held by a numeric
  widget across display frames is never re-sent as a new measurement.

### 4. Auth and operating modes (SPEC-002 §5)

* **Local mode (default).** Bind `127.0.0.1:8080`. Read-only viewing works
  without login, under exact Host/Origin checks (`127.0.0.1:PORT` and
  `localhost:PORT`; `[::1]:PORT` only when bound to `::1`).
* **LAN mode** (`--lan`) requires an explicit non-loopback `--bind` address, at
  least one `--allowed-host` (or the bind IP itself), and pairing. Binding to
  `0.0.0.0`/`::` is refused unless `--allow-wildcard-bind` and at least one
  explicit `--allowed-host` are given. Startup prints a plaintext-HTTP warning
  unless TLS is configured.
* **Pairing.** At startup the server creates a viewer pairing code (LAN mode
  only) and, if `--browser-control` is set, a separate operator pairing code. Each
  code has 128 bits from the OS CSPRNG, shown as 26 base32 characters, and is
  printed once on the server's own terminal. They are kept only as SHA-256 in
  memory and are never written to disk, logs, URLs or `localStorage`.
  `POST /api/v1/auth/pair` exchanges a code for a 256-bit opaque session token
  in an `HttpOnly; SameSite=Strict; Path=/` host-only cookie (`Secure` and the
  `__Host-` prefix with TLS). Cookies are not port-scoped, so the cookie name
  carries the server port (`simtel_session_PORT`): other services on the same
  host name do not shadow it, and a planted cookie of the same name cannot
  hide a valid one (every value is checked). The server stores only the token's SHA-256, together with the role,
  a CSRF token, an idle timeout (viewer 12 h, operator 2 h) and an absolute
  expiry (24 h).
  Sessions live in memory only, so a restart invalidates them. There are at most
  32 sessions; when the table is full, the least recently used viewer session
  is evicted (operator sessions never are), so repeated pairing cannot lock
  out new browsers until a restart. Logout and `revoke-all` (operator) take effect immediately,
  including on open WebSockets: every WebSocket rechecks its session at each
  heartbeat (1 s).
* **Roles.** `viewer` can read the catalog and the stream. `operator` can also
  send replay commands, and only when the server was started with
  `--browser-control`. The role is fixed by the code that was used; no request
  field can raise it. Without `--browser-control` no operator code exists, and
  every command endpoint answers 403 `control_disabled`.
* **CSRF and Origin.** Every state-changing request needs (1) an exact `Origin`
  match, (2) `Content-Type: application/json`, which is not a simple CORS
  request, and (3) for cookie sessions, an `X-Simtel-CSRF` header equal to the
  session's CSRF token. The token is returned by `pair` and
  `GET /api/v1/auth/session` and held only in JS memory. No CORS headers are
  ever sent. The WebSocket upgrade requires an exact `Origin`. There is no
  non-browser mutation path, and local control from the CLI happens in-process
  (`simtel serve --session ID --autoplay`).
* **Rate limits.** A per-IP table bounded to 64 entries locks an address for
  5 min after 5 failures in 5 min (the oldest entry is evicted); a locked
  address cannot pair even with a correct code. Wrong codes from all addresses
  share a global budget of 10/min; beyond it further wrong guesses are
  answered `rate_limited`. A correct code from an unlocked address always
  pairs, so flooding wrong codes cannot block the owner (security review,
  2026-12-10). Commands are limited to 20/s per session.
* **Connection bounds.** At most `--max-connections` concurrent connections,
  at most 16 per non-loopback peer address, a 10 s header-read timeout and a
  10 s whole-body deadline for request bodies (64 KiB), so one LAN host cannot
  hold every connection slot.
* **Headers.** Every response carries a strict CSP (`default-src 'self'`, no
  inline script, `frame-ancestors 'none'`, `connect-src 'self'`),
  `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
  `X-Frame-Options: DENY`, `Cross-Origin-Opener-Policy`/`-Resource-Policy:
  same-origin` and `Cache-Control: no-store` on HTML and API responses. Hashed
  assets are `immutable`.

### 5. Frontend and embedding

* Svelte 5 + TypeScript + Vite in `web/`, with an npm lockfile (`npm ci`). Plots
  use a small project-owned Canvas 2D renderer (`web/src/lib/plot/`) instead of
  uPlot. uPlot's data model needs one shared, aligned x-array per chart, so
  mixed 20/60/100/200 Hz series would have to be joined or resampled, which D3
  and D4 forbid. The own renderer draws each series on its native timestamps
  from bounded ring buffers, breaks lines at gap markers and invalid samples,
  draws step traces for discrete channels, and shares one cursor and one
  zoom/freeze state. It allocates no DOM per sample.
* `telemetry-server/build.rs` embeds `web/dist` with `include_bytes!` when it
  exists. Otherwise it embeds a one-page "frontend not built" fallback, so that
  `cargo test` works without Node. `SIMTEL_REQUIRE_WEB=1` (set in CI and
  packaging) turns a missing or incomplete `web/dist` into a build error.
  Release binaries therefore always contain the UI and need no Node or Python
  at runtime.
* Only `/` and `/index.html` serve the app (view state lives in the URL hash).
  Unknown paths are 404, and API errors are JSON, never HTML.
* Each build gets a build ID, which the server reports in `capabilities`. The
  frontend compares it with its own build ID and asks the user to reload on a
  mismatch, so incompatible frontend and protocol versions do not mix after
  an upgrade.

### 6. Profiles

Layout profiles are browser-local (`localStorage`, one key per profile plus an
index, versioned schema). They are never written to the telemetry store or the
server. The bounds are in `docs/WIDGETS-002.md`. Presets are immutable built-in
profiles in the same schema. Editing a preset creates a user copy.

### 7. Amendments from the independent acceptance review (2026-12-10)

Owner-requested follow-up to the review of candidate `897f463`
(CR-004 to CR-011). The contracts above stay valid; these refine them.

* **Bind address policy (CR-005).** The listen address is classified
  syntactically and platform independently (`config::classify`):
  loopback (127/8, `::1`) is local mode; RFC 1918 IPv4 and IPv6 ULA
  `fc00::/7` are *private* and allowed with `--lan`. Link-local
  (169.254/16, `fe80::/10`), the RFC 6598 shared space (100.64/10, CGNAT)
  and every other unicast address (*public*) are refused in LAN mode unless
  the separately named `--allow-non-private-bind` is given, which itself
  requires `--lan`. Multicast, broadcast, documentation (192.0.2/24,
  198.51.100/24, 203.0.113/24, `2001:db8::/32`), benchmarking (198.18/15),
  reserved/special-purpose (0/8, 192.0.0/24, 240/4, IPv4-compatible `::/96`,
  NAT64 `64:ff9b::/96` and `64:ff9b:1::/48`, `100::/64`, `fec0::/10`) and
  IPv4-mapped IPv6 (`::ffff:0:0/96`, refused so the result cannot depend on
  dual-stack socket options; use the IPv4 form) are refused in every mode.
  The wildcard rules (§4) are unchanged and independent of the override.
  Pairing, roles, CSRF and the exact Host/Origin checks apply to every bind.
  The classification is a guard against mistakes, not a network boundary: it
  cannot know which interfaces exist, whether a "private" network is shared,
  or what a router forwards. Firewall rules remain the operator's job.
* **Incoming WebSocket budget (CR-011).** Each connection has a token bucket
  (burst 32, refill 16/s). A message costs one token per started 4 KiB, at
  least one, and a `subscribe` at least four, because it rebuilds the schema
  and snapshot under the hub lock. When the bucket is empty the connection
  stops *reading* until it has refilled: TCP flow control pushes back on the
  sender, nothing is dropped or reordered, and no new close code exists. The
  writer side is polled first: its work comes only from the 60 Hz tick and
  the bounded reliable queue, so it cannot starve reading. The previous
  reader-first order let a client that kept sending starve its own writer.
  Logout, revocation and shutdown close via the writer side and so reach a
  throttled connection immediately. Counted in `incoming_throttled`.
* **Closing handshake (CR-011 follow-up).** After sending a Close frame the
  server reads and discards until the peer's Close reply or end of stream,
  for at most 1 s (below the 2 s shutdown drain), before it closes the
  socket. Without this, a throttled connection was closed with unread data,
  which makes the OS send a TCP reset; on Windows CI the reset discarded the
  4401 Close frame before the client read it. Stuck clients whose Close
  write times out are not waited for.
* **Write timeout (CR-010).** A WebSocket write that blocks for 5 s drops the
  client without a close frame and increments `write_timeouts`. The timeout
  and a per-connection `SO_SNDBUF` request are `#[doc(hidden)]`
  `ServeConfig` fields used only by the integration test that bounds kernel
  buffering; they are not CLI options.
* **Collapsible sidebar (CR-006).** A layout variant may carry an optional
  `sidebar` (1–6 columns): the leftmost columns, which widgets must lie fully
  inside or outside. This is a backward-compatible addition to layout schema
  1: profiles without the field render as before, and older builds drop it.
  On wide screens the sidebar collapses (state per profile in the browser
  preferences, never in the profile itself), giving its width to the rest of
  the grid. On compact and portrait screens it opens as a drawer. The
  mechanism is generic (any custom profile can use it through the editor);
  the Analysis preset uses it for the session catalog and data quality.
* **MPL-2.0 build tool exception (CR-009).** The owner authorized, through the
  review follow-up prompt, one documented exception: `lightningcss` and its
  platform binary packages (MPL-2.0), Vite 8's required default CSS
  minifier, may be used at build time. It does not authorize any MPL-2.0
  runtime or bundled dependency. `web/scripts/licenses.mjs` enforces the
  exception by package name, fails if any MPL-2.0 package is bundled, and
  fails if any file in `dist/` contains a lightningcss or MPL marker. To keep
  generated `--lightningcss-*` polyfill properties out of the shipped CSS,
  the dark color scheme is declared only by the HTML `color-scheme` meta
  tag. The verification is recorded in `docs/DEPENDENCIES.md`. The project
  license stays Apache-2.0.

## Alternatives considered

* **uPlot.** Rejected for the reason in §5. It remains an option if the
  project-owned renderer proves too slow.
* **Per-client replay engines.** Rejected: they would break shared playback
  semantics and multiply memory use.
* **Broadcast channel fan-out** (`tokio::sync::broadcast`). Rejected: a lagging
  receiver loses messages without that being observable per message class, and
  reliable and replaceable data would share one queue.
* **Reverse-proxy-only TLS.** Rejected as the only option because it cannot be
  tested without extra software. It remains documented as an alternative, with
  forwarded headers explicitly ignored.
* **Server-side profiles.** Rejected for SPEC-002. They would need writes to
  the store or the config dir from the network, which SPEC-002 excludes.

## Consequences

The hub's memory is bounded by a formula (see `docs/PROTOCOL-002.md` §7). Every
client limit is configurable downward. Native acquisition (SPEC-005) can feed
the same hub through the `TelemetrySource` contract.
