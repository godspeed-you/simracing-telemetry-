# Operating `simtel serve`

`simtel serve` serves the dashboard and a replay stream of sessions already in the local store.
- Without `--source acevo` it has **no live simulator source** (v0.0.3 behaviour, unchanged). The v0.0.4 candidate adds a live native AC EVO source on Windows: section 10 and `docs/NATIVE-SOURCE.md`. It is unvalidated until the rig evidence exists.
- Telemetry is imported with the CLI (`simtel import`), never from the browser.
- The server needs no Internet access, account, Node or Python. The UI is embedded in the executable.

Platform requirements of the published binaries: Windows 10 or later, x86-64, with the Microsoft Visual C++ 2015-2022 runtime present (`VCRUNTIME140.dll`; the binary links the MSVC runtime dynamically, and the runtime is normally already installed on a gaming PC), or Linux x86-64 with **glibc 2.35 or newer** (v0.0.3; for example Ubuntu 22.04 or later. v0.0.2 needed glibc 2.34). The requirement comes from the CI build host and is checked with `objdump -T simtel | grep GLIBC_`; build from source on older systems.

Background: protocol in `docs/PROTOCOL-002.md`, security design in `docs/adr/0004-server-dashboard.md`, widgets and layouts in `docs/WIDGETS-002.md`.

## 1. Local use (default)

```sh
simtel import recording.ld          # once per recording (store: --store or $SIMTEL_STORE)
simtel serve                        # http://127.0.0.1:8080/
```

Startup output (example values):

```text
SIMTEL v0.0.3 — REPLAY ONLY (no live simulator source)

Server:       http://127.0.0.1:8080/
Server:       http://localhost:8080/
Store:        <store directory>
Mode:         local (loopback only); browser control disabled

Pairing:      not needed (local viewers; enable --browser-control for an operator)

Waiting for clients... (Ctrl-C stops)
```

How local mode works:
- The server listens on loopback only.
- Browsers on the same computer can view without logging in. They connect with role *viewer*.
- Host and Origin must be exactly `127.0.0.1:PORT` or `localhost:PORT`.

Playback is controlled in-process from the command line:

```sh
simtel serve --session s-0123456789abcdef --autoplay --speed 1
```

To control playback from the browser (play, pause, seek, speed, stop, restart, session select), start with `--browser-control`. The server then prints a four-digit **operator PIN**:

```text
Operator PIN: 7396   (grants replay control; keep private)
Pairing available for 5 minutes; each PIN pairs one device.
To pair another device later: type "pair" here and press Enter, or run
  simtel pairing rearm --store <store directory>
```

In the dashboard, use **Pair…** in the controls strip (or **Settings → Pair as operator**) and enter the PIN on the keypad or with the keyboard; the fourth digit submits. The PIN decides the role; there is nothing else to choose.

### Pairing with a four-digit PIN (default; ADR-0009)

- **Lifetime:** the PINs are valid for 5 minutes (`--pairing-window 1..30` minutes) and each PIN pairs **one** device. Pairing a device creates a normal browser session (256-bit token in an HttpOnly cookie, CSRF token, idle and absolute timeouts as below); reloading the page or reconnecting does not need the PIN again.
- **Wrong PINs:** after 3 wrong PINs from one device that device is refused until pairing is started again; after **5 wrong PINs in total** (all devices, both roles) pairing is **locked**. Nothing reopens it automatically; existing sessions keep working. With 2 valid PINs among 10,000 and at most 5 guesses, an attacker on the network pairs with at most 0.1 % probability per window; anybody on the network can, however, lock pairing (the owner then rearms).
- **Rearming** (new PINs, new window, counters and lockout cleared, previous PINs invalid) is local only:
  - type `pair` (or `p`) and Enter in the `simtel serve` terminal; `status` shows the state;
  - or run `simtel pairing rearm --store DIR` on the same computer (`simtel pairing status` shows the state without PINs). This talks to a loopback-only admin port announced in `DIR/serve-admin.json` with a 256-bit token; browsers cannot call it, and the port accepts only its own `127.0.0.1:PORT` as Host. It also suits a future background or Windows Service operation.
  - **The token file is readable only by you:** mode 0600 on Linux (the command refuses the file otherwise); on Windows an explicit, protected access list (your account and SYSTEM only, nothing inherited from the store folder). If the server cannot create it like that, it warns at startup and only the terminal `pair` command works. Other local users with write access to the store folder could still delete or replace the file, so do not keep the store in a folder shared with other users (ADR-0009 amendment 1).
  - To pair a second tablet: rearm, read the new viewer PIN, enter it on the tablet.
- **What is never stored:** PINs are not put in URLs, browser storage, telemetry, diagnostics or logs. `--json` prints them in the startup line on your terminal; do not redirect that output into shared logs.
- **High-entropy codes** remain available with `--pairing code` (128-bit codes, valid until the server stops, several devices per code, wrong guesses throttled but never locking). Binds that need `--allow-wildcard-bind` or `--allow-non-private-bind` always use codes; `--pairing pin` there is refused.

Ctrl-C stops the server. Replay and clients are shut down within a bounded time, and `simtel serve: stopped cleanly` is printed on success.

## 2. LAN mode (tablet on the home network)

LAN access is an explicit opt-in:
- Bind to one specific interface address.
- Every browser must pair.

```sh
simtel serve --lan --bind 192.168.1.20:8080 [--allowed-host rig.local:8080] [--browser-control]
```

- The server prints a four-digit **viewer PIN**, plus an operator PIN if `--browser-control` is set (or high-entropy codes with `--pairing code`). Each tablet shows the PIN screen until it is paired; each PIN pairs one device (rearm for more, see §1).
- The session cookie is named after the server port (`simtel_session_PORT`). This only avoids **name collisions** between several servers on one host name; it is **not** port-level confidentiality: browsers do not isolate cookies by TCP port, so every web service reachable under the same host name receives the cookie. Other services on the same host are therefore part of the trust model. The cookie stays `HttpOnly` and `SameSite=Strict` (`Secure` with TLS), and every request is still checked by session, role, CSRF token and exact Host/Origin.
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
WARNING       LAN mode over plain HTTP: PINs, pairing codes, session cookies and telemetry are NOT encrypted. Use only on a trusted home network, or configure --tls-cert/--tls-key.
```

The dashboard's **Settings → Connection** shows the same warning. On plain HTTP, anyone who can sniff the network can read PINs, pairing codes, cookies and telemetry. A private address does not prove that the network is trusted. Use plain HTTP only on a trusted, isolated home Wi-Fi network. It is never suitable for Internet exposure.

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

**Reverse proxies are not supported in v0.0.3.** The server does not trust `Forwarded` or `X-Forwarded-*` headers, and it checks Host and Origin against its own bind and `--allowed-host` names. A proxy in front of it is untested. Use direct TLS instead.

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


## 9. Track map (SPEC-003B CR-018)

The Drive preset contains a track map. With the current MoTeC recordings
it shows **Position data unavailable**: they contain no world coordinates
or verified track-position channel, and positions are never derived from
speed, yaw rate, distance or alignment. A synthetic demonstration
(geometry and positions, labelled SYNTHETIC) and the geometry file format
are described in `docs/TRACK-MAP.md`:

```sh
simtel synth-ld --profile laps --out "demo/Synthetic GT/Synthetic Circuit/laps.ld" --geometry-out demo/geometry.json
simtel import "demo/Synthetic GT/Synthetic Circuit/laps.ld" --layout-from-folder
simtel track import demo/geometry.json          # stored in <store>/tracks/
simtel serve --session <id> --autoplay [--synthetic-field 20]
```

`--synthetic-field N` (0-60) adds N-1 synthetic opponents, only on
synthetic sessions with synthetic geometry (development and benchmarks).
Position frames go only to v2 clients that opt in; the dashboard does.

## 10. Live native source (SPEC-005A candidate; Windows)

```powershell
.\simtel.exe serve --source acevo                                   # local dashboard: http://127.0.0.1:8080/
.\simtel.exe serve --source acevo --record C:\Simtel-Captures\live   # also record raw data
.\simtel.exe serve --source acevo --lan --bind 192.168.x.y:8080      # tablet on the home network (PIN pairing)
```

* Ordinary user, normal PowerShell. No administrator rights, no
  installation, no service. Windows may ask once whether the program may
  accept connections on private networks; that is the operator's decision
  and nothing is changed automatically.
* Start order does not matter: the server waits for the game and follows
  its restarts. The top bar shows `LIVE` and the source state (`waiting`,
  `live`, `stale`, `disconnected`, `unsupported`) and `REC` while
  recording.
* `--browser-control` has no effect on a live source: there is no playback
  to control, and no browser endpoint controls the game or the recorder.
* `--acevo-hz` (default 200) is the polling rate, not a claim about what
  is captured; the achieved intervals are in `/api/v1/diagnostics`
  (`live.acquisition.tick_interval`).
* Recording: one new file per run in the `--record` directory; it stops at
  `--record-max-mib` (default 4096) or below 2 GiB free space and says so
  (`REC stopped`), the live view continues. Verify a file with
  `simtel raw-inspect FILE`. **Recordings contain the player name from the
  game's memory; keep them private.**
* After a game update the source reports `unsupported` until the ABI
  ledger is revalidated (`docs/ACEVO-ABI.md`); recording still works.
* Everything else in this document (pairing, LAN restrictions, TLS,
  limits, diagnostics) applies unchanged. The exact owner procedure for the
  rig tests is `docs/capture/RUNBOOK-005A.de.md`.
