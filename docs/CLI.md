# `simtel` command-line reference

`simtel` is the single executable (ADR-0003). It works offline and needs no
account or network.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | the command ran but a check failed (`verify`, `doctor`, `raw-inspect` found problems) |
| 2 | usage or runtime error (bad arguments, unreadable input, unknown session, invalid replay configuration) |

If stdout is closed early (e.g. `| head`), `simtel` exits quietly with 0.

## Store location

`--store DIR`, else `$SIMTEL_STORE`, else the platform data directory (see
`docs/STORAGE.md`).

## Store concurrency

One store can be used by several `simtel` processes and by a running
`simtel serve` at the same time. See `docs/STORAGE.md` for the full semantics.

* **Write commands** (`import`, and `doctor`, which runs recovery) take an
  exclusive lock on `<store>/store.lock` for the duration of each write
  operation. A second writer waits up to `--lock-timeout SECONDS` (default
  30, `0`..`3600`) and then fails with exit code 2 and
  `store is locked by another writer`.
* **Read commands** (`list`, `inspect <session>`, `verify`, `export`,
  `replay`) open the store read-only. They never take the lock, never
  modify the store and see committed sessions only. `list` on a store that
  does not exist prints an empty list and creates nothing.
* Two imports of the same file at the same time give one `imported` and one
  `already_present`.
* The store must be on a local file system. Network file systems are not
  supported because their lock semantics vary.

Test aid (not for normal use): `SIMTEL_DEBUG_PAUSE_AT=tmp|renamed[:MILLIS]`
pauses `import` at the given point of the write protocol while holding the
lock (default 60000 ms, at most 600000) and prints
`simtel-debug: paused at …` to stderr. The multi-process tests use it to
kill an importer at a known point.

## Mapping rules (`--mapping`)

`import` and `inspect FILE.ld` accept a JSON mapping table that maps source
channels to canonical ids. A rule matches only when **both** the source
channel name and the source unit are exactly equal. Rules that name an
unknown canonical id are rejected. Mappings are `verified: false` unless the
rule says otherwise; unverified mappings carry the `mapping-unverified`
quality flag. The table version is stored with every mapped channel.

```json
{
  "version": "owner-1",
  "rules": [
    { "id": "motec-speed", "source_name": "Synth Speed", "source_unit": "km/h",
      "canonical_id": "vehicle.speed", "verified": false,
      "note": "checked against one recording only" }
  ]
}
```

The built-in table (`builtin-0`) has no rules.

## Typical session

```sh
simtel inventory /path/to/MoTec.7z --out inventory.json   # read-only
simtel extract /path/to/MoTec.7z --dest /path/outside/repo # no overwrite
simtel import /path/outside/repo/.../file.ld               # picks up file.ldx
simtel list
simtel inspect s-8f5e94f2564d4b48 --stats
simtel replay s-8f5e94f2564d4b48 --speed 10 --json         # paced summary
simtel replay s-8f5e94f2564d4b48 --speed max --output jsonl --max-print 50
simtel replay s-... --virtual-clock --speed 10 --gap 100:130 --disconnect 500:5 --json
simtel verify s-8f5e94f2564d4b48
simtel doctor --deep
```

Replay speeds: `0.01`..`1000` (e.g. `0.1`, `1`, `10`, `10x`) or `max`/`unpaced`.
`--virtual-clock` runs paced time without real waiting, which makes it
deterministic. Compare `trace_sha256` across runs. Scripted controls use
`--at` with replay-clock times: `pause@S`, `resume@S`, `seek@S=TARGET_S`,
`speed@S=FACTOR` and `cancel@S`.

## Help output (generated from the binary)

```text
Simracing Telemetry: import, inspect, store and replay telemetry (local only)

Usage: simtel <COMMAND>

Commands:
  inventory    Inventory a directory or .7z archive of recordings (read-only)
  extract      Extract selected entries of a .7z archive safely (no overwrite)
  import       Import an LD file (and its .ldx sidecar) into the store
  inspect      Show channel inventory and capabilities of an LD file or stored session
  list         List stored sessions
  verify       Verify checksums of a stored session
  export       Export a stored session (manifest.json + data.stdata)
  replay       Replay a stored session through the deterministic replay engine
  serve        Serve the dashboard and replay stream over HTTP/WebSocket (SPEC-002, replay only)
  doctor       Check environment and store health
  synth-ld     Write a deterministic SYNTHETIC LD/LDX fixture (test data, not a recording)
  raw-record   Record raw shared-memory regions (Windows; ABI unverified)
  raw-inspect  Verify and summarize a raw recording
  help         Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

### `simtel inventory`

```text
Inventory a directory or .7z archive of recordings (read-only)

Usage: simtel inventory [OPTIONS] <PATH>

Arguments:
  <PATH>  

Options:
      --json                           
      --out <OUT>                      Write the JSON report to this file
      --max-entry-mib <MAX_ENTRY_MIB>  Maximum size of a single entry (MiB) [default: 2048]
      --max-parse-mib <MAX_PARSE_MIB>  LD/LDX entries above this size (MiB) are listed, not parsed [default: 512]
      --threads <THREADS>              7z decoder threads (resource policy: <= 4) [default: 2]
  -h, --help                           Print help
```

### `simtel extract`

```text
Extract selected entries of a .7z archive safely (no overwrite)

Usage: simtel extract [OPTIONS] --dest <DEST> <ARCHIVE>

Arguments:
  <ARCHIVE>  

Options:
      --dest <DEST>                    
      --include <INCLUDE>              Substring filter on entry paths (repeatable; default: all)
      --max-entry-mib <MAX_ENTRY_MIB>  [default: 2048]
  -h, --help                           Print help
```

### `simtel import`

```text
Import an LD file (and its .ldx sidecar) into the store

Usage: simtel import [OPTIONS] <FILE>

Arguments:
  <FILE>  LD file

Options:
      --ldx <LDX>
          Explicit LDX sidecar (default: same name with .ldx, if present)
      --no-ldx
          
      --store <STORE>
          Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>
          Seconds a write waits for another writer's store lock [default: 30]
      --simulator <SIMULATOR>
          Simulator name asserted by the user (never inferred)
      --simulator-build <SIMULATOR_BUILD>
          
      --layout <LAYOUT>
          
      --mapping <MAPPING>
          Mapping rules JSON (see docs/CLI.md)
      --json
          
  -h, --help
          Print help
```

### `simtel inspect`

```text
Show channel inventory and capabilities of an LD file or stored session

Usage: simtel inspect [OPTIONS] <TARGET>

Arguments:
  <TARGET>  Path to an .ld file, or a session ID (s-...)

Options:
      --store <STORE>      Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json               
      --show-personal      Show personal fields (driver, comment) instead of redacting them
      --stats              Include per-channel value statistics (decodes all samples)
      --mapping <MAPPING>  
  -h, --help               Print help
```

### `simtel list`

```text
List stored sessions

Usage: simtel list [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

### `simtel verify`

```text
Verify checksums of a stored session

Usage: simtel verify [OPTIONS] <SESSION>

Arguments:
  <SESSION>  

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
  -h, --help           Print help
```

### `simtel export`

```text
Export a stored session (manifest.json + data.stdata)

Usage: simtel export [OPTIONS] --out <OUT> <SESSION>

Arguments:
  <SESSION>  

Options:
      --out <OUT>         
      --include-personal  
      --store <STORE>     Store directory [env: SIMTEL_STORE; default: platform data dir]
  -h, --help              Print help
```

### `simtel replay`

```text
Replay a stored session through the deterministic replay engine

Usage: simtel replay [OPTIONS] <SESSION>

Arguments:
  <SESSION>  

Options:
      --store <STORE>            Store directory [env: SIMTEL_STORE; default: platform data dir]
      --speed <SPEED>            0.01..1000 (e.g. 0.1, 1, 10) or `unpaced` [default: 1]
      --loops <LOOPS>            Replay N times in total (loop)
      --from <FROM>              Start time (s)
      --to <TO>                  End time (s)
      --lap <LAP>                Replay only lap index N (0-based; uncertain laps are labelled)
      --channels <CHANNELS>      Channel indices (comma-separated)
      --gap <GAP>                Inject a gap FROM_S:TO_S[:CH,CH...]
      --disconnect <DISCONNECT>  Inject a disconnect AT_S:DURATION_S
      --at <AT>                  Scripted control at replay-clock time: `pause@S`, `resume@S`, `seek@S=TARGET_S`, `speed@S=FACTOR`, `cancel@S`
      --virtual-clock            Use the deterministic virtual clock (no real-time waiting)
      --output <OUTPUT>          Event output [default: summary] [possible values: summary, jsonl]
      --max-print <MAX_PRINT>    Stop printing JSONL after N events (summary still complete) [default: 1000]
      --queue <QUEUE>            Output queue capacity (events) [default: 64]
      --json                     
  -h, --help                     Print help
```

### `simtel serve`

Serves the embedded dashboard, the REST API and the WebSocket replay stream
(SPEC-002, replay only). It opens the store read-only, so `simtel import` can
run alongside it; the session browser picks up new sessions on refresh.
Operating modes, pairing, TLS and limits: `docs/OPERATIONS.md`. Protocol:
`docs/PROTOCOL-002.md`.

Exit code 0 after a clean shutdown (Ctrl-C), 2 on startup errors (no store,
refused bind, bad TLS files, unknown `--session`), 1 if the shutdown bound was
exceeded.

`--lan` accepts private LAN addresses (RFC 1918 IPv4, IPv6 `fc00::/7`).
Public, CGNAT (100.64/10) and link-local addresses additionally need
`--allow-non-private-bind`; multicast, broadcast, documentation, reserved and
IPv4-mapped IPv6 addresses are always refused (`docs/OPERATIONS.md` §2). The
check runs before the store is opened or a socket is bound. It is not a
firewall: a private address can still be reachable from other networks, so
restrict the port with the host firewall where that matters.

```text
Serve the dashboard and replay stream over HTTP/WebSocket (SPEC-002, replay only)

Usage: simtel serve [OPTIONS]

Options:
      --store <STORE>
          Store directory [env: SIMTEL_STORE; default: platform data dir]
      --bind <BIND>
          Listen address (loopback by default; a private LAN address needs --lan) [default: 127.0.0.1:8080]
      --lan
          Explicit LAN mode: pairing required for every browser
      --allow-wildcard-bind
          Permit binding 0.0.0.0/:: in LAN mode (needs --allowed-host)
      --allow-non-private-bind
          Permit a LAN-mode bind to a public, CGNAT or link-local address
      --allowed-host <ALLOWED_HOSTS>
          Extra Host/Origin name accepted, e.g. rig.local:8080 (repeatable)
      --browser-control
          Allow replay control from browsers paired with the operator code
      --tls-cert <TLS_CERT>
          PEM certificate chain for HTTPS/WSS (with --tls-key)
      --tls-key <TLS_KEY>
          PEM private key for HTTPS/WSS (with --tls-cert)
      --max-clients <MAX_CLIENTS>
          Maximum streaming browser clients (1..=64) [default: 8]
      --max-channels <MAX_CHANNELS>
          Maximum channels per client subscription (1..=256) [default: 256]
      --max-connections <MAX_CONNECTIONS>
          Maximum concurrent HTTP connections (4..=1024) [default: 64]
      --max-session-samples <MAX_SESSION_SAMPLES>
          Refuse to load sessions with more samples than this [default: 200000000]
      --session <SESSION>
          Select this session at startup (in-process owner control)
      --autoplay
          Start playing the --session immediately
      --speed <SPEED>
          Initial replay speed (0.25, 0.5, 1, 2, 5, 10) [default: 1]
      --threads <THREADS>
          Async worker threads (1..=4) [default: 2]
      --json
          Print the startup information as one JSON line
  -h, --help
          Print help
```

### `simtel doctor`

```text
Check environment and store health

Usage: simtel doctor [OPTIONS]

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
      --deep                         Verify every chunk of every session
      --json                         
  -h, --help                         Print help
```

### `simtel synth-ld`

```text
Write a deterministic SYNTHETIC LD/LDX fixture (test data, not a recording)

Usage: simtel synth-ld [OPTIONS] --out <OUT>

Options:
      --out <OUT>          
      --profile <PROFILE>  [default: small] [possible values: small, representative]
  -h, --help               Print help
```

### `simtel raw-record`

```text
Record raw shared-memory regions (Windows; ABI unverified)

Usage: simtel raw-record [OPTIONS] --config <CONFIG> --out <OUT>

Options:
      --config <CONFIG>    Recorder config JSON (regions, counter offsets); see docs/ACEVO-ABI.md
      --out <OUT>          
      --hz <HZ>            [default: 100]
      --seconds <SECONDS>  [default: 10]
      --max-mib <MAX_MIB>  [default: 1024]
  -h, --help               Print help
```

### `simtel raw-inspect`

```text
Verify and summarize a raw recording

Usage: simtel raw-inspect [OPTIONS] <FILE>

Arguments:
  <FILE>  

Options:
      --json  
  -h, --help  Print help
```
