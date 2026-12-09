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

### `simtel doctor`

```text
Check environment and store health

Usage: simtel doctor [OPTIONS]

Options:
      --store <STORE>  Store directory [env: SIMTEL_STORE; default: platform data dir]
      --deep           Verify every chunk of every session
      --json           
  -h, --help           Print help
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
