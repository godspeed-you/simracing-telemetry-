//! `simtel` — Simracing Telemetry command-line interface (v0.0.4 candidate).
//!
//! See `docs/CLI.md` for the full reference.

/// `println!` that exits quietly when stdout is a closed pipe (e.g. `| head`).
macro_rules! outln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        if let Err(e) = writeln!(std::io::stdout(), $($t)*) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
            eprintln!("error writing output: {e}");
            std::process::exit(2);
        }
    }};
}

mod metrics;
mod native;
mod refcmd;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;
use telemetry_core::canonical::MappingTable;
use telemetry_core::capability::{CanonicalStatus, CapabilityReport};
use telemetry_core::channel::{ChannelStatus, QualityFlag};
use telemetry_core::session::{LapCertainty, Session, SessionId, SessionMeta};
use telemetry_core::source::SourceEvent;
use telemetry_inventory::{InventoryLimits, RecordingStatus};
use telemetry_motec::{IdentityOverrides, ImportOptions, InputFile, import_ld};
use telemetry_replay::clock::{RealClock, VirtualClock};
use telemetry_replay::{Control, Fault, ReplayConfig, ScheduledControl, Speed, TraceHasher};
use telemetry_storage::{InsertOutcome, Store, StoreOptions};

type CliResult<T> = Result<T, String>;

#[derive(Parser, Debug)]
#[command(
    name = "simtel",
    version,
    about = "Simracing Telemetry: import, inspect, store and replay telemetry (local only)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args, Debug, Clone)]
struct StoreArg {
    /// Store directory [env: SIMTEL_STORE; default: platform data dir]
    #[arg(long)]
    store: Option<PathBuf>,
}

/// Store argument of commands that write to the store.
#[derive(Args, Debug, Clone)]
struct WriteStoreArg {
    #[command(flatten)]
    store: StoreArg,
    /// Seconds a write waits for another writer's store lock
    #[arg(long, default_value_t = 30.0, value_parser = parse_lock_timeout)]
    lock_timeout: f64,
}

fn parse_lock_timeout(s: &str) -> Result<f64, String> {
    let v: f64 = s.parse().map_err(|_| format!("{s:?} is not a number"))?;
    if v.is_finite() && (0.0..=3600.0).contains(&v) {
        Ok(v)
    } else {
        Err("must be between 0 and 3600 seconds".into())
    }
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Inventory a directory or .7z archive of recordings (read-only)
    Inventory {
        path: PathBuf,
        #[arg(long)]
        json: bool,
        /// Write the JSON report to this file
        #[arg(long)]
        out: Option<PathBuf>,
        /// Maximum size of a single entry (MiB)
        #[arg(long, default_value_t = 2048)]
        max_entry_mib: u64,
        /// LD/LDX entries above this size (MiB) are listed, not parsed
        #[arg(long, default_value_t = 512)]
        max_parse_mib: u64,
        /// 7z decoder threads (resource policy: <= 4)
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=4))]
        threads: u32,
    },
    /// Extract selected entries of a .7z archive safely (no overwrite)
    Extract {
        archive: PathBuf,
        #[arg(long)]
        dest: PathBuf,
        /// Substring filter on entry paths (repeatable; default: all)
        #[arg(long)]
        include: Vec<String>,
        #[arg(long, default_value_t = 2048)]
        max_entry_mib: u64,
    },
    /// Import an LD file (and its .ldx sidecar) into the store
    Import(ImportArgs),
    /// Show channel inventory and capabilities of an LD file or stored session
    Inspect {
        /// Path to an .ld file, or a session ID (s-...)
        target: String,
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
        /// Show personal fields (driver, comment) instead of redacting them
        #[arg(long)]
        show_personal: bool,
        /// Include per-channel value statistics (decodes all samples)
        #[arg(long)]
        stats: bool,
        #[arg(long)]
        mapping: Option<PathBuf>,
    },
    /// List stored sessions
    List {
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Verify checksums of a stored session
    Verify {
        session: String,
        #[command(flatten)]
        store: StoreArg,
    },
    /// Export a stored session (manifest.json + data.stdata)
    Export {
        session: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        include_personal: bool,
        #[command(flatten)]
        store: StoreArg,
    },
    /// Replay a stored session through the deterministic replay engine
    Replay(ReplayArgs),
    /// Serve the dashboard and replay stream over HTTP/WebSocket (SPEC-002, replay only)
    Serve(ServeArgs),
    /// Pairing of a running server (four-digit PIN mode; local only)
    #[command(subcommand)]
    Pairing(PairingCmd),
    /// Check environment and store health
    Doctor {
        #[command(flatten)]
        store: WriteStoreArg,
        /// Verify every chunk of every session
        #[arg(long)]
        deep: bool,
        #[arg(long)]
        json: bool,
    },
    /// Write a deterministic SYNTHETIC LD/LDX fixture (test data, not a recording)
    SynthLd {
        #[arg(long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value_t = Profile::Small)]
        profile: Profile,
        /// laps/laps-alt: also write the SYNTHETIC track geometry (import it
        /// with `simtel track import`)
        #[arg(long)]
        geometry_out: Option<PathBuf>,
    },
    /// Track geometry for the map (local files only; ADR-0010)
    #[command(subcommand)]
    Track(TrackCmd),
    /// Migrate a v0.0.2 store (catalog 1) to catalog 2 (explicit, transactional)
    Migrate {
        #[command(flatten)]
        store: WriteStoreArg,
        /// Copy the v1 catalog into this directory first (rollback = restore it)
        #[arg(long)]
        backup: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Index relations and interval facts of sessions (default: all)
    Analyze {
        sessions: Vec<String>,
        #[command(flatten)]
        store: WriteStoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Show classified intervals (laps-1) with their reasons
    Intervals {
        session: Option<String>,
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Show recording relations and families (overlap-1)
    Relations {
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Show or assign the layout identity of a session
    Layout {
        #[command(subcommand)]
        op: refcmd::LayoutOp,
    },
    /// Owner overrides of recording families
    Family {
        #[command(subcommand)]
        op: refcmd::FamilyOp,
    },
    /// Create, list, retire, validate and select references
    Reference {
        #[command(subcommand)]
        op: refcmd::RefOp,
    },
    /// Offline comparison of one interval with 1-4 references; writes a report
    Compare {
        session: String,
        /// Interval key of the current session (see `simtel intervals`)
        interval: String,
        /// Reference ID (repeat: primary first, then up to three overlays)
        #[arg(long = "ref", required = true)]
        refs: Vec<String>,
        /// Partial inspection: current start, seconds since recording start
        #[arg(long)]
        partial_start: Option<f64>,
        /// Output directory (report.json, traces.csv, events.csv)
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Derived cache statistics and cleanup
    Cache {
        #[command(subcommand)]
        op: refcmd::CacheOp,
    },
    /// Record raw AC EVO shared-memory regions (Windows; read-only)
    RawRecord(native::RawRecordArgs),
    /// Verify and summarize a raw recording (exit 1 on an integrity issue)
    RawInspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Verify a raw recording and decode it with the native decoder
    /// (raw replay without a store; see `import` to store it)
    RawDecode {
        file: PathBuf,
        #[arg(long)]
        json: bool,
        /// Decode a known interface version of an untested game build
        /// (every channel unverified)
        #[arg(long)]
        accept_untested_build: bool,
        /// Diagnostic statistics of every non-personal ledger field,
        /// including unvalidated candidates (private output)
        #[arg(long)]
        fields: bool,
        /// ABI research: write the ledger fields of every unique
        /// observation as CSV files into this new directory (private
        /// output; keep it outside the repository)
        #[arg(long, value_name = "DIR")]
        dump_fields: Option<PathBuf>,
    },
    /// Print the AC EVO ABI ledger and the decoded channel matrix
    AcevoAbi {
        #[arg(long)]
        json: bool,
        /// The published ledger document (docs/abi/)
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Profile {
    Small,
    Representative,
    /// Export-shaped channel names for dashboard tests (SPEC-002), 120 s
    Dashboard,
    /// Four laps of a 5.2 km synthetic circuit with LDX markers and a
    /// respawn in the last lap (SPEC-003 reference tests), ~406 s
    Laps,
    /// Four further laps of the same circuit (other lines and noise)
    LapsAlt,
}

#[derive(Args, Debug)]
struct ImportArgs {
    /// MoTeC LD file, or a native raw recording (.straw)
    file: PathBuf,
    /// Raw recordings: decode a known interface version of an untested
    /// game build (every channel unverified)
    #[arg(long)]
    accept_untested_build: bool,
    /// Explicit LDX sidecar (default: same name with .ldx, if present)
    #[arg(long, conflicts_with = "no_ldx")]
    ldx: Option<PathBuf>,
    #[arg(long)]
    no_ldx: bool,
    #[command(flatten)]
    store: WriteStoreArg,
    /// Simulator name asserted by the user (never inferred)
    #[arg(long)]
    simulator: Option<String>,
    #[arg(long)]
    simulator_build: Option<String>,
    #[arg(long)]
    layout: Option<String>,
    /// Record the parent folder names (`<car>/<layout>/file.ld`) as layout
    /// evidence (names only, never the path)
    #[arg(long)]
    layout_from_folder: bool,
    /// Skip the post-import analysis (relations index, interval facts)
    #[arg(long)]
    no_analyze: bool,
    /// Mapping rules JSON (see docs/CLI.md)
    #[arg(long)]
    mapping: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct ReplayArgs {
    session: String,
    #[command(flatten)]
    store: StoreArg,
    /// 0.01..1000 (e.g. 0.1, 1, 10) or `unpaced`
    #[arg(long, default_value = "1")]
    speed: String,
    /// Replay N times in total (loop)
    #[arg(long)]
    loops: Option<u32>,
    /// Start time (s)
    #[arg(long)]
    from: Option<f64>,
    /// End time (s)
    #[arg(long)]
    to: Option<f64>,
    /// Replay only lap index N (0-based; uncertain laps are labelled)
    #[arg(long, conflicts_with_all = ["from", "to"])]
    lap: Option<usize>,
    /// Channel indices (comma-separated)
    #[arg(long, value_delimiter = ',')]
    channels: Option<Vec<u32>>,
    /// Inject a gap FROM_S:TO_S[:CH,CH...]
    #[arg(long)]
    gap: Vec<String>,
    /// Inject a disconnect AT_S:DURATION_S
    #[arg(long)]
    disconnect: Vec<String>,
    /// Scripted control at replay-clock time: `pause@S`, `resume@S`,
    /// `seek@S=TARGET_S`, `speed@S=FACTOR`, `cancel@S`
    #[arg(long)]
    at: Vec<String>,
    /// Use the deterministic virtual clock (no real-time waiting)
    #[arg(long)]
    virtual_clock: bool,
    /// Event output
    #[arg(long, value_enum, default_value_t = OutputMode::Summary)]
    output: OutputMode,
    /// Stop printing JSONL after N events (summary still complete)
    #[arg(long, default_value_t = 1000)]
    max_print: u64,
    /// Output queue capacity (events)
    #[arg(long, default_value_t = 64)]
    queue: usize,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct ServeArgs {
    #[command(flatten)]
    store: StoreArg,
    /// Listen address (loopback by default; a private LAN address needs --lan)
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: std::net::SocketAddr,
    /// Explicit LAN mode: pairing required for every browser
    #[arg(long)]
    lan: bool,
    /// Permit binding 0.0.0.0/:: in LAN mode (needs --allowed-host)
    #[arg(long)]
    allow_wildcard_bind: bool,
    /// Permit a LAN-mode bind to a public, CGNAT or link-local address
    #[arg(long)]
    allow_non_private_bind: bool,
    /// Extra Host/Origin name accepted, e.g. rig.local:8080 (repeatable)
    #[arg(long = "allowed-host")]
    allowed_hosts: Vec<String>,
    /// Allow replay control from browsers paired with the operator code
    #[arg(long)]
    browser_control: bool,
    /// PEM certificate chain for HTTPS/WSS (with --tls-key)
    #[arg(long, requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    /// PEM private key for HTTPS/WSS (with --tls-cert)
    #[arg(long, requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// Maximum streaming browser clients (1..=64)
    #[arg(long, default_value_t = 8)]
    max_clients: usize,
    /// Maximum channels per client subscription (1..=256)
    #[arg(long, default_value_t = 256)]
    max_channels: usize,
    /// Maximum concurrent HTTP connections (4..=1024)
    #[arg(long, default_value_t = 64)]
    max_connections: usize,
    /// Refuse to load sessions with more samples than this
    #[arg(long, default_value_t = 200_000_000)]
    max_session_samples: u64,
    /// Select this session at startup (in-process owner control)
    #[arg(long)]
    session: Option<String>,
    /// Start playing the --session immediately
    #[arg(long)]
    autoplay: bool,
    /// Initial replay speed (0.25, 0.5, 1, 2, 5, 10)
    #[arg(long, default_value_t = 1.0)]
    speed: f64,
    /// Async worker threads (1..=4)
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u16).range(1..=4))]
    threads: u16,
    /// Print the startup information as one JSON line
    #[arg(long)]
    json: bool,
    /// Pairing: four-digit single-use PINs (default for loopback and private
    /// LAN binds) or high-entropy codes (required for wildcard/non-private)
    #[arg(long, value_enum)]
    pairing: Option<PairingArg>,
    /// How long a set of PINs is valid, in minutes (1..=30)
    #[arg(long, default_value_t = 5)]
    pairing_window: u64,
    /// Development/benchmark: total vehicles of a SYNTHETIC field on
    /// synthetic sessions with synthetic geometry (0 = off, max 60)
    #[arg(long, default_value_t = 0)]
    synthetic_field: usize,
    /// What the server shows: stored replays, or live native Assetto
    /// Corsa EVO telemetry (Windows; read-only shared memory)
    #[arg(long, value_enum, default_value_t = SourceArg::Replay)]
    source: SourceArg,
    /// Live source: polling rate of the shared memory (1..=1000 Hz)
    #[arg(long, default_value_t = 200)]
    acevo_hz: u32,
    /// Live source: also record the raw data into a new file in DIR
    #[arg(long, value_name = "DIR")]
    record: Option<PathBuf>,
    /// Live source: stop recording at this file size (the live view goes on)
    #[arg(long, default_value_t = 4096)]
    record_max_mib: u64,
    /// Live source: decode a known interface version of an untested game
    /// build (every channel unverified)
    #[arg(long)]
    accept_untested_build: bool,
    /// Development: a SYNTHETIC game instead of AC EVO
    /// (`start=S,pause=A-B,exit=S,restart=S,build=X`)
    #[arg(long, hide = true)]
    acevo_synthetic: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum SourceArg {
    Replay,
    Acevo,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum PairingArg {
    Pin,
    Code,
}

#[derive(Subcommand, Debug)]
enum TrackCmd {
    /// Validate and store a geometry file (simtel-geometry-1) in the store
    Import {
        file: PathBuf,
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// List stored geometries
    List {
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum PairingCmd {
    /// Start pairing again on the running `simtel serve` of this store: new
    /// PINs, new window, failure counters and lockout cleared (local only)
    Rearm {
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Show the pairing state of the running server (no PINs)
    Status {
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum OutputMode {
    Summary,
    Jsonl,
}

fn default_store() -> PathBuf {
    if let Some(p) = std::env::var_os("SIMTEL_STORE") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    if let Some(p) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(p).join("simracing-telemetry");
    }
    if let Some(p) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(p).join("simracing-telemetry");
    }
    if let Some(h) = std::env::var_os("HOME") {
        return PathBuf::from(h).join(".local/share/simracing-telemetry");
    }
    PathBuf::from("simtel-store")
}

fn store_options(a: &WriteStoreArg) -> StoreOptions {
    StoreOptions {
        lock_timeout: std::time::Duration::from_secs_f64(a.lock_timeout),
        hook: debug_pause_hook(),
        ..StoreOptions::default()
    }
}

/// Test aid for multi-process concurrency tests: with
/// `SIMTEL_DEBUG_PAUSE_AT=tmp|renamed[:MILLIS]` an import announces the sync
/// point on stderr and sleeps there (default 60 s) while holding the store
/// write lock. Has no other effect.
fn debug_pause_hook() -> telemetry_storage::SyncHook {
    use telemetry_storage::{SyncHook, SyncPoint};
    let Ok(v) = std::env::var("SIMTEL_DEBUG_PAUSE_AT") else {
        return SyncHook::default();
    };
    let (point, ms) = v.split_once(':').unwrap_or((v.as_str(), "60000"));
    let point = match point {
        "tmp" => SyncPoint::TmpWritten,
        "renamed" => SyncPoint::Renamed,
        _ => return SyncHook::default(),
    };
    let ms: u64 = ms.parse().unwrap_or(60_000).min(600_000);
    SyncHook(Some(std::sync::Arc::new(move |p| {
        if p == point {
            eprintln!("simtel-debug: paused at {p:?}");
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    })))
}

/// Recovery is never silent: report what was removed or found damaged.
fn report_recovery(rep: &telemetry_storage::ReconcileReport) {
    if !rep.is_clean() {
        eprintln!(
            "store reconciliation: removed {} tmp file(s), {} orphan data file(s); damaged sessions: {:?}",
            rep.removed_tmp_files.len(),
            rep.removed_orphan_data_files.len(),
            rep.damaged_sessions
        );
    }
}

/// Read-only handle: no lock, no recovery, never modifies the store.
fn open_store_ro(a: &StoreArg) -> CliResult<Store> {
    let root = a.store.clone().unwrap_or_else(default_store);
    Store::open_read_only(&root, StoreOptions::default()).map_err(|e| e.to_string())
}

/// Read-write handle (runs recovery under the store write lock).
fn open_store(a: &WriteStoreArg) -> CliResult<Store> {
    let root = a.store.store.clone().unwrap_or_else(default_store);
    let (st, rep) = Store::open(&root, store_options(a)).map_err(|e| e.to_string())?;
    report_recovery(&rep);
    Ok(st)
}

fn parse_session(s: &str) -> CliResult<SessionId> {
    SessionId::parse(s).ok_or_else(|| format!("invalid session id {s:?} (expected s-<16 hex>)"))
}

fn read_limited(p: &Path, max: u64) -> CliResult<Vec<u8>> {
    let md = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if md.len() > max {
        return Err(format!("{}: larger than {max} bytes", p.display()));
    }
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn load_mapping(p: &Option<PathBuf>) -> CliResult<MappingTable> {
    match p {
        None => Ok(MappingTable::builtin_empty()),
        Some(p) => {
            let b = read_limited(p, 4 << 20)?;
            let t: MappingTable =
                serde_json::from_slice(&b).map_err(|e| format!("mapping file: {e}"))?;
            t.validate()?;
            Ok(t)
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn import_file(
    file: &Path,
    ldx: Option<&Path>,
    opts: &ImportOptions,
) -> CliResult<(Session, Option<PathBuf>)> {
    let ld = read_limited(file, opts.ld_limits.max_file_bytes)?;
    let side = match ldx {
        Some(p) => Some(p.to_path_buf()),
        None => {
            let c = file.with_extension("ldx");
            c.is_file().then_some(c)
        }
    };
    let side_bytes = match &side {
        Some(p) => Some(read_limited(p, opts.ldx_limits.max_bytes as u64)?),
        None => None,
    };
    let ld_name = file_name(file);
    let ldx_name = side.as_deref().map(file_name);
    let s = import_ld(
        InputFile {
            file_name: &ld_name,
            bytes: &ld,
        },
        side_bytes.as_deref().map(|b| InputFile {
            file_name: ldx_name.as_deref().unwrap_or(""),
            bytes: b,
        }),
        opts,
    )
    .map_err(|e| format!("{}: {e}", file.display()))?;
    Ok((s, side))
}

fn cmd_import(a: ImportArgs) -> CliResult<()> {
    if native::is_raw_recording(&a.file) {
        // A native raw recording is decoded by its own versioned decoder
        // into native_raw sessions; it is never treated as a MoTeC file.
        if a.ldx.is_some() || a.mapping.is_some() || a.layout.is_some() || a.layout_from_folder {
            return Err(
                "--ldx, --mapping, --layout and --layout-from-folder apply to MoTeC files, not to raw recordings"
                    .into(),
            );
        }
        return native::import_raw(&a.file, &a.store, a.accept_untested_build, a.json);
    }
    let opts = ImportOptions {
        mapping: load_mapping(&a.mapping)?,
        identity: IdentityOverrides {
            simulator: a.simulator.clone(),
            simulator_build: a.simulator_build.clone(),
            layout: a.layout.clone(),
            ..IdentityOverrides::default()
        },
        ..ImportOptions::default()
    };
    let (session, side) = if a.no_ldx {
        let ld = read_limited(&a.file, opts.ld_limits.max_file_bytes)?;
        let name = file_name(&a.file);
        (
            import_ld(
                InputFile {
                    file_name: &name,
                    bytes: &ld,
                },
                None,
                &opts,
            )
            .map_err(|e| e.to_string())?,
            None,
        )
    } else {
        import_file(&a.file, a.ldx.as_deref(), &opts)?
    };
    let mut st = open_store(&a.store)?;
    let t = Instant::now();
    let evidence = if a.layout_from_folder {
        refcmd::folder_evidence(&a.file)
    } else {
        telemetry_storage::ImportEvidence::default()
    };
    let out = st
        .insert_session_with(&session, &evidence)
        .map_err(|e| e.to_string())?;
    // Damaged sessions were already reported when the store was opened.
    let mut rec = st.take_recovery_report();
    rec.damaged_sessions.clear();
    report_recovery(&rec);
    let m = &session.meta;
    let report = json!({
        "outcome": match &out { InsertOutcome::Imported(_) => "imported", InsertOutcome::AlreadyPresent(_) => "already_present" },
        "session_id": out.id().as_str(),
        "source_sha256": m.source.primary_sha256(),
        "ldx": side.as_ref().map(|p| file_name(p)),
        "ldx_status": m.source.files.iter().find(|f| f.role == "ldx").map(|f| f.status.clone()),
        "channels": m.channels.len(),
        "samples": session.total_samples(),
        "duration_s": m.duration_ns as f64 / 1e9,
        "laps": m.laps.len(),
        "synthetic": m.source.synthetic,
        "store_ms": t.elapsed().as_millis(),
        "notes": m.notes,
        "layout_folder": evidence.layout_folder,
    });
    let analysis = (!a.no_analyze).then(|| refcmd::post_import(st, out.id().as_str()));
    let mut report = report;
    if let Some(an) = &analysis {
        report["analysis"] = an.clone();
    }
    if a.json {
        outln!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        outln!(
            "{} {} ({} channels, {} samples, {:.1} s, {} laps{})",
            report["outcome"].as_str().unwrap_or(""),
            out.id(),
            m.channels.len(),
            session.total_samples(),
            m.duration_ns as f64 / 1e9,
            m.laps.len(),
            if m.source.synthetic {
                ", SYNTHETIC"
            } else {
                ""
            }
        );
        for n in &m.notes {
            outln!("  note: {n}");
        }
        if let Some(an) = &analysis {
            outln!("  analysis: {an}");
        }
    }
    Ok(())
}

fn flag_str(q: &QualityFlag) -> String {
    match q {
        QualityFlag::UnitUnknown => "unit-unknown".into(),
        QualityFlag::UnitCaveat { .. } => "unit-caveat".into(),
        QualityFlag::ConversionAmbiguous { .. } => "conversion-ambiguous".into(),
        QualityFlag::ConversionInvalid { .. } => "conversion-invalid".into(),
        QualityFlag::DatatypeAmbiguous { .. } => "datatype-ambiguous".into(),
        QualityFlag::Truncated {
            declared,
            available,
        } => format!("truncated({available}/{declared})"),
        QualityFlag::MappingUnverified { .. } => "mapping-unverified".into(),
        QualityFlag::RateUnknown => "rate-unknown".into(),
        QualityFlag::Note { note } => note.clone(),
    }
}

fn channel_stats(s: &Session) -> Vec<serde_json::Value> {
    s.channels
        .iter()
        .map(|c| {
            let (mut min, mut max, mut sum, mut valid, mut invalid) =
                (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0u64, 0u64);
            for i in 0..c.len() {
                match c.value(i) {
                    Some((v, telemetry_core::sample::SampleValidity::Valid)) => {
                        min = min.min(v);
                        max = max.max(v);
                        sum += v;
                        valid += 1;
                    }
                    _ => invalid += 1,
                }
            }
            json!({
                "index": c.descriptor.index,
                "name": c.descriptor.source_name,
                "valid": valid,
                "invalid": invalid,
                "min": (valid > 0).then_some(min),
                "max": (valid > 0).then_some(max),
                "mean": (valid > 0).then(|| sum / valid as f64),
                "first": c.value(0).map(|x| x.0).filter(|v| v.is_finite()),
                "last": c.len().checked_sub(1).and_then(|i| c.value(i)).map(|x| x.0).filter(|v| v.is_finite()),
            })
        })
        .collect()
}

fn meta_json(m: &SessionMeta, show_personal: bool) -> serde_json::Value {
    let mut m = m.clone();
    if !show_personal {
        m.identity = m.identity.redacted();
    }
    serde_json::to_value(&m).unwrap_or_default()
}

fn print_inspect(m: &SessionMeta, cap: &CapabilityReport, show_personal: bool) {
    let id = if show_personal {
        m.identity.clone()
    } else {
        m.identity.redacted()
    };
    let v = |a: &Option<telemetry_core::session::Attributed>| {
        a.as_ref()
            .map(|x| format!("{} [{}]", x.value, x.origin))
            .unwrap_or_else(|| "unknown".into())
    };
    outln!("session      {}", m.id);
    outln!("schema       {}", m.schema_version);
    outln!(
        "source       {:?}{} parser={}",
        m.source.kind,
        if m.source.synthetic {
            " (SYNTHETIC)"
        } else {
            ""
        },
        m.source.parser
    );
    for f in &m.source.files {
        outln!(
            "  file       {} {} {} bytes sha256={}",
            f.role,
            f.file_name,
            f.size,
            f.sha256
        );
        outln!("             status: {}", f.status);
    }
    outln!("simulator    {}", v(&id.simulator));
    outln!("car          {}", v(&id.car));
    outln!("venue        {}", v(&id.venue));
    outln!("layout       {}", v(&id.layout));
    outln!("event        {}", v(&id.event));
    outln!("session name {}", v(&id.session_name));
    outln!(
        "recorded     {} {}",
        v(&id.recorded_date),
        v(&id.recorded_time)
    );
    outln!("device       {}", v(&id.device));
    outln!("driver       {}", v(&id.driver));
    outln!("comment      {}", v(&id.comment));
    outln!("duration     {:.3} s", m.duration_ns as f64 / 1e9);
    outln!("mapping      {}", m.source.mapping_version);
    outln!(
        "channels     {} total, {} available, {} unsupported, {} unknown unit",
        cap.source_channels_total,
        cap.source_channels_available,
        cap.source_channels_unsupported.len(),
        cap.source_channels_unknown_unit.len()
    );
    outln!("rates (Hz)   {:?}", cap.rates);
    outln!(
        "\n{:>4}  {:<32} {:<10} {:>6} {:>9} {:<6} {:<10} flags",
        "#",
        "name",
        "unit",
        "Hz",
        "samples",
        "type",
        "canonical"
    );
    for c in &m.channels {
        let status = match &c.status {
            ChannelStatus::Available => String::new(),
            ChannelStatus::Unsupported { reason } => format!(" UNSUPPORTED: {reason}"),
        };
        let flags: Vec<String> = c.quality.iter().map(flag_str).collect();
        outln!(
            "{:>4}  {:<32} {:<10} {:>6} {:>9} {:<6} {:<10} {}{}",
            c.index,
            c.source_name,
            c.source_unit,
            c.nominal_hz().map(|h| h.to_string()).unwrap_or("-".into()),
            c.sample_count,
            c.scalar_type
                .map(|t| format!("{t:?}").to_lowercase())
                .unwrap_or("-".into()),
            c.canonical
                .as_ref()
                .map(|m| m.canonical_id.clone())
                .unwrap_or("-".into()),
            flags.join(","),
            status
        );
    }
    outln!("\nlaps ({})", m.laps.len());
    for l in &m.laps {
        let cert = match &l.certainty {
            LapCertainty::Verified { .. } => "verified".to_string(),
            LapCertainty::Uncertain { reasons } => format!("UNCERTAIN: {}", reasons.join("; ")),
        };
        outln!(
            "  {:>3}  {:>9.3} s .. {:>9.3} s  ({:>8.3} s)  valid={:?} complete={:?}  {}",
            l.index,
            l.start_ns as f64 / 1e9,
            l.end_ns as f64 / 1e9,
            l.duration_ns() as f64 / 1e9,
            l.valid,
            l.complete,
            cert
        );
    }
    let avail = cap.canonical_available();
    outln!(
        "\ncanonical    {avail} of {} canonical channels available",
        cap.canonical.len()
    );
    for (k, s) in &cap.canonical {
        if !matches!(s, CanonicalStatus::Missing) {
            outln!("  {k}: {s:?}");
        }
    }
    if !m.notes.is_empty() {
        outln!("\nnotes");
        for n in &m.notes {
            outln!("  - {n}");
        }
    }
}

fn cmd_inspect(
    target: &str,
    store: &StoreArg,
    json_out: bool,
    show_personal: bool,
    stats: bool,
    mapping: &Option<PathBuf>,
) -> CliResult<()> {
    let session: Session = if let Some(id) = SessionId::parse(target) {
        let st = open_store_ro(store)?;
        st.load(&id).map_err(|e| e.to_string())?
    } else {
        let opts = ImportOptions {
            mapping: load_mapping(mapping)?,
            ..ImportOptions::default()
        };
        import_file(Path::new(target), None, &opts)?.0
    };
    let cap = CapabilityReport::from_channels(&session.meta.channels);
    if json_out {
        let mut v = json!({
            "session": meta_json(&session.meta, show_personal),
            "capabilities": cap,
            "total_samples": session.total_samples(),
        });
        if stats {
            v["channel_stats"] = channel_stats(&session).into();
        }
        outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        print_inspect(&session.meta, &cap, show_personal);
        if stats {
            outln!("\nstatistics (source units)");
            for s in channel_stats(&session) {
                outln!(
                    "  #{:<3} {:<32} valid={} invalid={} min={} max={} mean={}",
                    s["index"],
                    s["name"].as_str().unwrap_or(""),
                    s["valid"],
                    s["invalid"],
                    s["min"],
                    s["max"],
                    s["mean"]
                );
            }
        }
    }
    Ok(())
}

fn cmd_list(store: &StoreArg, json_out: bool) -> CliResult<()> {
    let root = store.store.clone().unwrap_or_else(default_store);
    let l = match Store::open_read_only(&root, StoreOptions::default()) {
        Ok(st) => st.list().map_err(|e| e.to_string())?,
        // Nothing imported yet: an empty list, not an error.
        Err(telemetry_storage::StoreError::NoStore(_)) => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    if json_out {
        outln!("{}", serde_json::to_string_pretty(&l).unwrap_or_default());
        return Ok(());
    }
    outln!(
        "{:<18} {:<9} {:>9} {:>5} {:>9} {:<24} {:<24} source",
        "id",
        "status",
        "duration",
        "ch",
        "laps(unc)",
        "car",
        "venue"
    );
    for s in l {
        outln!(
            "{:<18} {:<9} {:>8.1}s {:>5} {:>4}({:>3}) {:<24} {:<24} {}{}",
            s.id,
            s.status,
            s.duration_s,
            s.channels,
            s.laps,
            s.uncertain_laps,
            s.car.unwrap_or("unknown".into()),
            s.venue.unwrap_or("unknown".into()),
            s.source_file,
            if s.synthetic { " [SYNTHETIC]" } else { "" }
        );
    }
    Ok(())
}

fn secs_to_ns(s: f64) -> CliResult<i64> {
    if !s.is_finite() || !(0.0..=1e7).contains(&s) {
        return Err(format!("invalid time {s}"));
    }
    Ok((s * 1e9).round() as i64)
}

fn parse_at(spec: &str) -> CliResult<ScheduledControl> {
    let (cmd, rest) = spec
        .split_once('@')
        .ok_or_else(|| format!("--at {spec:?}: expected CMD@SECONDS[=ARG]"))?;
    let (t, arg) = match rest.split_once('=') {
        Some((t, a)) => (t, Some(a)),
        None => (rest, None),
    };
    let t: f64 = t.parse().map_err(|_| format!("--at {spec:?}: bad time"))?;
    let at_clock_ns = secs_to_ns(t)? as u64;
    let control = match (cmd, arg) {
        ("pause", None) => Control::Pause,
        ("resume", None) => Control::Resume,
        ("cancel", None) => Control::Cancel,
        ("seek", Some(a)) => Control::Seek(secs_to_ns(
            a.parse()
                .map_err(|_| format!("--at {spec:?}: bad seek target"))?,
        )?),
        ("speed", Some(a)) => {
            Control::SetSpeed(Speed::parse(a).ok_or_else(|| format!("--at {spec:?}: bad speed"))?)
        }
        _ => return Err(format!("--at {spec:?}: unknown control")),
    };
    Ok(ScheduledControl {
        at_clock_ns,
        control,
    })
}

fn cmd_replay(a: ReplayArgs) -> CliResult<()> {
    let id = parse_session(&a.session)?;
    let st = open_store_ro(&a.store)?;
    let t_load = Instant::now();
    let session = Arc::new(st.load(&id).map_err(|e| e.to_string())?);
    let load_ms = t_load.elapsed().as_millis();
    let speed = Speed::parse(&a.speed).ok_or("invalid --speed (0.01..1000 or unpaced)")?;
    let mut range = None;
    let mut lap_note = None;
    if let Some(n) = a.lap {
        let lap =
            session.meta.laps.get(n).ok_or_else(|| {
                format!("lap {n} does not exist ({} laps)", session.meta.laps.len())
            })?;
        if let LapCertainty::Uncertain { reasons } = &lap.certainty {
            lap_note = Some(format!(
                "lap {n} boundaries are UNCERTAIN: {}",
                reasons.join("; ")
            ));
        }
        range = Some((lap.start_ns, lap.end_ns));
    } else if a.from.is_some() || a.to.is_some() {
        let f = secs_to_ns(a.from.unwrap_or(0.0))?;
        let t = match a.to {
            Some(t) => secs_to_ns(t)?,
            None => session.meta.duration_ns,
        };
        range = Some((f, t));
    }
    let mut faults = Vec::new();
    for g in &a.gap {
        let p: Vec<&str> = g.splitn(3, ':').collect();
        if p.len() < 2 {
            return Err(format!("--gap {g:?}: expected FROM:TO[:CH,...]"));
        }
        let f = secs_to_ns(p[0].parse().map_err(|_| format!("--gap {g:?}"))?)?;
        let t = secs_to_ns(p[1].parse().map_err(|_| format!("--gap {g:?}"))?)?;
        let channels = match p.get(2) {
            Some(c) => Some(
                c.split(',')
                    .map(|x| x.trim().parse::<u32>().map_err(|_| format!("--gap {g:?}")))
                    .collect::<CliResult<Vec<_>>>()?,
            ),
            None => None,
        };
        faults.push(Fault::Gap {
            from_ns: f,
            to_ns: t,
            channels,
        });
    }
    for d in &a.disconnect {
        let (x, y) = d
            .split_once(':')
            .ok_or_else(|| format!("--disconnect {d:?}: expected AT:DURATION"))?;
        faults.push(Fault::Disconnect {
            at_ns: secs_to_ns(x.parse().map_err(|_| format!("--disconnect {d:?}"))?)?,
            duration_ns: secs_to_ns(y.parse().map_err(|_| format!("--disconnect {d:?}"))?)?,
        });
    }
    let scripted =
        a.at.iter()
            .map(|s| parse_at(s))
            .collect::<CliResult<Vec<_>>>()?;
    let cfg = ReplayConfig {
        speed,
        looping: a.loops.is_some_and(|n| n > 1),
        max_loops: a.loops,
        range,
        channels: a.channels.clone(),
        faults,
        scripted,
        queue_capacity: a.queue.max(1),
        ..ReplayConfig::default()
    };
    if let Some(n) = &lap_note {
        eprintln!("warning: {n}");
    }
    let before = metrics::Snapshot::take();
    let t0 = Instant::now();
    let mut handle = if a.virtual_clock {
        telemetry_replay::spawn(session.clone(), cfg, VirtualClock::new())
    } else {
        telemetry_replay::spawn(session.clone(), cfg, RealClock::new())
    }
    .map_err(|e| e.to_string())?;
    let stats = handle.stats();
    let mut hasher = TraceHasher::new();
    let mut printed = 0u64;
    let mut gaps = 0u64;
    let mut end = String::new();
    let mut first_sample_t: Option<i64> = None;
    let mut last_sample_t: Option<i64> = None;
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    while let Some(ev) = handle.recv() {
        hasher.update(&ev);
        match &ev {
            SourceEvent::Samples(v) => {
                if first_sample_t.is_none() {
                    first_sample_t = v.first().map(|s| s.t_ns);
                }
                last_sample_t = v.last().map(|s| s.t_ns);
            }
            SourceEvent::Gap { .. } | SourceEvent::Disconnected { .. } => gaps += 1,
            SourceEvent::Ended { reason } => end = format!("{reason:?}"),
            _ => {}
        }
        if a.output == OutputMode::Jsonl && printed < a.max_print {
            use std::io::Write;
            let line = match &ev {
                SourceEvent::Header(h) => json!({"event": "header", "schema": h.schema_version,
                    "mode": h.mode, "epoch": h.epoch, "session": h.session.id, "channels": h.session.channels.len()}),
                other => serde_json::to_value(other).unwrap_or_default(),
            };
            if let Err(e) = writeln!(out, "{line}") {
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    // Consumer went away (e.g. `| head`): stop quietly.
                    std::process::exit(0);
                }
                return Err(format!("writing output: {e}"));
            }
            printed += 1;
        }
    }
    drop(out);
    let wall = t0.elapsed();
    let after = metrics::Snapshot::take();
    let samples = hasher.samples();
    let events = hasher.events();
    let span_s = match (first_sample_t, last_sample_t) {
        (Some(a), Some(b)) => (b - a) as f64 / 1e9,
        _ => 0.0,
    };
    let virt_s = stats
        .clock_ns_at_end
        .load(std::sync::atomic::Ordering::Relaxed) as f64
        / 1e9;
    let summary = json!({
        "session": id.as_str(),
        "speed": speed.label(),
        "clock": if a.virtual_clock { "virtual" } else { "real" },
        "events": events,
        "samples": samples,
        "gap_or_disconnect_events": gaps,
        "ended": end,
        "trace_sha256": hasher.finish(),
        "load_ms": load_ms,
        "wall_s": wall.as_secs_f64(),
        "replay_clock_s": virt_s,
        "stream_span_s": span_s,
        "achieved_speed": if wall.as_secs_f64() > 0.0 && !a.virtual_clock { Some(span_s / wall.as_secs_f64()) } else { None },
        "samples_per_s": if wall.as_secs_f64() > 0.0 { samples as f64 / wall.as_secs_f64() } else { 0.0 },
        "max_lag_ms": stats.max_lag_ns.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6,
        "paused_wakeups": stats.paused_wakeups.load(std::sync::atomic::Ordering::Relaxed),
        "process": metrics::delta_json(&before, &after, wall),
        "lap_note": lap_note,
    });
    // In JSONL mode stdout carries the event stream, so the summary goes to
    // stderr; otherwise the summary (JSON) is the stdout payload.
    if a.output == OutputMode::Jsonl {
        eprintln!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
    } else {
        outln!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
    }
    Ok(())
}

fn cmd_doctor(store: &WriteStoreArg, deep: bool, json_out: bool) -> CliResult<bool> {
    let root = store.store.store.clone().unwrap_or_else(default_store);
    let mut ok = true;
    let mut checks = Vec::new();
    let mut add = |name: &str, pass: bool, detail: String| {
        checks.push(json!({"check": name, "ok": pass, "detail": detail}));
        pass
    };
    add(
        "build",
        true,
        format!(
            "simtel {} schema {} on {}/{} ({} logical CPUs)",
            env!("CARGO_PKG_VERSION"),
            telemetry_core::SCHEMA_VERSION,
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(0)
        ),
    );
    match Store::open(&root, store_options(store)) {
        Err(e) => {
            ok &= add("store-open", false, format!("{}: {e}", root.display()));
        }
        Ok((st, rep)) => {
            add("store-open", true, root.display().to_string());
            ok &= add(
                "reconcile",
                rep.damaged_sessions.is_empty(),
                format!(
                    "removed tmp={} orphans={} damaged={:?}",
                    rep.removed_tmp_files.len(),
                    rep.removed_orphan_data_files.len(),
                    rep.damaged_sessions
                ),
            );
            let ic = st.integrity_check().unwrap_or_else(|e| e.to_string());
            ok &= add("catalog-integrity", ic == "ok", ic);
            let list = st.list().map_err(|e| e.to_string())?;
            add("sessions", true, format!("{} session(s)", list.len()));
            let damaged = st.damaged().unwrap_or_default();
            ok &= add("damaged", damaged.is_empty(), format!("{damaged:?}"));
            if deep {
                for s in &list {
                    let id = parse_session(&s.id)?;
                    let v = st.verify(&id).map_err(|e| e.to_string())?;
                    ok &= add(
                        &format!("verify {}", s.id),
                        v.ok(),
                        format!("{} chunks, errors: {:?}", v.chunks_checked, v.chunk_errors),
                    );
                }
            }
            match telemetry_storage::free_space(&root) {
                Some(f) => {
                    ok &= add(
                        "free-space",
                        f >= 10 << 30,
                        format!(
                            "{:.1} GiB free (policy minimum 10 GiB)",
                            f as f64 / (1u64 << 30) as f64
                        ),
                    )
                }
                None => {
                    add("free-space", true, "unknown on this platform".into());
                }
            }
        }
    }
    add(
        "native-capture",
        true,
        "AC EVO native capture: NOT VALIDATED (ABI unverified; gaming PC required, SPEC-005)"
            .into(),
    );
    if json_out {
        outln!(
            "{}",
            serde_json::to_string_pretty(&json!({"ok": ok, "checks": checks})).unwrap_or_default()
        );
    } else {
        for c in &checks {
            outln!(
                "[{}] {:<22} {}",
                if c["ok"].as_bool() == Some(true) {
                    " ok "
                } else {
                    "FAIL"
                },
                c["check"].as_str().unwrap_or(""),
                c["detail"].as_str().unwrap_or("")
            );
        }
        outln!("overall: {}", if ok { "ok" } else { "problems found" });
    }
    Ok(ok)
}

fn cmd_inventory(
    path: &Path,
    json_out: bool,
    out: &Option<PathBuf>,
    limits: InventoryLimits,
) -> CliResult<()> {
    let t = Instant::now();
    let rep = telemetry_inventory::inventory(path, &limits).map_err(|e| e.to_string())?;
    let j = serde_json::to_string_pretty(&rep).map_err(|e| e.to_string())?;
    if let Some(o) = out {
        std::fs::write(o, &j).map_err(|e| format!("{}: {e}", o.display()))?;
    }
    if json_out {
        outln!("{j}");
        return Ok(());
    }
    outln!(
        "{} {} — {} entries ({} rejected), {:.1} MiB declared, {:.1} s",
        rep.input_kind,
        rep.input_name,
        rep.entries_total,
        rep.entries_rejected,
        rep.declared_bytes_total as f64 / (1 << 20) as f64,
        t.elapsed().as_secs_f64()
    );
    if let Some(h) = &rep.input_sha256 {
        outln!("sha256 {h}");
    }
    outln!("categories {:?}", rep.category_counts);
    for e in rep.entries.iter().filter(|e| e.rejection.is_some()) {
        outln!(
            "  {} {}: {}",
            if e.accepted { "note  " } else { "REJECT" },
            e.path,
            e.rejection.as_deref().unwrap_or("")
        );
    }
    outln!("\nrecordings ({})", rep.recordings.len());
    for r in &rep.recordings {
        let st = match &r.status {
            RecordingStatus::Ok => "ok".to_string(),
            RecordingStatus::Empty(d) => format!("EMPTY ({d})"),
            RecordingStatus::Invalid(d) => format!("INVALID ({d})"),
            RecordingStatus::Skipped(d) => format!("SKIPPED ({d})"),
        };
        let h = r.header.as_ref();
        outln!(
            "  {} [{}] {} bytes, {:.1} s, {} ch ({} unsupported, {} unknown unit), rates {:?}, laps {} ({} uncertain), ldx {}",
            r.path,
            st,
            r.size,
            r.duration_s.unwrap_or(0.0),
            r.channel_count,
            r.unsupported_channels,
            r.unknown_unit_channels,
            r.rates_hz,
            r.laps,
            r.uncertain_laps,
            r.ldx_status.as_deref().unwrap_or("absent")
        );
        if let Some(h) = h {
            outln!(
                "      vehicle={:?} venue={:?} date={:?} time={:?} device={:?} driver_present={} comment_present={}",
                h.vehicle,
                h.venue,
                h.date,
                h.time,
                h.device,
                h.driver_present,
                h.comment_present
            );
        }
    }
    outln!("\nchannel union ({} names)", rep.channel_union.len());
    for (n, a) in &rep.channel_union {
        outln!(
            "  {:<36} units={:?} rates={:?} in {} recording(s)",
            n,
            a.units,
            a.rates_hz,
            a.recordings
        );
    }
    Ok(())
}

fn cmd_serve(a: ServeArgs) -> CliResult<bool> {
    // ADR-0011: first action of `serve`, before the runtime starts threads
    let alloc = telemetry_server::memory::tune_process();
    {
        use telemetry_server::memory::Setting;
        if alloc.mmap_threshold == Setting::Rejected || alloc.arena_max == Setting::Rejected {
            eprintln!(
                "simtel serve: warning: glibc rejected an allocator setting ({alloc:?}); defaults stay in effect"
            );
        }
    }
    use telemetry_server::{ServeConfig, Server, TlsFiles};
    let store = a.store.store.clone().unwrap_or_else(default_store);
    let live_args = (a.source == SourceArg::Acevo).then(|| native::LiveArgs {
        hz: a.acevo_hz,
        record: a.record.clone(),
        record_max_mib: a.record_max_mib,
        accept_untested_build: a.accept_untested_build,
        synthetic: a.acevo_synthetic.clone(),
    });
    match &live_args {
        Some(_) => {
            if a.session.is_some() || a.autoplay {
                return Err("--session and --autoplay select a stored replay; they cannot be combined with --source acevo".into());
            }
            if !(1..=1000).contains(&a.acevo_hz) {
                return Err("--acevo-hz must be 1..=1000".into());
            }
            // The live server needs no recording in the store, but the
            // store directory holds the pairing admin file and later
            // imports: create it if it does not exist yet.
            telemetry_storage::Store::open(&store, StoreOptions::default())
                .map_err(|e| format!("cannot create the store: {e}"))?;
        }
        None => {
            if a.record.is_some() || a.accept_untested_build || a.acevo_synthetic.is_some() {
                return Err(
                    "--record, --accept-untested-build and --acevo-synthetic need --source acevo"
                        .into(),
                );
            }
        }
    }
    let mut cfg = ServeConfig::new(store.clone());
    cfg.bind = a.bind;
    cfg.lan = a.lan;
    cfg.allow_wildcard_bind = a.allow_wildcard_bind;
    cfg.allow_non_private_bind = a.allow_non_private_bind;
    cfg.allowed_hosts = a.allowed_hosts;
    cfg.browser_control = a.browser_control;
    cfg.max_clients = a.max_clients;
    cfg.max_channels = a.max_channels;
    cfg.max_connections = a.max_connections;
    cfg.max_session_samples = a.max_session_samples;
    cfg.initial_session = a.session;
    cfg.autoplay = a.autoplay;
    cfg.initial_speed = a.speed;
    if let (Some(cert), Some(key)) = (a.tls_cert, a.tls_key) {
        cfg.tls = Some(TlsFiles { cert, key });
    }
    cfg.pairing = a.pairing.map(|p| match p {
        PairingArg::Pin => telemetry_server::auth::PairingMode::Pin,
        PairingArg::Code => telemetry_server::auth::PairingMode::Code,
    });
    cfg.pairing_window = std::time::Duration::from_secs(a.pairing_window.saturating_mul(60));
    cfg.synthetic_field = a.synthetic_field;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(usize::from(a.threads))
        .max_blocking_threads(8)
        .thread_name("simtel-serve")
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start runtime: {e}"))?;
    let json_out = a.json;
    let report = rt.block_on(async move {
        let server = Server::bind(cfg.clone()).await.map_err(|e| e.to_string())?;
        // Acquisition starts only after the port is bound; the synthetic
        // game (development) lives as long as the server.
        let mut live = None;
        if let Some(la) = &live_args {
            let l = native::start_live(la)?;
            server.attach_live(l.source).map_err(|e| e.to_string())?;
            live = Some((l.sim, l.recording, l.synthetic));
        }
        let addr = server.local_addr();
        let codes = server.pairing_codes().clone();
        let pin_mode = codes.mode == telemetry_server::auth::PairingMode::Pin;
        if json_out {
            // the owner's terminal output: PINs/codes appear here only
            // (do not redirect it into shared logs)
            outln!(
                "{}",
                json!({
                    "event": "listening",
                    "addr": addr.to_string(),
                    "urls": server.urls(),
                    "mode": if cfg.lan { "lan" } else { "local" },
                    "tls": cfg.tls.is_some(),
                    "browser_control": cfg.browser_control,
                    "dashboard_embedded": Server::has_dashboard(),
                    "pairing": {
                        "mode": codes.mode,
                        "window_s": codes.window.map(|w| w.as_secs()),
                        "local_rearm": server.admin_file().is_some(),
                    },
                    "viewer_code": codes.viewer,
                    "operator_code": codes.operator,
                    "warnings": server.warnings(),
                    "source": if live.is_some() { "acevo" } else { "replay" },
                    "source_synthetic": live.as_ref().is_some_and(|l| l.2),
                    "recording": live.as_ref().and_then(|l| l.1.as_ref()).map(|p| p.display().to_string()),
                })
            );
        } else {
            match &live {
                None => outln!("SIMTEL v{} — REPLAY ONLY (no live simulator source)", env!("CARGO_PKG_VERSION")),
                Some((_, rec, synthetic)) => {
                    outln!(
                        "SIMTEL v{} — LIVE SOURCE: Assetto Corsa EVO, native shared memory (read-only){}",
                        env!("CARGO_PKG_VERSION"),
                        if *synthetic { " — SYNTHETIC GAME (development)" } else { "" }
                    );
                    outln!("Source:       polling at {} Hz; the game may be started before or after this server", a.acevo_hz);
                    outln!(
                        "Recording:    {}",
                        rec.as_ref().map_or("off (use --record DIR)".to_string(), |p| p.display().to_string())
                    );
                    outln!("Status:       unvalidated candidate; channels are marked unverified where the ABI ledger says so");
                }
            }
            outln!();
            for u in server.urls() {
                outln!("Server:       {u}");
            }
            outln!("Store:        {}", store.display());
            outln!(
                "Mode:         {}; browser control {}",
                if cfg.lan { "LAN" } else { "local (loopback only)" },
                if cfg.browser_control { "enabled" } else { "disabled" }
            );
            if !Server::has_dashboard() {
                outln!("Note:         this build has no embedded dashboard (API only)");
            }
            outln!();
            print_pairing(&codes);
            if pin_mode && (codes.viewer.is_some() || codes.operator.is_some()) {
                outln!(
                    "To pair another device later: type \"pair\" here and press Enter, or run\n  simtel pairing rearm --store {}",
                    store.display()
                );
            }
            for w in server.warnings() {
                outln!("WARNING       {w}");
            }
            outln!();
            outln!("Waiting for clients... (Ctrl-C stops)");
        }
        // interactive rearm from the server's own terminal (PIN mode)
        if pin_mode && !json_out && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            let auth = server.auth();
            let _ = std::thread::Builder::new()
                .name("simtel-console".into())
                .spawn(move || {
                    let mut line = String::new();
                    while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
                        let cmd = line.trim().to_ascii_lowercase();
                        line.clear();
                        if cmd == "pair" || cmd == "p" {
                            match auth.rearm() {
                                Ok(c) => {
                                    outln!();
                                    print_pairing(&c);
                                }
                                Err(_) => outln!("pairing could not be started again"),
                            }
                        } else if cmd == "status" {
                            let st = auth.pairing_status();
                            outln!("Pairing:      {} {}", st.state, st.expires_in_s.map(|s| format!("({s} s left)")).unwrap_or_default());
                        } else if !cmd.is_empty() {
                            outln!("commands: pair (new PINs), status");
                        }
                    }
                });
        }
        let report = server.run(shutdown_signal()).await;
        // the synthetic game stops after the server
        drop(live);
        Ok::<_, String>(report)
    })?;
    if report.replay_stopped && report.clients_left == 0 {
        eprintln!("simtel serve: stopped cleanly");
        Ok(true)
    } else {
        eprintln!(
            "simtel serve: stopped with problems (replay stopped: {}, clients left: {})",
            report.replay_stopped, report.clients_left
        );
        Ok(false)
    }
}

/// `simtel track import|list` (ADR-0010).
fn cmd_track(t: TrackCmd) -> CliResult<bool> {
    use telemetry_server::track;
    match t {
        TrackCmd::Import { file, store, json } => {
            let root = store.store.unwrap_or_else(default_store);
            if !root.join("catalog.sqlite").exists() {
                return Err(
                    "no store at this path (import a recording first, or check --store)".into(),
                );
            }
            let b = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let id = track::import_geometry(&root, &b)?;
            let g =
                track::read_geometry(&root, &id).ok_or("stored geometry could not be read back")?;
            if json {
                outln!("{}", json!({"id": id, "geometry": g.descriptor()}));
            } else {
                let gg = &g.geometry;
                outln!(
                    "stored geometry {id}\n  layout {} / {} ({}), {} sections, {} points, provenance {:?}",
                    gg.identity.track,
                    gg.identity.layout,
                    gg.identity.display_name,
                    gg.sections.len(),
                    gg.point_count(),
                    gg.provenance.kind
                );
            }
            Ok(true)
        }
        TrackCmd::List { store, json } => {
            let root = store.store.unwrap_or_else(default_store);
            let all = track::load_geometries(&root);
            if json {
                outln!(
                    "{}",
                    json!(all.iter().map(|g| g.descriptor()).collect::<Vec<_>>())
                );
            } else if all.is_empty() {
                outln!("no stored geometries");
            } else {
                for g in &all {
                    let gg = &g.geometry;
                    outln!(
                        "{}  {}/{} v{}  {}  {:?}  {} points",
                        &g.id[..16],
                        gg.identity.track,
                        gg.identity.layout,
                        gg.version,
                        gg.coordinate_system.id,
                        gg.provenance.kind,
                        gg.point_count()
                    );
                }
            }
            Ok(true)
        }
    }
}

/// PINs or codes for the server terminal (ADR-0009).
fn print_pairing(c: &telemetry_server::auth::PairingCodes) {
    use telemetry_server::auth::PairingMode;
    match c.mode {
        PairingMode::Pin => {
            if let Some(v) = &c.viewer {
                outln!("Viewer PIN:   {v}");
            }
            if let Some(o) = &c.operator {
                outln!("Operator PIN: {o}   (grants replay control; keep private)");
            }
            if c.viewer.is_some() || c.operator.is_some() {
                let m = c.window.map_or(5, |w| w.as_secs() / 60);
                outln!("Pairing available for {m} minutes; each PIN pairs one device.");
            } else {
                outln!(
                    "Pairing:      not needed (local viewers; enable --browser-control for an operator)"
                );
            }
        }
        PairingMode::Code => {
            if let Some(v) = &c.viewer {
                outln!("Viewer code:   {v}   (pair tablets; valid until the server stops)");
            }
            if let Some(o) = &c.operator {
                outln!("Operator code: {o}   (grants replay control; keep private)");
            }
        }
    }
}

/// `simtel pairing rearm|status`: talk to the loopback admin listener of a
/// running server announced in `<store>/serve-admin.json` (ADR-0009 §4).
fn cmd_pairing(p: PairingCmd) -> CliResult<bool> {
    use telemetry_server::admin;
    let (store, json_out, rearm) = match p {
        PairingCmd::Rearm { store, json } => (store, json, true),
        PairingCmd::Status { store, json } => (store, json, false),
    };
    let store = store.store.unwrap_or_else(default_store);
    let f = admin::read_file(&store).map_err(|_| {
        "no running `simtel serve` with PIN pairing found for this store \
         (start it, or check --store)"
            .to_string()
    })?;
    let (status, body) = if rearm {
        admin::request(&f, "POST", "/local/pairing/rearm")
    } else {
        admin::request(&f, "GET", "/local/pairing")
    }
    .map_err(|e| format!("cannot reach the server's local admin port: {e}"))?;
    if status != 200 {
        return Err(format!("server refused ({status}): {body}"));
    }
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| "unexpected answer from the server".to_string())?;
    if json_out {
        outln!("{v}");
    } else if rearm {
        if let Some(x) = v["viewer_pin"].as_str() {
            outln!("Viewer PIN:   {x}");
        }
        if let Some(x) = v["operator_pin"].as_str() {
            outln!("Operator PIN: {x}");
        }
        outln!(
            "Pairing available for {} minutes; previous PINs are invalid.",
            v["window_s"].as_u64().unwrap_or(300) / 60
        );
    } else {
        outln!(
            "Pairing:      {} {}",
            v["pairing"]["state"].as_str().unwrap_or("?"),
            v["pairing"]["expires_in_s"]
                .as_u64()
                .map(|s| format!("({s} s left)"))
                .unwrap_or_default()
        );
        outln!("Sessions:     {}", v["sessions"]);
    }
    Ok(true)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(s) => s,
                Err(_) => {
                    let _ = tokio::signal::ctrl_c().await;
                    return;
                }
            };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn run() -> CliResult<bool> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Inventory {
            path,
            json,
            out,
            max_entry_mib,
            max_parse_mib,
            threads,
        } => {
            let limits = InventoryLimits {
                max_entry_bytes: max_entry_mib << 20,
                max_parse_bytes: max_parse_mib << 20,
                threads,
                ..InventoryLimits::default()
            };
            cmd_inventory(&path, json, &out, limits)?;
        }
        Cmd::Extract {
            archive,
            dest,
            include,
            max_entry_mib,
        } => {
            let limits = InventoryLimits {
                max_entry_bytes: max_entry_mib << 20,
                ..InventoryLimits::default()
            };
            let files = telemetry_inventory::extract(&archive, &dest, &include, &limits)
                .map_err(|e| e.to_string())?;
            outln!(
                "{}",
                serde_json::to_string_pretty(&files).unwrap_or_default()
            );
        }
        Cmd::Import(a) => cmd_import(a)?,
        Cmd::Inspect {
            target,
            store,
            json,
            show_personal,
            stats,
            mapping,
        } => cmd_inspect(&target, &store, json, show_personal, stats, &mapping)?,
        Cmd::List { store, json } => cmd_list(&store, json)?,
        Cmd::Verify { session, store } => {
            let st = open_store_ro(&store)?;
            let v = st
                .verify(&parse_session(&session)?)
                .map_err(|e| e.to_string())?;
            outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            return Ok(v.ok());
        }
        Cmd::Export {
            session,
            out,
            include_personal,
            store,
        } => {
            let st = open_store_ro(&store)?;
            let m = st
                .export(&parse_session(&session)?, &out, include_personal)
                .map_err(|e| e.to_string())?;
            outln!("exported {}", m.display());
        }
        Cmd::Replay(a) => cmd_replay(a)?,
        Cmd::Serve(a) => return cmd_serve(a),
        Cmd::Pairing(p) => return cmd_pairing(p),
        Cmd::Doctor { store, deep, json } => return cmd_doctor(&store, deep, json),
        Cmd::SynthLd {
            out,
            profile,
            geometry_out,
        } => {
            let geometry = match profile {
                Profile::Laps | Profile::LapsAlt => {
                    Some(telemetry_reference::synthld::default_session().geometry)
                }
                _ => None,
            };
            if geometry_out.is_some() && geometry.is_none() {
                return Err("--geometry-out needs --profile laps or laps-alt".into());
            }
            let (ld, ldx) = match profile {
                Profile::Small => {
                    telemetry_motec::synth::generate(telemetry_motec::synth::SynthProfile::SMALL)
                }
                Profile::Representative => telemetry_motec::synth::generate(
                    telemetry_motec::synth::SynthProfile::REPRESENTATIVE,
                ),
                Profile::Dashboard => telemetry_motec::synth::generate_dashboard(120, 40),
                Profile::Laps => {
                    let s = telemetry_reference::synthld::default_session();
                    (s.ld, s.ldx)
                }
                Profile::LapsAlt => {
                    let s = telemetry_reference::synthld::alt_session();
                    (s.ld, s.ldx)
                }
            };
            let ldx_path = out.with_extension("ldx");
            for (path, b) in [(&out, &ld), (&ldx_path, &ldx)] {
                std::fs::write(path, b).map_err(|e| format!("{}: {e}", path.display()))?;
                outln!(
                    "wrote {} ({} bytes, sha256 {}) — SYNTHETIC test data",
                    path.display(),
                    b.len(),
                    telemetry_core::hash::sha256_hex(b)
                );
            }
            if let (Some(p), Some(g)) = (geometry_out, geometry) {
                let b = g.canonical_json();
                std::fs::write(&p, &b).map_err(|e| format!("{}: {e}", p.display()))?;
                outln!(
                    "wrote {} ({} bytes, geometry {}) — SYNTHETIC track geometry",
                    p.display(),
                    b.len(),
                    g.content_id()
                );
            }
        }
        Cmd::Track(t) => return cmd_track(t),
        Cmd::RawRecord(a) => return native::raw_record(&a),
        Cmd::RawInspect { file, json } => return native::raw_inspect(&file, json),
        Cmd::RawDecode {
            file,
            json,
            accept_untested_build,
            fields,
            dump_fields,
        } => {
            if let Some(dir) = dump_fields {
                native::dump_fields(&file, &dir)?;
            }
            return native::raw_decode(&file, json, accept_untested_build, fields);
        }
        Cmd::AcevoAbi { json, markdown } => native::abi(json, markdown)?,
        Cmd::Migrate {
            store,
            backup,
            json,
        } => refcmd::migrate(&store, backup.as_deref(), json)?,
        Cmd::Analyze {
            sessions,
            store,
            json,
        } => refcmd::analyze(&sessions, &store, json)?,
        Cmd::Intervals {
            session,
            store,
            json,
        } => refcmd::intervals(session.as_deref(), &store, json)?,
        Cmd::Relations { store, json } => refcmd::relations(&store, json)?,
        Cmd::Layout { op } => refcmd::layout(op)?,
        Cmd::Family { op } => refcmd::family(op)?,
        Cmd::Reference { op } => refcmd::reference(op)?,
        Cmd::Compare {
            session,
            interval,
            refs,
            partial_start,
            out,
            store,
        } => refcmd::compare_cmd(&session, &interval, &refs, partial_start, &out, &store)?,
        Cmd::Cache { op } => refcmd::cache(op)?,
    }
    Ok(true)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
