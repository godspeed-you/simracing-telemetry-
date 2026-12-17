# Operating `simtel serve` (v0.0.3 candidate, replay only)

`simtel serve` serves the dashboard and a replay stream of sessions already in the local store.
- It has **no live simulator source**. Native AC EVO acquisition is SPEC-005 and is unverified.
- Telemetry is imported with the CLI (`simtel import`), never from the browser.
- The server needs no Internet access, account, Node or Python. The UI is embedded in the executable.

Background: protocol in `docs/PROTOCOL-002.md`, security design in `docs/adr/0004-server-dashboard.md`, widgets and layouts in `docs/WIDGETS-002.md`.

## 1. Local use (default)

```sh
simtel import recording.ld          # once per recording (store: --store or $SIMTEL_STORE)
simtel serve                        # http://127.0.0.1:8080/
```

Startup output:

```text
simtel serve 0.0.2 — REPLAY ONLY (no live simulator source)
store      <store directory>
open       http://127.0.0.1:8080/
open       http://localhost:8080/
mode       local (loopback only); browser control disabled
press Ctrl-C to stop
```

How local mode works:
- The server listens on loopback only.
- Browsers on the same computer can view without logging in. They connect with role *viewer*.
- Host and Origin must be exactly `127.0.0.1:PORT` or `localhost:PORT`.

Playback is controlled in-process from the command line:

```sh
simtel serve --session s-0123456789abcdef --autoplay --speed 1
```

To control playback from the browser (play, pause, seek, speed, stop, restart, session select), start with `--browser-control`. The server then prints an **operator code**:

```text
mode       local (loopback only); browser control ENABLED for the operator code
operator code XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XX   (grants replay control; keep private)
```

In the dashboard, open **Settings → Pair as operator** (or use **Pair…** in the controls strip) and enter the code. The code has 128 bits of entropy. It exists only in memory and is valid until the server stops.

Ctrl-C stops the server. Replay and clients are shut down within a bounded time, and `simtel serve: stopped cleanly` is printed on success.

## 2. LAN mode (tablet on the home network)

LAN access is an explicit opt-in:
- Bind to one specific interface address.
- Every browser must pair.

```sh
simtel serve --lan --bind 192.168.1.20:8080 [--allowed-host rig.local:8080] [--browser-control]
```

- The server prints a **viewer code**, plus an operator code if `--browser-control` is set. Pair each tablet once with the viewer code, through the pairing screen the dashboard shows.
- The session cookie is named after the server port (`simtel_session_PORT`), so other web services on the same host name do not receive it.
- At most 32 sessions; when full, the least recently used viewer session is dropped (operators never are).
- At most 16 concurrent connections per LAN address; request bodies must arrive within 10 s.
- Sessions are held in memory only. Each has an idle timeout (viewer 12 h, operator 2 h) and an absolute lifetime (24 h). A server restart invalidates every session.
- **Settings → Log out** ends the session, and its WebSocket closes within about 1 s. An operator can **Revoke other sessions**.
- The `Host` and `Origin` headers must match the bind address or an `--allowed-host` name exactly, including the port. This defends against DNS rebinding. No CORS headers are ever sent.
- Binding to all interfaces (`0.0.0.0` / `::`) is refused. The exception is `--allow-wildcard-bind` together with at least one `--allowed-host`; the server then warns at startup.
- Without `--lan`, any non-loopback bind is refused.
- **Which addresses `--lan` accepts.** Private LAN addresses only: IPv4 `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` and IPv6 unique-local `fc00::/7` (typically `fd…`).
  - Public (globally routable) addresses, the provider-shared range `100.64.0.0/10` (CGNAT) and link-local addresses (`169.254.0.0/16`, `fe80::/10`) are refused unless you add `--allow-non-private-bind`. That flag only works together with `--lan`, and the server then warns at startup.
  - Multicast, broadcast, documentation, benchmarking and other reserved addresses are always refused.
  - IPv4-mapped IPv6 addresses (`::ffff:192.168.1.20`) are refused. Write the IPv4 form instead.
  - The check runs before any socket is opened. It works the same on Linux and Windows.
- **The address check is not a firewall.** It catches typos and accidental exposure. It does not know which networks the host is attached to, whether a "private" network is shared with others (guest Wi-Fi, office, VPN), or what your router forwards. A private bind address does not make the server unreachable from elsewhere. Restrict the port with the host firewall where that matters.
- The server never opens firewall ports, uses UPnP or installs a service. If the host firewall blocks the port, opening it is the owner's deliberate action.

**Plain HTTP warning.** LAN mode without TLS prints:

```text
WARNING    LAN mode over plain HTTP: pairing codes, session cookies and telemetry are NOT encrypted. Use only on a trusted home network, or configure --tls-cert/--tls-key.
```

The dashboard's **Settings → Connection** shows the same warning. On plain HTTP, anyone who can sniff the network can read pairing codes, cookies and telemetry. Use plain HTTP only on a trusted, isolated home Wi-Fi network. It is never suitable for Internet exposure.

## 3. HTTPS / WSS

The server terminates TLS itself. It uses rustls with the ring provider; there is no OpenSSL runtime dependency.

```sh
# Example: self-signed certificate for the LAN address (any PEM chain + key works).
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 365 \
  -keyout simtel-key.pem -out simtel-cert.pem -subj "/CN=rig.local" \
  -addext "subjectAltName=DNS:rig.local,IP:192.168.1.20"
chmod 600 simtel-key.pem
simtel serve --lan --bind 192.168.1.20:8443 --allowed-host rig.local:8443 \
  --tls-cert simtel-cert.pem --tls-key simtel-key.pem
```

With TLS:
- The session cookie gets `Secure`.
- The stream URL becomes `wss://`.
- The plain-HTTP warning is not printed.

A self-signed certificate must be trusted on the tablet, or the browser will warn on every visit. The private key file should be readable only by the user who runs the server.

**Reverse proxies are not supported in v0.0.2.** The server does not trust `Forwarded` or `X-Forwarded-*` headers, and it checks Host and Origin against its own bind and `--allowed-host` names. A proxy in front of it is untested. Use direct TLS instead.

## 4. Limits and options

| Option | Default | Range | Purpose |
|---|---|---|---|
| `--max-clients` | 8 | 1–64 | concurrent streaming browsers; the next one gets close code 4429 `too_many_clients` |
| `--max-channels` | 256 | 1–256 | channels per subscription |
| `--max-connections` | 64 | 4–1024 | concurrent HTTP connections |
| `--max-session-samples` | 200,000,000 | — | refuse to load larger sessions |
| `--threads` | 2 | 1–4 | async worker threads |
| `--speed` | 1 | 0.25/0.5/1/2/5/10 | initial replay speed |

Fixed limits:
- JSON request bodies: 64 KiB.
- Binary messages: 1 MiB.
- Reliable queue: 32 messages per client. A client that cannot drain it is disconnected with 4408 and must resynchronise.
- Telemetry frame slot: 2 frames per client. Frames are replaced, never queued.

The memory formula is in `docs/PROTOCOL-002.md` §7.

Allocator (Linux, glibc; ADR-0011): `simtel serve` fixes the glibc mmap
threshold at 128 KiB, limits the allocator to two arenas and trims free
pages after comparison work, so memory freed after reference preparation
and comparison rebuilds goes back to the operating system (evidence:
`docs/evidence/SPEC-003B.md` §3.5). A parameter set by the operator through
`MALLOC_MMAP_THRESHOLD_` / `MALLOC_ARENA_MAX` or `GLIBC_TUNABLES`
(`glibc.malloc.mmap_threshold`, `glibc.malloc.arena_max`) is left alone.
`/api/v1/diagnostics` reports the outcome under `allocator` (`applied`,
`operator_override`, `rejected`, `unsupported_target`); a rejection is also
printed once as a warning. Other platforms use their default allocator.

## 5. Store use while serving

The server reads through read-only handles and never holds the writer lock while serving. Since SPEC-003B (ADR-0005 §7) it opens a short write handle **per operation** for owner actions (layout, families, references, selection) and to cache derived results; such an operation waits at most 2 s (owner actions) or 0.2 s (cache) for the lock and otherwise reports `busy` or skips caching.
- `simtel import` can run while the server is serving.
- The dashboard's session browser shows new sessions after **Refresh**. No restart is needed.
- Layout profiles live in the browser (`localStorage`) and are never written to the store.
- The store must be on a local file system. Network file systems are unsupported (`docs/STORAGE.md`).

## 6. Diagnostics

`GET /api/v1/diagnostics` (viewer access) shows the server's counters (field list: `docs/PROTOCOL-002.md` §6):
- source and epoch,
- sample counts and per-channel observed rates,
- frames per publish rate and decimated blocks,
- clients with queue high-water and frames replaced,
- rejects, slow-client disconnects (queue overflow, 4408), write timeouts (socket blocked for 5 s) and incoming throttling (a client sending faster than its message budget), source reconnects,
- last frame age, process CPU and RSS.

The dashboard's **Data quality** widget shows what this browser sees: received frames/s against the requested rate, render fps and frame-time p95, decimated blocks and replaced frames, transfer rate, ingest→render latency with its uncertainty, and per channel the native and observed rate, valid/invalid/gap counts and sample age.

The server logs aggregate counters only, never per frame. Runtime log lines contain no secrets and no file paths (store errors are reduced to a category). Only the startup banner, on the operator's own terminal, shows the store directory and the pairing codes.

**Pairing codes on stdout.** The startup output — including the one-line `--json` event — contains the viewer and operator codes. If you redirect stdout to a file or a service journal, that file then contains the codes until the server stops; protect it accordingly, or start the server interactively.

## 7. Troubleshooting

| Symptom | Cause / action |
|---|---|
| `binding to non-loopback address … requires --lan` | LAN access is opt-in; add `--lan` |
| `--lan needs a LAN interface address in --bind` | LAN mode with a loopback bind; use the interface address |
| `… is a public (globally routable) address, not a private LAN address …` | the bind address is public, CGNAT or link-local; use the host's private LAN address, or add `--allow-non-private-bind` deliberately (with a firewall) |
| `… cannot be used as a listen address` | multicast, broadcast, documentation, reserved or IPv4-mapped address; use a unicast interface address (IPv4 form) |
| HTTP 403 `forbidden_host` | URL host not in the allowed list; add `--allowed-host NAME:PORT` |
| “Disconnected — reconnecting automatically…” | server stopped or network lost; the client retries with 0.5–15 s backoff |
| “… (server client limit reached)” | more than `--max-clients` streaming tabs |
| top bar “Not authorized” / pairing screen | logout, revocation, expiry or server restart; pair again |
| top bar “Incompatible — reload” | browser has a cached page from another build or protocol; reload |

## 8. References and comparison (SPEC-003B)

Everything here is an **estimate on recorded replays**: "anchored" means
matched curvature features of the two recordings, not a verified track
position; marker-to-marker durations are not official lap times; there is
no personal best, valid-lap or Bridge-to-Gantry claim anywhere.

### Workflow

```sh
simtel migrate --backup /path/to/backups        # once, for a v0.0.2 store
simtel import "Car/Layout/run.ld" --layout-from-folder   # or --layout SLUG
simtel intervals                                 # classes and reasons per interval
simtel reference create s-… 1:…:…  --label "Ref A"   # only consistent intervals
simtel reference select r-… [r-… r-… r-…]        # primary first, up to 3 overlays
simtel serve --browser-control                   # the operator may also select in the browser
simtel compare s-… 2:…:… --ref r-… --out DIR     # offline report (JSON + CSV)
```

* `simtel import` indexes relations and interval facts after every import
  (`--no-analyze` skips it; `simtel analyze` catches up, e.g. after
  `migrate`).
* Layout identity needs evidence: folder names (`--layout-from-folder`),
  the `--layout` flag, or an owner assignment (`simtel layout assign`).
  Disagreeing evidence or none fails closed until you assign.
* References re-validate whenever identity inputs change (a different
  LDX sidecar, layout assignment, mapping, rule version): affected ones
  become `orphaned` with the reason; telemetry is never deleted.

### Dashboard

The **Compare** preset holds the selection and interval evidence (sidebar),
the estimated delta, traces against reference distance and the offline
event table with export. Drive's delta tile shows the primary reference's
estimate. Only an operator (browser control) or the CLI changes the shared
selection; viewers may hide overlays locally and run read-only offline
comparisons. The live comparison is causal: after an anchor is confirmed
(about 200 m after it) earlier output is corrected; between anchors the
live delta is provisional for at most 300 m and otherwise unavailable with
the reason shown. On synthetic laps about a quarter of a live lap carries
a value before correction, on the real BMW laps about 35 %
(`docs/evidence/SPEC-003B.md`); the corrected and offline results cover
the whole interval.

### Protocol, limits, compatibility

* Protocol 2 (`docs/PROTOCOL-003.md`) is negotiated; v1 clients are served
  exactly as by v0.0.2.
* Global limits: 4 references per comparison, one offline comparison or
  export at a time, one reference build at a time, 2 offline requests per
  second; offline responses up to 4 MiB (export 16 MiB). Busy requests get
  HTTP 429 and are never queued.
* G-G and acceleration values are never converted. With `--simulator
  "Assetto Corsa EVO"` at import, `G_LAT`/`G_LON` are labelled "g
  (inferred, export label m/s², unverified)" (rule `acevo-motec-g-1`);
  otherwise the source unit is shown as unverified. Tyre surface
  temperatures that are all zero in a session show as "not exported in this
  session".
* A v0.0.2 store is served in read-only compatibility mode until migrated;
  the v0.0.2 binary refuses a migrated store (`docs/MIGRATION-003.md`).

