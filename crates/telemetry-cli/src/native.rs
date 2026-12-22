//! Native AC EVO commands (SPEC-005A): raw recording, verification,
//! raw replay (decode and import), the ABI ledger report and the live
//! source of `simtel serve --source acevo`.

use crate::CliResult;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use telemetry_acevo::abi::{ACEVO_1_0, AbiProfile, Confidence, PROFILES};
use telemetry_acevo::acquire::{AcquireConfig, AcquireShared, RegionCfg, RegionProvider, run};
use telemetry_acevo::capture::{CaptureMode, RecordOptions, Recorder, header_for};
use telemetry_acevo::decode::{DECODER_VERSION, DecodeOptions, support_matrix};
use telemetry_acevo::devsim::{DevSim, Script};
use telemetry_acevo::import::{FileInfo, ImportLimits, RawReport, decode_recording};
use telemetry_acevo::live::{EVENT_QUEUE, LiveOptions};
use telemetry_acevo::raw::RawReader;
use telemetry_acevo::recorder::RealTicker;
use telemetry_core::session::Session;

/// Largest raw recording the tools read.
const MAX_RAW_BYTES: u64 = 64 << 30;

#[cfg(not(windows))]
const NOT_WINDOWS: &str = "native AC EVO acquisition needs Windows named shared memory; it is not available on this platform. \
     Recorded .straw files can be inspected, decoded, imported and replayed here.";

fn open_reader(file: &Path) -> CliResult<(RawReader<std::io::BufReader<std::fs::File>>, FileInfo)> {
    let f = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    if size > MAX_RAW_BYTES {
        return Err(format!(
            "{}: larger than the {} GiB limit",
            file.display(),
            MAX_RAW_BYTES >> 30
        ));
    }
    let (sha256, _) = telemetry_core::hash::sha256_reader(std::io::BufReader::new(f))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let f = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let rd = RawReader::new(std::io::BufReader::with_capacity(1 << 20, f))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    Ok((
        rd,
        FileInfo {
            file_name: crate::file_name(file),
            sha256,
            size,
        },
    ))
}

fn print_report(rep: &RawReport, file: &FileInfo) {
    outln!("file         {} ({} bytes)", file.file_name, file.size);
    outln!("sha256       {}", file.sha256);
    outln!(
        "format       STRAW001 version {} ({}), {}",
        rep.format_version,
        rep.producer,
        rep.host_os
    );
    outln!(
        "capture      requested {} Hz, mode {}",
        rep.requested_hz,
        rep.capture_mode
            .as_deref()
            .unwrap_or("version 1 (every tick)")
    );
    outln!("frames       {}", rep.frames);
    for (k, n) in &rep.frame_kinds {
        outln!("  {k:<12} {n}");
    }
    outln!("span_s       {:.3}", rep.span_s);
    outln!(
        "integrity    {}",
        match &rep.issue {
            Some(i) => format!("ISSUE: {i}"),
            None => "every frame verified (structure, checksum)".into(),
        }
    );
    outln!(
        "complete     {}{}",
        rep.complete,
        rep.end_reason
            .as_ref()
            .map(|r| format!(" (end: {r})"))
            .unwrap_or_default()
    );
    outln!("monotonic    {}", rep.monotonic);
    outln!(
        "overruns     {} (longest {:.1} ms late)",
        rep.overruns,
        rep.max_late_ms
    );
    if rep.recorder_gaps > 0 {
        outln!(
            "recorder     {} gap(s), {} observation(s) not stored",
            rep.recorder_gaps,
            rep.lost_observations
        );
    }
    for r in &rep.regions {
        outln!(
            "region       {} sizes {:?}: {} snapshots, {} unchanged, {} unavailable, {} inconsistent",
            r.id,
            r.sizes,
            r.snapshots,
            r.unchanged,
            r.unavailable,
            r.inconsistent
        );
        outln!(
            "             polled {:.2} Hz, new data {:.2} Hz, interval p50/p95/p99/max {:.2}/{:.2}/{:.2}/{:.2} ms{}",
            r.observed_hz,
            r.unique_hz,
            f64::from(r.interval.p50_us) / 1e3,
            f64::from(r.interval.p95_us) / 1e3,
            f64::from(r.interval.p99_us) / 1e3,
            f64::from(r.interval.max_us) / 1e3,
            r.counter_hz
                .map(|h| format!(", producer counter {h:.1}/s"))
                .unwrap_or_default()
        );
    }
    if rep.decoded {
        outln!(
            "decoder      {} with {}",
            rep.decoder,
            rep.abi.as_deref().unwrap_or("no ledger identified")
        );
        outln!(
            "compat       {}",
            rep.compat
                .as_ref()
                .map(|c| serde_json::to_string(c).unwrap_or_default())
                .unwrap_or_default()
        );
        if let Some(s) = &rep.decode_stats {
            outln!(
                "observations skipped producer updates {} (not captured; the capture is not lossless), producer resets {}, zero-filled physics {}, stale periods {}, invalid samples {}",
                s.skipped_updates,
                s.producer_resets,
                s.zero_filled,
                s.stale_periods,
                s.invalid_samples
            );
        }
        for s in &rep.sessions {
            outln!(
                "session      {} {} / {} / {} (build {}{}): start {:.2} s, {:.2} s, {} channels, {} samples ({} invalid), {} reset(s)",
                s.id,
                s.car,
                s.track,
                s.layout,
                s.build,
                if s.synthetic { ", SYNTHETIC" } else { "" },
                s.start_s,
                s.duration_s,
                s.channels,
                s.samples,
                s.invalid_samples,
                s.producer_resets
            );
        }
    }
    for n in &rep.notes {
        outln!("note         {n}");
    }
}

/// `simtel raw-inspect`: verify a recording (exit 1 on an integrity issue).
pub fn raw_inspect(file: &Path, json_out: bool) -> CliResult<bool> {
    let (mut rd, info) = open_reader(file)?;
    let header = rd.header().clone();
    let (_, rep) = decode_recording(
        &mut rd,
        &info,
        DecodeOptions::default(),
        &ImportLimits::default(),
        false,
    )
    .map_err(|e| e.to_string())?;
    if json_out {
        let mut v = serde_json::to_value(&rep).unwrap_or_default();
        v["header"] = serde_json::to_value(&header).unwrap_or_default();
        v["sha256"] = json!(info.sha256);
        v["size"] = json!(info.size);
        outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        print_report(&rep, &info);
    }
    Ok(rep.issue.is_none())
}

fn decode_file(
    file: &Path,
    accept_untested_build: bool,
    max_samples: u64,
) -> CliResult<(Vec<Session>, RawReport, FileInfo)> {
    let (mut rd, info) = open_reader(file)?;
    let (sessions, rep) = decode_recording(
        &mut rd,
        &info,
        DecodeOptions {
            accept_untested_build,
        },
        &ImportLimits {
            max_samples,
            ..ImportLimits::default()
        },
        true,
    )
    .map_err(|e| e.to_string())?;
    Ok((sessions, rep, info))
}

/// SHA-256 over the decoded samples of a session (ids, timestamps, value
/// bits, validity): equal for equal input and decoder configuration.
fn session_trace(s: &Session) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for c in &s.channels {
        let _ = writeln!(text, "{} {}", c.descriptor.id, c.len());
        for i in 0..c.len() {
            if let (Some(t), Some((v, q))) = (c.timestamps.at(i), c.value(i)) {
                let _ = writeln!(text, "{t} {:016x} {}", v.to_bits(), q as u8);
            }
        }
    }
    telemetry_core::hash::sha256_hex(text.as_bytes())
}

/// `simtel raw-decode`: verify and decode without touching a store.
pub fn raw_decode(
    file: &Path,
    json_out: bool,
    accept_untested_build: bool,
    fields: bool,
) -> CliResult<bool> {
    let (sessions, rep, info) = decode_file(file, accept_untested_build, 200_000_000)?;
    let traces: Vec<String> = sessions.iter().map(session_trace).collect();
    let field_stats = if fields {
        let (mut rd, _) = open_reader(file)?;
        Some(telemetry_acevo::fields::scan(&mut rd, &ACEVO_1_0, 12).map_err(|e| e.to_string())?)
    } else {
        None
    };
    if json_out {
        let mut v = serde_json::to_value(&rep).unwrap_or_default();
        v["sha256"] = json!(info.sha256);
        v["decode_trace_sha256"] = json!(traces);
        v["channels"] = json!(
            sessions
                .iter()
                .map(crate::channel_stats)
                .collect::<Vec<_>>()
        );
        if let Some(f) = &field_stats {
            v["fields"] = serde_json::to_value(f).unwrap_or_default();
        }
        outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        print_report(&rep, &info);
        for (s, t) in sessions.iter().zip(&traces) {
            outln!("decode trace {} {t}", s.meta.id);
            for c in &s.channels {
                let d = &c.descriptor;
                let (mut lo, mut hi, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0u64);
                for i in 0..c.len() {
                    if let Some((v, q)) = c.value(i)
                        && q == telemetry_core::sample::SampleValidity::Valid
                    {
                        lo = lo.min(v);
                        hi = hi.max(v);
                        n += 1;
                    }
                }
                outln!(
                    "  {:<26} {:>8} valid of {:>8}  [{:.4} .. {:.4}] {}{}",
                    d.id,
                    n,
                    c.len(),
                    lo,
                    hi,
                    d.source_unit,
                    match &d.canonical {
                        Some(m) => format!(
                            "  -> {}{}",
                            m.canonical_id,
                            if m.verified { "" } else { " (unverified)" }
                        ),
                        None => String::new(),
                    }
                );
            }
        }
        if let Some(f) = &field_stats {
            outln!("fields (unique observations; candidate fields are NOT validated):");
            for s in f {
                outln!(
                    "  {:<34}[{:>2}] @{:<5} {:<26} n={:<8} min={:<14} max={:<14} first={:<12} last={:<12} changes={} zeros={} nonfinite={}",
                    s.key,
                    s.index,
                    s.offset,
                    format!("{:?}", s.confidence),
                    s.observations,
                    s.min.map_or("-".into(), |v| format!("{v:.5}")),
                    s.max.map_or("-".into(), |v| format!("{v:.5}")),
                    s.first.map_or("-".into(), |v| format!("{v:.5}")),
                    s.last.map_or("-".into(), |v| format!("{v:.5}")),
                    s.changes,
                    s.zeros,
                    s.non_finite
                );
            }
        }
    }
    Ok(rep.issue.is_none())
}

/// `simtel raw-decode --dump-fields DIR`: CSV export for ABI research.
pub fn dump_fields(file: &Path, dir: &Path) -> CliResult<()> {
    std::fs::create_dir(dir)
        .map_err(|e| format!("{}: {e} (the directory must not exist)", dir.display()))?;
    let (mut rd, _) = open_reader(file)?;
    // up to 12 elements per array field: four wheels x three axes, and the
    // first four entries of the vehicle coordinate table
    let rows =
        telemetry_acevo::fields::dump(&mut rd, &ACEVO_1_0, 12, dir).map_err(|e| e.to_string())?;
    for (region, n) in rows {
        eprintln!(
            "simtel raw-decode: wrote {n} unique {region} observation(s) to {}",
            dir.join(format!("{region}.csv")).display()
        );
    }
    Ok(())
}

/// Whether `file` is a raw recording (by its magic, not its name).
pub fn is_raw_recording(file: &Path) -> bool {
    use std::io::Read as _;
    let mut b = [0u8; 8];
    std::fs::File::open(file)
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok()
        && &b == telemetry_acevo::raw::MAGIC
}

/// `simtel import FILE.straw`: decode and store the native sessions.
pub fn import_raw(
    file: &Path,
    store: &crate::WriteStoreArg,
    accept_untested_build: bool,
    json_out: bool,
) -> CliResult<()> {
    let (sessions, rep, info) = decode_file(file, accept_untested_build, 200_000_000)?;
    if let Some(i) = &rep.issue {
        eprintln!("simtel import: warning: {i}; importing the verified part only");
    }
    if sessions.is_empty() {
        let why = match &rep.compat {
            _ if !rep.decoded => "it does not contain the three AC EVO regions".to_string(),
            Some(c) => format!(
                "nothing could be decoded (compatibility: {})",
                serde_json::to_string(c).unwrap_or_default()
            ),
            None => "nothing could be decoded".to_string(),
        };
        return Err(format!("{}: {why}", file.display()));
    }
    let mut st = crate::open_store(store)?;
    let mut out = Vec::new();
    for s in &sessions {
        let o = st.insert_session(s).map_err(|e| e.to_string())?;
        out.push(json!({
            "outcome": match &o {
                telemetry_storage::InsertOutcome::Imported(_) => "imported",
                telemetry_storage::InsertOutcome::AlreadyPresent(_) => "already_present",
            },
            "session_id": o.id().as_str(),
            "source_kind": "native_raw",
            "car": s.meta.identity.car.as_ref().map(|a| a.value.clone()),
            "venue": s.meta.identity.venue.as_ref().map(|a| a.value.clone()),
            "layout": s.meta.identity.layout.as_ref().map(|a| a.value.clone()),
            "channels": s.meta.channels.len(),
            "samples": s.total_samples(),
            "duration_s": s.meta.duration_ns as f64 / 1e9,
            "synthetic": s.meta.source.synthetic,
            "abi": s.meta.source.mapping_version,
            "notes": s.meta.notes,
        }));
    }
    let mut rec = st.take_recovery_report();
    rec.damaged_sessions.clear();
    crate::report_recovery(&rec);
    if json_out {
        outln!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "source_sha256": info.sha256,
                "complete": rep.complete,
                "issue": rep.issue,
                "sessions": out,
                "analysis": "not run for native sessions (position and timing are not validated; SPEC-005B)",
            }))
            .unwrap_or_default()
        );
    } else {
        for o in &out {
            outln!(
                "{} {} NATIVE AC EVO raw recording ({} channels, {} samples, {:.1} s{})",
                o["outcome"].as_str().unwrap_or(""),
                o["session_id"].as_str().unwrap_or(""),
                o["channels"],
                o["samples"],
                o["duration_s"].as_f64().unwrap_or(0.0),
                if o["synthetic"] == true {
                    ", SYNTHETIC"
                } else {
                    ""
                }
            );
            for n in o["notes"].as_array().into_iter().flatten() {
                outln!("  note: {}", n.as_str().unwrap_or(""));
            }
        }
        if !rep.complete {
            outln!("  note: the recording is incomplete (no End frame or a damaged tail)");
        }
    }
    Ok(())
}

// ----------------------------------------------------------------- ledger

fn confidence(c: Confidence) -> &'static str {
    match c {
        Confidence::Documented => "documented",
        Confidence::IndependentlyCrossChecked => "independently cross-checked",
        Confidence::EmpiricallyCorroborated => "empirically corroborated",
        Confidence::Candidate => "candidate",
        Confidence::Unsupported => "unsupported",
        Confidence::Contradicted => "contradicted",
    }
}

fn esc(s: &str) -> String {
    s.replace('|', "\\|")
}

/// The published ledger of one profile (`docs/abi/<id>.md`).
pub fn ledger_markdown(p: &AbiProfile) -> String {
    use std::fmt::Write as _;
    let mut o = String::new();
    let _ = writeln!(o, "# AC EVO shared-memory ledger `{}`\n", p.id);
    let _ = writeln!(
        o,
        "Generated by `simtel acevo-abi --markdown` from `crates/telemetry-acevo/src/abi.rs`; do not edit by hand. \
         Status: **{}**. Decoder: `{DECODER_VERSION}`.\n",
        p.status
    );
    let _ = writeln!(
        o,
        "- Interface version (static region): `{}`",
        p.interface_version
    );
    let _ = writeln!(o, "- Game builds validated: {}", p.tested_builds.join(", "));
    let _ = writeln!(o, "- Representation: {}", p.packing);
    let _ = writeln!(o, "\n## Evidence base\n");
    for e in p.evidence {
        let _ = writeln!(o, "- {e}");
    }
    let _ = writeln!(o, "\n## Regions\n");
    let _ = writeln!(
        o,
        "| Region | Mapping name | Counter offset | Bytes the decoder needs | Observed view |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|");
    for r in &p.regions {
        let _ = writeln!(
            o,
            "| {} | `{}` | {} | {} | {} |",
            r.id.as_str(),
            p.mapping_name(r.id),
            r.counter.map_or("none".into(), |c| c.to_string()),
            r.extent,
            r.observed_view
        );
    }
    let _ = writeln!(o, "\n## Fields\n");
    let _ = writeln!(
        o,
        "| Key | Offset | Type | Unit and scaling | Convention | Missing / sentinel | Cadence | Provenance | Validation | Open | Confidence |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|---|---|");
    for f in p.fields {
        let ty = format!("{:?}", f.repr).to_lowercase();
        let ty = if f.count > 1 {
            format!("{ty}[{}]", f.count)
        } else {
            ty
        };
        let _ = writeln!(
            o,
            "| `{}`{} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            f.key,
            if f.personal {
                " (personal: never decoded)"
            } else {
                ""
            },
            f.offset,
            ty,
            esc(f.unit),
            esc(f.convention),
            esc(f.sentinel),
            esc(f.cadence),
            esc(f.provenance),
            esc(f.validation),
            esc(f.uncertainty),
            confidence(f.confidence)
        );
    }
    let _ = writeln!(o, "\n## Decoded channels (`{DECODER_VERSION}`)\n");
    let _ = writeln!(
        o,
        "| Channel | Name | Field | Unit | Canonical id | Field confidence | Produced | Mapping verified |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|");
    for c in support_matrix(p) {
        let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
        let _ = writeln!(
            o,
            "| `{}` | {} | `{}`[{}] | {} | {} | {} | {} | {} |",
            s("id"),
            s("name"),
            s("field"),
            c["index"],
            s("unit"),
            if c["canonical"].is_null() {
                "none".into()
            } else {
                format!("`{}`", s("canonical"))
            },
            s("confidence").replace('_', " "),
            if c["produced"] == true { "yes" } else { "no" },
            if c["verified"] == true { "yes" } else { "no" },
        );
    }
    let _ = writeln!(o, "\n## Third-party descriptions (hypotheses only)\n");
    for r in p.references {
        let _ = writeln!(o, "- {r}");
    }
    o
}

/// `simtel acevo-abi`.
pub fn abi(json_out: bool, markdown: bool) -> CliResult<()> {
    if markdown {
        for p in PROFILES {
            outln!("{}", ledger_markdown(p));
        }
    } else if json_out {
        let v: Vec<_> = PROFILES
            .iter()
            .map(|p| json!({"profile": p, "decoder": DECODER_VERSION, "channels": support_matrix(p)}))
            .collect();
        outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        for p in PROFILES {
            outln!(
                "{}  interface {}  builds {}  status {}  decoder {DECODER_VERSION}",
                p.id,
                p.interface_version,
                p.tested_builds.join(","),
                p.status
            );
            for c in support_matrix(p) {
                outln!(
                    "  {:<26} {:<30} {:<26} {}",
                    c["id"].as_str().unwrap_or(""),
                    format!("{}[{}]", c["field"].as_str().unwrap_or(""), c["index"]),
                    c["confidence"].as_str().unwrap_or(""),
                    if c["produced"] == true {
                        "produced"
                    } else {
                        "not produced"
                    }
                );
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------ acquisition

/// Regions from a v0.0.3-style config file, or the ledger's.
fn regions(
    config: Option<&Path>,
    hz: u32,
    prefix: Option<&str>,
) -> CliResult<(AcquireConfig, String)> {
    let Some(config) = config else {
        let mut c = AcquireConfig::for_profile(&ACEVO_1_0, hz);
        if let Some(p) = prefix {
            c = AcquireConfig::for_profile_with_prefix(&ACEVO_1_0, p, hz);
        }
        return Ok((c, ACEVO_1_0.id.to_string()));
    };
    let b = crate::read_limited(config, 1 << 20)?;
    let cfg: telemetry_acevo::region::RecorderConfig =
        serde_json::from_slice(&b).map_err(|e| format!("config: {e}"))?;
    cfg.validate()?;
    let mut c = AcquireConfig::for_profile(&ACEVO_1_0, hz);
    c.regions = cfg
        .regions
        .iter()
        .map(|r| RegionCfg {
            id: r.id.clone(),
            mapping_name: r.mapping_name.clone(),
            counter: r.counter,
            max_bytes: r.max_bytes,
        })
        .collect();
    Ok((c, cfg.schema_label))
}

/// The real region provider of this platform, or the synthetic game.
fn provider(synthetic: Option<&str>) -> CliResult<(Box<dyn RegionProvider>, Option<DevSim>)> {
    if let Some(script) = synthetic {
        let script = Script::parse(script).map_err(|e| format!("--acevo-synthetic: {e}"))?;
        let (sim, p) = telemetry_acevo::devsim::start(script)
            .map_err(|e| format!("cannot start the synthetic game: {e}"))?;
        return Ok((p, Some(sim)));
    }
    #[cfg(windows)]
    {
        Ok((
            Box::new(telemetry_acevo::windows::NamedMappingProvider),
            None,
        ))
    }
    #[cfg(not(windows))]
    {
        Err(NOT_WINDOWS.into())
    }
}

fn free_space(dir: &Path) -> telemetry_acevo::capture::FreeSpace {
    let dir = dir.to_path_buf();
    Box::new(move || {
        #[cfg(windows)]
        {
            telemetry_acevo::windows::free_space(&dir)
        }
        #[cfg(not(windows))]
        {
            telemetry_storage::free_space(&dir)
        }
    })
}

/// Set `stop` on Ctrl-C (a helper thread with its own small runtime).
fn stop_on_ctrl_c(stop: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("simtel-signal".into())
        .spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async {
                    let _ = tokio::signal::ctrl_c().await;
                });
                stop.store(true, Ordering::SeqCst);
            }
        });
}

#[derive(clap::Args, Debug)]
pub struct RawRecordArgs {
    /// Region config JSON as used with v0.0.3 (default: the three AC EVO
    /// regions of the ABI ledger)
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Output file (must not exist)
    #[arg(long)]
    pub out: PathBuf,
    /// Polling rate (1..=1000); the producer's rate is measured, not assumed
    #[arg(long, default_value_t = 100)]
    pub hz: u32,
    /// Stop after this many seconds (Ctrl-C stops earlier)
    #[arg(long, default_value_t = 10)]
    pub seconds: u64,
    /// Stop at this file size
    #[arg(long, default_value_t = 1024)]
    pub max_mib: u64,
    /// Store every observation in full (`unchecked`) or identical ones as
    /// markers (`dedup`, lossless)
    #[arg(long, value_enum, default_value_t = ModeArg::Dedup)]
    pub mode: ModeArg,
    /// Development: read a SYNTHETIC game instead of AC EVO
    /// (`start=S,pause=A-B,exit=S,restart=S,build=X`)
    #[arg(long, hide = true)]
    pub acevo_synthetic: Option<String>,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum, PartialEq, Eq)]
pub enum ModeArg {
    Unchecked,
    Dedup,
}

impl From<ModeArg> for CaptureMode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Unchecked => CaptureMode::Unchecked,
            ModeArg::Dedup => CaptureMode::Dedup,
        }
    }
}

/// `simtel raw-record`: record raw observations. Starts before the game
/// if necessary and follows its restarts.
pub fn raw_record(a: &RawRecordArgs) -> CliResult<bool> {
    let (mut prov, sim) = provider(a.acevo_synthetic.as_deref())?;
    let (mut cfg, label) = regions(
        a.config.as_deref(),
        a.hz,
        sim.as_ref().map(|s| s.prefix.as_str()),
    )?;
    cfg.max_ticks = Some(a.seconds.saturating_mul(u64::from(a.hz)));
    cfg.validate()?;
    let dir = a
        .out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let f = std::fs::File::create_new(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;
    let label = if sim.is_some() {
        "synthetic".to_string()
    } else {
        label
    };
    let header = header_for(
        &cfg.regions,
        a.hz,
        a.mode.into(),
        &label,
        Some(ACEVO_1_0.id),
    );
    let mut rec = Recorder::start(
        std::io::BufWriter::with_capacity(1 << 20, f),
        &header,
        RecordOptions {
            mode: a.mode.into(),
            max_bytes: a.max_mib << 20,
            min_free_bytes: 1 << 30,
            free_space: Some(free_space(&dir)),
            ..RecordOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    stop_on_ctrl_c(stop.clone());
    let shared = AcquireShared::default();
    let rshared = rec.shared();
    let t0 = std::time::Instant::now();
    eprintln!(
        "simtel raw-record: recording {} region(s) at {} Hz for up to {} s (Ctrl-C stops and closes the file properly)",
        cfg.regions.len(),
        a.hz,
        a.seconds
    );
    // The recorder stops on its own at a limit: end acquisition then.
    let watch = {
        let (stop, rs) = (stop.clone(), rshared.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                if rs.is_stopped() {
                    stop.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        })
    };
    let sum = run(
        &cfg,
        prov.as_mut(),
        &mut RealTicker::new(),
        &stop,
        &mut [&mut rec],
        &shared,
    )?;
    stop.store(true, Ordering::SeqCst);
    let _ = watch.join();
    let rsum = rec.close();
    drop(sim);
    let ok = sum.opens > 0 && rsum.lost_observations == 0 && !rsum.status.contains("error");
    outln!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "elapsed_s": t0.elapsed().as_secs_f64(),
            "acquisition": sum,
            "tick_interval": shared.intervals(),
            "recording": rsum,
            "regions_seen": sum.opens > 0,
        }))
        .unwrap_or_default()
    );
    if sum.opens == 0 {
        eprintln!(
            "simtel raw-record: no region was ever readable: is the game running in a session? The file contains only 'unavailable' markers."
        );
    }
    Ok(ok)
}

// ------------------------------------------------------------ live source

/// Options of `serve --source acevo`.
#[derive(Debug)]
pub struct LiveArgs {
    pub hz: u32,
    pub record: Option<PathBuf>,
    pub record_max_mib: u64,
    pub accept_untested_build: bool,
    pub synthetic: Option<String>,
}

/// A started live source and what must stay alive with it.
pub struct LiveStart {
    pub source: Box<dyn telemetry_core::source::LiveSource>,
    pub sim: Option<DevSim>,
    pub recording: Option<PathBuf>,
    pub synthetic: bool,
}

/// `YYYYMMDD-HHMMSS` in UTC from the system clock (file names only).
fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // civil date from days since 1970-01-01 (proleptic Gregorian)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Start acquisition for `serve --source acevo`.
pub fn start_live(a: &LiveArgs) -> CliResult<LiveStart> {
    let (prov, sim) = provider(a.synthetic.as_deref())?;
    let (cfg, _) = regions(None, a.hz, sim.as_ref().map(|s| s.prefix.as_str()))?;
    cfg.validate()?;
    let synthetic = sim.is_some();
    let mut recording = None;
    let recorder = match &a.record {
        None => None,
        Some(dir) => {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let path = dir.join(format!("acevo-{}.straw", utc_stamp()));
            let f =
                std::fs::File::create_new(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let header = header_for(
                &cfg.regions,
                a.hz,
                CaptureMode::Dedup,
                if synthetic { "synthetic" } else { "acevo-live" },
                Some(ACEVO_1_0.id),
            );
            let rec = Recorder::start(
                std::io::BufWriter::with_capacity(1 << 20, f),
                &header,
                RecordOptions {
                    mode: CaptureMode::Dedup,
                    max_bytes: a.record_max_mib << 20,
                    min_free_bytes: 2 << 30,
                    free_space: Some(free_space(dir)),
                    ..RecordOptions::default()
                },
            )
            .map_err(|e| format!("{}: {e}", path.display()))?;
            recording = Some(path);
            Some(rec)
        }
    };
    let live = telemetry_acevo::live::spawn(
        LiveOptions {
            acquire: cfg,
            decode: DecodeOptions {
                accept_untested_build: a.accept_untested_build,
            },
            synthetic,
            event_queue: EVENT_QUEUE,
        },
        prov,
        Box::new(RealTicker::new()),
        recorder,
    )?;
    Ok(LiveStart {
        source: Box::new(live),
        sim,
        recording,
        synthetic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_stamp_has_the_documented_shape() {
        let s = utc_stamp();
        assert_eq!(s.len(), 15);
        assert!(s.as_bytes()[8] == b'-' && s[..8].bytes().all(|b| b.is_ascii_digit()));
        assert!(s.starts_with("20"));
    }

    #[test]
    fn published_ledger_matches_the_table() {
        // docs/abi/<id>.md is generated; keep it identical to the table.
        let p = &ACEVO_1_0;
        let file = format!(
            "{}/../../docs/abi/{}.md",
            env!("CARGO_MANIFEST_DIR"),
            p.id.replace('/', "_")
        );
        let on_disk = std::fs::read_to_string(&file)
            .unwrap_or_else(|e| {
                panic!("{file}: {e}; regenerate with `simtel acevo-abi --markdown`")
            })
            .replace("\r\n", "\n");
        assert_eq!(
            on_disk.trim_end(),
            ledger_markdown(p).trim_end(),
            "docs/abi is stale: regenerate with `simtel acevo-abi --markdown > {file}`"
        );
    }
}
