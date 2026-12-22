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

## Reference workflow (SPEC-003B)

```sh
simtel migrate --backup ~/simtel-backups          # v0.0.2 store, once
simtel import Car/Layout/run.ld --layout-from-folder
simtel intervals [SESSION] [--json]               # classes, reasons, boundary provenance
simtel relations                                  # duplicate families (overlap-1)
simtel reference create SESSION INTERVAL_KEY --label "Ref"
simtel reference list                             # status, selection slot, unavailable reason
simtel reference select REF [REF REF REF]         # primary first; empty clears
simtel compare SESSION INTERVAL_KEY --ref REF [--ref REF ...] --out DIR
simtel layout assign SESSION some-layout          # audited; `layout unassign` reverts
simtel family split A B | merge A B | representative S | undo N | log
simtel cache stats | clear
```

Interval keys are `<index>:<start_ns>:<end_ns>` as printed by `simtel
intervals`. `compare --out` writes `report.json` (format
`simtel-comparison-1`: deterministic `payload`, separate `export` metadata),
`traces.csv` and `events.csv`; it refuses to overwrite files. Reports
contain session IDs and hashes, never paths or source file names. Owner
actions are recorded with actor `cli` in the audit log.

## Native AC EVO (SPEC-005A; candidate, unvalidated)

All of this is read-only towards the game: three named shared-memory
mappings are opened with read access, nothing else. Recordings are private.
ABI status and what is decoded: `docs/ACEVO-ABI.md`.

```sh
simtel acevo-abi [--json | --markdown]          # the ledger and the decoded channels of this binary
simtel raw-record --out FILE.straw [--hz 100] [--seconds 10] [--max-mib 1024] [--mode dedup|unchecked] [--config cfg.json]
simtel raw-inspect FILE.straw [--json]          # verify structure and checksums; rates; exit 1 on an issue
simtel raw-decode FILE.straw [--json] [--fields] [--dump-fields NEWDIR] [--accept-untested-build]
simtel import FILE.straw [--store DIR] [--accept-untested-build] [--json]
simtel serve --source acevo [--acevo-hz 200] [--record DIR] [--record-max-mib 4096] [--accept-untested-build]
```

* **`raw-record`** (Windows) records raw observations in format version 2
  (`docs/formats/STRAW.md`). Without `--config` it uses the three regions of
  the ledger. It may be started before the game: missing regions are
  recorded as `Unavailable` and opened when they appear; a game restart is
  followed. `--mode dedup` (default) stores an observation that is
  byte-identical to the previous one as a marker (lossless);
  `--mode unchecked` stores every observation in full. Ctrl-C ends the
  file with an `End` frame. The JSON summary reports ticks, overruns,
  tick-interval percentiles, queue high-water mark and
  `lost_observations`. Exit 1 if no region was ever readable or
  observations were lost. `--config` takes the v0.0.3 configuration file.
* **`raw-inspect`** streams the file (no size limit in memory) and reports,
  per region: sizes, snapshot/unchanged/unavailable counts, the polled
  rate, the rate of new data, interval percentiles and the producer's
  counter rate. It reads versions 1 and 2. Exit 1 on a truncated or
  corrupt file (complete frames before the problem are still counted).
* **`raw-decode`** additionally decodes with the native decoder and prints
  the compatibility result, the sessions found, per-channel ranges and a
  `decode trace` hash per session (identical for identical input and
  decoder). `--fields` adds statistics of every non-personal ledger field
  including unvalidated candidates; `--dump-fields NEWDIR` writes those
  fields for every unique observation as one CSV file per region. Both are
  for ABI research on private captures: the output is private and belongs
  outside the repository.
* **`import FILE.straw`** stores the decoded sessions as `native_raw`
  sessions (one per connected stretch with the same car, track and build).
  They replay through the unchanged replay path: `simtel replay`,
  `simtel serve --session ...`. The MoTeC options (`--ldx`, `--mapping`,
  `--layout`, `--layout-from-folder`) are refused for raw recordings.
  Interval and reference analysis is not run for native sessions.
* **`serve --source acevo`** serves live native telemetry instead of
  stored replays (`docs/NATIVE-SOURCE.md`). It cannot be combined with
  `--session`/`--autoplay`. `--record DIR` writes one new file
  `acevo-<UTC date>-<time>.straw` per run; recording stops visibly at
  `--record-max-mib` or when less than 2 GiB are free, while the live view
  continues. The store directory is created if it does not exist.
* **Untested game builds:** if the static region reports a known interface
  version but a game build outside the ledger's tested list, nothing is
  decoded (`unsupported` / `untested_build`) unless
  `--accept-untested-build` is given; then every channel is unverified.
  Raw recording works regardless.
* On Linux and other systems `raw-record` and `serve --source acevo` fail
  with an explanation; `raw-inspect`, `raw-decode` and `import` work
  everywhere.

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
  pairing      Pairing of a running server (four-digit PIN mode; local only)
  doctor       Check environment and store health
  synth-ld     Write a deterministic SYNTHETIC LD/LDX fixture (test data, not a recording)
  track        Track geometry for the map (local files only; ADR-0010)
  migrate      Migrate a v0.0.2 store (catalog 1) to catalog 2 (explicit, transactional)
  analyze      Index relations and interval facts of sessions (default: all)
  intervals    Show classified intervals (laps-1) with their reasons
  relations    Show recording relations and families (overlap-1)
  layout       Show or assign the layout identity of a session
  family       Owner overrides of recording families
  reference    Create, list, retire, validate and select references
  compare      Offline comparison of one interval with 1-4 references; writes a report
  cache        Derived cache statistics and cleanup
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
          
      --layout-from-folder
          Record the parent folder names (`<car>/<layout>/file.ld`) as layout evidence (names only, never the path)
      --no-analyze
          Skip the post-import analysis (relations index, interval facts)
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
      --pairing <PAIRING>
          Pairing: four-digit single-use PINs (default for loopback and private LAN binds) or high-entropy codes (required for wildcard/non-private) [possible values: pin, code]
      --pairing-window <PAIRING_WINDOW>
          How long a set of PINs is valid, in minutes (1..=30) [default: 5]
      --synthetic-field <SYNTHETIC_FIELD>
          Development/benchmark: total vehicles of a SYNTHETIC field on synthetic sessions with synthetic geometry (0 = off, max 60) [default: 0]
  -h, --help
          Print help
```

### `simtel pairing`

```text
Pairing of a running server (four-digit PIN mode; local only)

Usage: simtel pairing <COMMAND>

Commands:
  rearm   Start pairing again on the running `simtel serve` of this store: new PINs, new window, failure counters and lockout cleared (local only)
  status  Show the pairing state of the running server (no PINs)
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

#### `simtel pairing rearm`

```text
Start pairing again on the running `simtel serve` of this store: new PINs, new window, failure counters and lockout cleared (local only)

Usage: simtel pairing rearm [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

#### `simtel pairing status`

```text
Show the pairing state of the running server (no PINs)

Usage: simtel pairing status [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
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
          

      --profile <PROFILE>
          Possible values:
          - small
          - representative
          - dashboard:      Export-shaped channel names for dashboard tests (SPEC-002), 120 s
          - laps:           Four laps of a 5.2 km synthetic circuit with LDX markers and a respawn in the last lap (SPEC-003 reference tests), ~406 s
          - laps-alt:       Four further laps of the same circuit (other lines and noise)
          
          [default: small]

      --geometry-out <GEOMETRY_OUT>
          laps/laps-alt: also write the SYNTHETIC track geometry (import it with `simtel track import`)

  -h, --help
          Print help (see a summary with '-h')
```

### `simtel track`

```text
Track geometry for the map (local files only; ADR-0010)

Usage: simtel track <COMMAND>

Commands:
  import  Validate and store a geometry file (simtel-geometry-1) in the store
  list    List stored geometries
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

#### `simtel track import`

```text
Validate and store a geometry file (simtel-geometry-1) in the store

Usage: simtel track import [OPTIONS] <FILE>

Arguments:
  <FILE>  

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

#### `simtel track list`

```text
List stored geometries

Usage: simtel track list [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

### `simtel migrate`

```text
Migrate a v0.0.2 store (catalog 1) to catalog 2 (explicit, transactional)

Usage: simtel migrate [OPTIONS]

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
      --backup <BACKUP>              Copy the v1 catalog into this directory first (rollback = restore it)
      --json                         
  -h, --help                         Print help
```

### `simtel analyze`

```text
Index relations and interval facts of sessions (default: all)

Usage: simtel analyze [OPTIONS] [SESSIONS]...

Arguments:
  [SESSIONS]...  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
      --json                         
  -h, --help                         Print help
```

### `simtel intervals`

```text
Show classified intervals (laps-1) with their reasons

Usage: simtel intervals [OPTIONS] [SESSION]

Arguments:
  [SESSION]  

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

### `simtel relations`

```text
Show recording relations and families (overlap-1)

Usage: simtel relations [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

### `simtel layout`

```text
Show or assign the layout identity of a session

Usage: simtel layout <COMMAND>

Commands:
  show      Show the effective layout identity and its evidence
  assign    Assign a canonical layout slug ([a-z0-9-]); audited, reversible
  unassign  Remove the owner assignment (falls back to import evidence)
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

#### `simtel layout show`

```text
Show the effective layout identity and its evidence

Usage: simtel layout show [OPTIONS] <SESSION>

Arguments:
  <SESSION>  

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

#### `simtel layout assign`

```text
Assign a canonical layout slug ([a-z0-9-]); audited, reversible

Usage: simtel layout assign [OPTIONS] <SESSION> <LAYOUT>

Arguments:
  <SESSION>  
  <LAYOUT>   

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel layout unassign`

```text
Remove the owner assignment (falls back to import evidence)

Usage: simtel layout unassign [OPTIONS] <SESSION>

Arguments:
  <SESSION>  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

### `simtel family`

```text
Owner overrides of recording families

Usage: simtel family <COMMAND>

Commands:
  split           Separate two sessions that the relations linked
  merge           Join two sessions into one family
  representative  Use this session as its family's representative
  undo            Deactivate an override by its number
  log             Show overrides and the audit log
  help            Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

#### `simtel family split`

```text
Separate two sessions that the relations linked

Usage: simtel family split [OPTIONS] <A> <B>

Arguments:
  <A>  
  <B>  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel family merge`

```text
Join two sessions into one family

Usage: simtel family merge [OPTIONS] <A> <B>

Arguments:
  <A>  
  <B>  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel family representative`

```text
Use this session as its family's representative

Usage: simtel family representative [OPTIONS] <SESSION>

Arguments:
  <SESSION>  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel family undo`

```text
Deactivate an override by its number

Usage: simtel family undo [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel family log`

```text
Show overrides and the audit log

Usage: simtel family log [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
  -h, --help           Print help
```

### `simtel reference`

```text
Create, list, retire, validate and select references

Usage: simtel reference <COMMAND>

Commands:
  create    Create a reference from a consistent interval
  partial   Create a partial-inspection reference over FROM..TO seconds of an interval
  list      List references with their status and validation result
  retire    Retire a reference (telemetry and the record are kept)
  validate  Re-validate every active reference; orphan those whose inputs changed
  select    Set the shared selection: primary first, then up to three overlays
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

#### `simtel reference create`

```text
Create a reference from a consistent interval

Usage: simtel reference create [OPTIONS] <SESSION> <INTERVAL>

Arguments:
  <SESSION>   
  <INTERVAL>  Interval key (see `simtel intervals`)

Options:
      --label <LABEL>                [default: ""]
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel reference partial`

```text
Create a partial-inspection reference over FROM..TO seconds of an interval

Usage: simtel reference partial [OPTIONS] --from <FROM> --to <TO> <SESSION> <INTERVAL>

Arguments:
  <SESSION>   
  <INTERVAL>  

Options:
      --from <FROM>                  Start, seconds since the recording start
      --to <TO>                      End, seconds since the recording start
      --label <LABEL>                [default: ""]
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel reference list`

```text
List references with their status and validation result

Usage: simtel reference list [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --json           
  -h, --help           Print help
```

#### `simtel reference retire`

```text
Retire a reference (telemetry and the record are kept)

Usage: simtel reference retire [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel reference validate`

```text
Re-validate every active reference; orphan those whose inputs changed

Usage: simtel reference validate [OPTIONS]

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

#### `simtel reference select`

```text
Set the shared selection: primary first, then up to three overlays

Usage: simtel reference select [OPTIONS] [IDS]...

Arguments:
  [IDS]...  

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
```

### `simtel compare`

```text
Offline comparison of one interval with 1-4 references; writes a report

Usage: simtel compare [OPTIONS] --ref <REFS> --out <OUT> <SESSION> <INTERVAL>

Arguments:
  <SESSION>   
  <INTERVAL>  Interval key of the current session (see `simtel intervals`)

Options:
      --ref <REFS>                     Reference ID (repeat: primary first, then up to three overlays)
      --partial-start <PARTIAL_START>  Partial inspection: current start, seconds since recording start
      --out <OUT>                      Output directory (report.json, traces.csv, events.csv)
      --store <STORE>                  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>    Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                           Print help
```

### `simtel cache`

```text
Derived cache statistics and cleanup

Usage: simtel cache <COMMAND>

Commands:
  stats  Show entries and bytes of the derived cache
  clear  Remove every cache entry (references and selection are kept)
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

#### `simtel cache stats`

```text
Show entries and bytes of the derived cache

Usage: simtel cache stats [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
  -h, --help           Print help
```

#### `simtel cache clear`

```text
Remove every cache entry (references and selection are kept)

Usage: simtel cache clear [OPTIONS]

Options:
      --store <STORE>                Store directory [env: SIMTEL_STORE; default: platform data dir]
      --lock-timeout <LOCK_TIMEOUT>  Seconds a write waits for another writer's store lock [default: 30]
  -h, --help                         Print help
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
