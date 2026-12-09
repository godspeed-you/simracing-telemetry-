//! Safe inventory of telemetry recordings (SPEC-001 requirement 1).
//!
//! Inputs are a directory (already extracted by the owner) or a `.7z`
//! archive read in-process. Every entry path is validated
//! ([`safety::sanitize_entry_path`]); symlinks/reparse points, oversized
//! entries and nested archives are reported and never followed or
//! extracted. LD/LDX contents are parsed in memory within size limits; the
//! inventory never writes to disk. [`extract`] writes selected entries only,
//! never overwrites, and verifies sizes while streaming.
//!
//! Reports contain no personal data: driver and comment fields are reduced
//! to presence flags, and the absolute input path is not recorded.

pub mod safety;

use safety::{attributes_are_link, dest_path, sanitize_entry_path};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use telemetry_core::capability::CapabilityReport;
use telemetry_core::channel::{ChannelStatus, QualityFlag};
use telemetry_core::hash::sha256_hex;
use telemetry_core::session::LapCertainty;
use telemetry_motec::{ImportOptions, InputFile, import_ld};

#[derive(Clone, Copy, Debug)]
pub struct InventoryLimits {
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    /// LD/LDX entries larger than this are listed but not parsed.
    pub max_parse_bytes: u64,
    /// 7z decoder memory limit (KiB).
    pub memory_limit_kb: usize,
    /// 7z decoder threads (resource policy: <= 4).
    pub threads: u32,
}

impl Default for InventoryLimits {
    fn default() -> Self {
        InventoryLimits {
            max_entries: 100_000,
            max_entry_bytes: 2 << 30,
            max_total_bytes: 20 << 30,
            max_parse_bytes: 512 << 20,
            memory_limit_kb: 1 << 20,
            threads: 2,
        }
    }
}

#[derive(Debug)]
pub enum InventoryError {
    Io(String, std::io::Error),
    Archive(String),
    TooManyEntries(usize),
    TotalTooLarge { total: u64, max: u64 },
    Unsupported(String),
}

impl std::fmt::Display for InventoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InventoryError::Io(c, e) => write!(f, "{c}: {e}"),
            InventoryError::Archive(e) => write!(f, "archive error: {e}"),
            InventoryError::TooManyEntries(n) => write!(f, "more than {n} entries"),
            InventoryError::TotalTooLarge { total, max } => {
                write!(f, "declared total size {total} exceeds limit {max}")
            }
            InventoryError::Unsupported(s) => write!(f, "unsupported input: {s}"),
        }
    }
}

impl std::error::Error for InventoryError {}

fn ioe(c: &str) -> impl FnOnce(std::io::Error) -> InventoryError + '_ {
    move |e| InventoryError::Io(c.to_string(), e)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    LdTelemetry,
    LdxSidecar,
    GameReplay,
    NestedArchive,
    Directory,
    Other,
}

fn categorize(path: &str, is_dir: bool) -> Category {
    if is_dir {
        return Category::Directory;
    }
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "ld" => Category::LdTelemetry,
        "ldx" => Category::LdxSidecar,
        "rpy" => Category::GameReplay,
        "7z" | "zip" | "rar" | "tar" | "gz" | "xz" | "zst" | "bz2" => Category::NestedArchive,
        _ => Category::Other,
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct EntryRecord {
    /// Sanitized path, or the raw name (escaped) if rejected.
    pub path: String,
    pub category: Category,
    pub size: u64,
    pub accepted: bool,
    pub rejection: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChannelSummary {
    pub name: String,
    pub unit: String,
    pub hz: Option<u32>,
    pub samples: u64,
    pub scalar: Option<String>,
    pub status: String,
    pub flags: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HeaderSummary {
    pub vehicle: Option<String>,
    pub venue: Option<String>,
    pub event: Option<String>,
    pub session: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub device: Option<String>,
    pub driver_present: bool,
    pub comment_present: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum RecordingStatus {
    /// Parsed and contains at least one second of samples.
    Ok,
    /// Parsed, but no usable samples (or < 1 s).
    Empty(String),
    /// Rejected by the parser.
    Invalid(String),
    /// Too large to parse within limits.
    Skipped(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct RecordingSummary {
    pub path: String,
    /// Folder names above the file (hints only; not trusted metadata).
    pub path_hint: Vec<String>,
    pub size: u64,
    pub sha256: Option<String>,
    pub ldx: Option<String>,
    pub ldx_status: Option<String>,
    pub status: RecordingStatus,
    pub synthetic: bool,
    pub header: Option<HeaderSummary>,
    pub duration_s: Option<f64>,
    pub channel_count: usize,
    pub available_channels: usize,
    pub unsupported_channels: usize,
    pub unknown_unit_channels: usize,
    pub rates_hz: BTreeMap<String, usize>,
    pub laps: usize,
    pub uncertain_laps: usize,
    pub lap_durations_s: Vec<f64>,
    pub warnings: Vec<String>,
    pub channels: Vec<ChannelSummary>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChannelAggregate {
    pub units: Vec<String>,
    pub rates_hz: Vec<u32>,
    pub recordings: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct InventoryReport {
    pub tool: String,
    pub input_kind: String,
    /// File name only (no absolute path).
    pub input_name: String,
    pub input_sha256: Option<String>,
    pub input_size: Option<u64>,
    pub entries_total: usize,
    pub entries_rejected: usize,
    pub declared_bytes_total: u64,
    pub category_counts: BTreeMap<String, usize>,
    pub entries: Vec<EntryRecord>,
    pub recordings: Vec<RecordingSummary>,
    /// Union of channel names across parsed recordings.
    pub channel_union: BTreeMap<String, ChannelAggregate>,
    pub notes: Vec<String>,
}

impl InventoryReport {
    fn new(kind: &str, name: String) -> Self {
        InventoryReport {
            tool: format!("telemetry-inventory {}", env!("CARGO_PKG_VERSION")),
            input_kind: kind.into(),
            input_name: name,
            input_sha256: None,
            input_size: None,
            entries_total: 0,
            entries_rejected: 0,
            declared_bytes_total: 0,
            category_counts: BTreeMap::new(),
            entries: Vec::new(),
            recordings: Vec::new(),
            channel_union: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    fn push_entry(&mut self, e: EntryRecord) {
        self.entries_total += 1;
        if !e.accepted {
            self.entries_rejected += 1;
        }
        self.declared_bytes_total = self.declared_bytes_total.saturating_add(e.size);
        let k = serde_json::to_value(e.category)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        *self.category_counts.entry(k).or_insert(0) += 1;
        self.entries.push(e);
    }

    fn finish(&mut self) {
        let mut u: BTreeMap<String, ChannelAggregate> = BTreeMap::new();
        for r in &self.recordings {
            for c in &r.channels {
                let a = u.entry(c.name.clone()).or_insert(ChannelAggregate {
                    units: Vec::new(),
                    rates_hz: Vec::new(),
                    recordings: 0,
                });
                a.recordings += 1;
                if !a.units.contains(&c.unit) {
                    a.units.push(c.unit.clone());
                }
                if let Some(h) = c.hz
                    && !a.rates_hz.contains(&h)
                {
                    a.rates_hz.push(h);
                }
            }
        }
        for a in u.values_mut() {
            a.units.sort();
            a.rates_hz.sort_unstable();
        }
        self.channel_union = u;
        self.recordings.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

/// Summarize one LD (with optional LDX) held in memory.
pub fn summarize_ld(path: &str, ld: &[u8], ldx: Option<(&str, &[u8])>) -> RecordingSummary {
    let mut hint: Vec<String> = path.split('/').map(str::to_string).collect();
    hint.pop();
    let mut s = RecordingSummary {
        path: path.to_string(),
        path_hint: hint,
        size: ld.len() as u64,
        sha256: Some(sha256_hex(ld)),
        ldx: ldx.map(|(p, _)| p.to_string()),
        ldx_status: None,
        status: RecordingStatus::Ok,
        synthetic: false,
        header: None,
        duration_s: None,
        channel_count: 0,
        available_channels: 0,
        unsupported_channels: 0,
        unknown_unit_channels: 0,
        rates_hz: BTreeMap::new(),
        laps: 0,
        uncertain_laps: 0,
        lap_durations_s: Vec::new(),
        warnings: Vec::new(),
        channels: Vec::new(),
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    let session = match import_ld(
        InputFile {
            file_name: name,
            bytes: ld,
        },
        ldx.map(|(p, b)| InputFile {
            file_name: p.rsplit('/').next().unwrap_or(p),
            bytes: b,
        }),
        &ImportOptions::default(),
    ) {
        Ok(x) => x,
        Err(e) => {
            s.status = RecordingStatus::Invalid(e.to_string());
            return s;
        }
    };
    let m = &session.meta;
    let id = &m.identity;
    let v = |a: &Option<telemetry_core::session::Attributed>| a.as_ref().map(|x| x.value.clone());
    s.header = Some(HeaderSummary {
        vehicle: v(&id.car),
        venue: v(&id.venue),
        event: v(&id.event),
        session: v(&id.session_name),
        date: v(&id.recorded_date),
        time: v(&id.recorded_time),
        device: v(&id.device),
        driver_present: id.driver.is_some(),
        comment_present: id.comment.is_some(),
    });
    s.synthetic = m.source.synthetic;
    s.ldx_status = m
        .source
        .files
        .iter()
        .find(|f| f.role == "ldx")
        .map(|f| f.status.clone());
    s.duration_s = Some(m.duration_ns as f64 / 1e9);
    let cap = CapabilityReport::from_channels(&m.channels);
    s.channel_count = cap.source_channels_total;
    s.available_channels = cap.source_channels_available;
    s.unsupported_channels = cap.source_channels_unsupported.len();
    s.unknown_unit_channels = cap.source_channels_unknown_unit.len();
    s.rates_hz = cap.rates;
    s.laps = m.laps.len();
    s.uncertain_laps = m
        .laps
        .iter()
        .filter(|l| matches!(l.certainty, LapCertainty::Uncertain { .. }))
        .count();
    s.lap_durations_s = m
        .laps
        .iter()
        .map(|l| l.duration_ns() as f64 / 1e9)
        .collect();
    s.warnings = m
        .notes
        .iter()
        .filter(|n| !n.starts_with("LD channels are assumed"))
        .cloned()
        .collect();
    s.channels = m
        .channels
        .iter()
        .map(|c| ChannelSummary {
            name: c.source_name.clone(),
            unit: c.source_unit.clone(),
            hz: c.nominal_hz(),
            samples: c.sample_count,
            scalar: c.scalar_type.map(|t| format!("{t:?}").to_lowercase()),
            status: match &c.status {
                ChannelStatus::Available => "available".into(),
                ChannelStatus::Unsupported { reason } => format!("unsupported: {reason}"),
            },
            flags: c
                .quality
                .iter()
                .map(|q| match q {
                    QualityFlag::UnitUnknown => "unit_unknown".to_string(),
                    QualityFlag::UnitCaveat { .. } => "unit_caveat".into(),
                    QualityFlag::ConversionAmbiguous { .. } => "conversion_ambiguous".into(),
                    QualityFlag::ConversionInvalid { .. } => "conversion_invalid".into(),
                    QualityFlag::DatatypeAmbiguous { .. } => "datatype_ambiguous".into(),
                    QualityFlag::Truncated {
                        declared,
                        available,
                    } => {
                        format!("truncated {available}/{declared}")
                    }
                    QualityFlag::MappingUnverified { .. } => "mapping_unverified".into(),
                    QualityFlag::RateUnknown => "rate_unknown".into(),
                    QualityFlag::Note { note } => note.clone(),
                })
                .collect(),
        })
        .collect();
    let samples = session.total_samples();
    if samples == 0 {
        s.status = RecordingStatus::Empty("no samples".into());
    } else if m.duration_ns < 1_000_000_000 {
        s.status = RecordingStatus::Empty(format!(
            "duration {:.3} s < 1 s",
            m.duration_ns as f64 / 1e9
        ));
    }
    s
}

fn ldx_key(path: &str) -> String {
    path.rsplit_once('.')
        .map(|(p, _)| p.to_string())
        .unwrap_or_else(|| path.to_string())
}

/// Inventory a directory tree (no symlinks followed).
pub fn inventory_dir(
    root: &Path,
    limits: &InventoryLimits,
) -> Result<InventoryReport, InventoryError> {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut rep = InventoryReport::new("directory", name);
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    let mut files: Vec<(String, std::path::PathBuf, u64)> = Vec::new();
    while let Some((dir, rel, depth)) = stack.pop() {
        let mut ents: Vec<_> = fs::read_dir(&dir)
            .map_err(ioe("read directory"))?
            .collect::<Result<_, _>>()
            .map_err(ioe("read directory entry"))?;
        ents.sort_by_key(|e| e.file_name());
        for e in ents {
            if rep.entries_total >= limits.max_entries {
                return Err(InventoryError::TooManyEntries(limits.max_entries));
            }
            let fname = e.file_name().to_string_lossy().into_owned();
            let relp = if rel.is_empty() {
                fname.clone()
            } else {
                format!("{rel}/{fname}")
            };
            let md = fs::symlink_metadata(e.path()).map_err(ioe("stat entry"))?;
            let ft = md.file_type();
            let cat = categorize(&relp, ft.is_dir());
            let mut rec = EntryRecord {
                path: relp.clone(),
                category: cat,
                size: if ft.is_file() { md.len() } else { 0 },
                accepted: true,
                rejection: None,
            };
            if ft.is_symlink() {
                rec.accepted = false;
                rec.rejection = Some("symbolic link (not followed)".into());
            } else if ft.is_dir() {
                if depth + 1 > 32 {
                    rec.accepted = false;
                    rec.rejection = Some("nesting too deep".into());
                } else {
                    stack.push((e.path(), relp.clone(), depth + 1));
                }
            } else if !ft.is_file() {
                rec.accepted = false;
                rec.rejection = Some("not a regular file".into());
            } else if md.len() > limits.max_entry_bytes {
                rec.accepted = false;
                rec.rejection = Some(format!("larger than {} bytes", limits.max_entry_bytes));
            } else if cat == Category::NestedArchive {
                rec.rejection = Some("nested archive: listed, not extracted".into());
            } else if matches!(cat, Category::LdTelemetry | Category::LdxSidecar) {
                files.push((relp.clone(), e.path(), md.len()));
            }
            rep.push_entry(rec);
        }
    }
    let ldx: BTreeMap<String, (String, std::path::PathBuf, u64)> = files
        .iter()
        .filter(|(p, _, _)| categorize(p, false) == Category::LdxSidecar)
        .map(|(p, fp, sz)| (ldx_key(p), (p.clone(), fp.clone(), *sz)))
        .collect();
    for (p, fp, sz) in files
        .iter()
        .filter(|(p, _, _)| categorize(p, false) == Category::LdTelemetry)
    {
        if *sz > limits.max_parse_bytes {
            rep.recordings.push(skipped(p, *sz, limits));
            continue;
        }
        let ld = fs::read(fp).map_err(ioe("read LD"))?;
        let side = ldx.get(&ldx_key(p)).and_then(|(lp, lfp, lsz)| {
            (*lsz <= limits.max_parse_bytes)
                .then(|| fs::read(lfp).ok().map(|b| (lp.clone(), b)))
                .flatten()
        });
        rep.recordings.push(summarize_ld(
            p,
            &ld,
            side.as_ref().map(|(lp, b)| (lp.as_str(), b.as_slice())),
        ));
    }
    rep.finish();
    Ok(rep)
}

fn skipped(p: &str, sz: u64, limits: &InventoryLimits) -> RecordingSummary {
    let mut s = summarize_ld(p, &[], None);
    s.size = sz;
    s.sha256 = None;
    s.status = RecordingStatus::Skipped(format!(
        "larger than parse limit {} bytes",
        limits.max_parse_bytes
    ));
    s
}

fn escape_name(n: &str) -> String {
    n.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Inventory a 7z archive in-process.
pub fn inventory_7z(
    path: &Path,
    limits: &InventoryLimits,
) -> Result<InventoryReport, InventoryError> {
    use sevenz_rust2::{Archive, ArchiveReader, Password};
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut rep = InventoryReport::new("7z", name);
    let (sha, size) =
        telemetry_core::hash::sha256_reader(File::open(path).map_err(ioe("open archive"))?)
            .map_err(ioe("hash archive"))?;
    rep.input_sha256 = Some(sha);
    rep.input_size = Some(size);
    let mut f = File::open(path).map_err(ioe("open archive"))?;
    let archive =
        Archive::read_with_memory_limit(&mut f, &Password::empty(), limits.memory_limit_kb)
            .map_err(|e| InventoryError::Archive(e.to_string()))?;
    if archive.files.len() > limits.max_entries {
        return Err(InventoryError::TooManyEntries(limits.max_entries));
    }
    let total: u64 = archive.files.iter().map(|e| e.size).sum();
    if total > limits.max_total_bytes {
        return Err(InventoryError::TotalTooLarge {
            total,
            max: limits.max_total_bytes,
        });
    }
    // Decide per entry.
    let mut parse_targets: BTreeMap<String, String> = BTreeMap::new(); // raw name -> sanitized
    for e in &archive.files {
        let (accepted, rejection, path_s, cat) = match sanitize_entry_path(&e.name) {
            Err(r) => (
                false,
                Some(r.to_string()),
                escape_name(&e.name),
                Category::Other,
            ),
            Ok(p) => {
                let cat = categorize(&p, e.is_directory);
                if attributes_are_link(e.has_windows_attributes, e.windows_attributes) {
                    (false, Some("symbolic link or reparse point".into()), p, cat)
                } else if e.is_anti_item {
                    (false, Some("anti-item (deletion marker)".into()), p, cat)
                } else if e.size > limits.max_entry_bytes {
                    (
                        false,
                        Some(format!("larger than {} bytes", limits.max_entry_bytes)),
                        p,
                        cat,
                    )
                } else if cat == Category::NestedArchive {
                    (
                        true,
                        Some("nested archive: listed, not extracted".into()),
                        p,
                        cat,
                    )
                } else {
                    (true, None, p, cat)
                }
            }
        };
        if accepted && matches!(cat, Category::LdTelemetry | Category::LdxSidecar) && e.has_stream {
            parse_targets.insert(e.name.clone(), path_s.clone());
        }
        rep.push_entry(EntryRecord {
            path: path_s,
            category: cat,
            size: e.size,
            accepted,
            rejection,
        });
    }
    // Pass 1: LDX sidecars (small) into memory.
    let mut ldx: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    let mut lds: Vec<(String, u64)> = Vec::new();
    let mut reader = ArchiveReader::from_archive(archive, f, Password::empty());
    reader.set_thread_count(limits.threads.max(1));
    let max_parse = limits.max_parse_bytes;
    let read_bounded = |r: &mut dyn Read, declared: u64| -> Result<Vec<u8>, String> {
        let mut buf = Vec::with_capacity(usize::try_from(declared).unwrap_or(0).min(64 << 20));
        r.take(declared + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        if buf.len() as u64 != declared {
            return Err(format!("entry size {} != declared {declared}", buf.len()));
        }
        Ok(buf)
    };
    reader
        .for_each_entries(|e, r| {
            if let Some(p) = parse_targets.get(&e.name) {
                match categorize(p, false) {
                    Category::LdxSidecar if e.size <= max_parse => {
                        if let Ok(b) = read_bounded(r, e.size) {
                            ldx.insert(ldx_key(p), (p.clone(), b));
                        }
                    }
                    Category::LdTelemetry => lds.push((p.clone(), e.size)),
                    _ => {}
                }
            }
            Ok(true)
        })
        .map_err(|e| InventoryError::Archive(e.to_string()))?;
    // Pass 2: LD files, parsed one at a time.
    let ld_set: BTreeMap<String, u64> = lds.iter().cloned().collect();
    let mut f2 = File::open(path).map_err(ioe("open archive"))?;
    let archive2 =
        Archive::read_with_memory_limit(&mut f2, &Password::empty(), limits.memory_limit_kb)
            .map_err(|e| InventoryError::Archive(e.to_string()))?;
    let mut reader2 = ArchiveReader::from_archive(archive2, f2, Password::empty());
    reader2.set_thread_count(limits.threads.max(1));
    let mut recs = Vec::new();
    reader2
        .for_each_entries(|e, r| {
            let Some(p) = parse_targets.get(&e.name) else {
                return Ok(true);
            };
            let Some(&sz) = ld_set.get(p) else {
                return Ok(true);
            };
            if sz > max_parse {
                recs.push(skipped(p, sz, limits));
                return Ok(true);
            }
            match read_bounded(r, sz) {
                Ok(b) => {
                    let side = ldx.get(&ldx_key(p));
                    recs.push(summarize_ld(
                        p,
                        &b,
                        side.map(|(lp, lb)| (lp.as_str(), lb.as_slice())),
                    ));
                }
                Err(err) => {
                    let mut s = summarize_ld(p, &[], None);
                    s.size = sz;
                    s.sha256 = None;
                    s.status = RecordingStatus::Invalid(err);
                    recs.push(s);
                }
            }
            Ok(true)
        })
        .map_err(|e| InventoryError::Archive(e.to_string()))?;
    rep.recordings = recs;
    rep.notes.push(
        "archive read in-process; nothing was extracted to disk; nested archives are not opened"
            .into(),
    );
    rep.finish();
    Ok(rep)
}

/// Inventory a path: directory or `.7z` file.
pub fn inventory(path: &Path, limits: &InventoryLimits) -> Result<InventoryReport, InventoryError> {
    let md = fs::symlink_metadata(path).map_err(ioe("stat input"))?;
    if md.is_dir() {
        inventory_dir(path, limits)
    } else if md.is_file()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("7z"))
    {
        inventory_7z(path, limits)
    } else {
        Err(InventoryError::Unsupported(
            "expected a directory or a .7z archive (symlinks are not followed)".into(),
        ))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ExtractedFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Extract entries whose sanitized path contains any of `include` (all
/// accepted regular entries if empty) into `dest`. Existing files are never
/// overwritten; sizes are enforced while streaming; nested archives are
/// extracted as plain files only if explicitly included, never opened.
pub fn extract(
    archive: &Path,
    dest: &Path,
    include: &[String],
    limits: &InventoryLimits,
) -> Result<Vec<ExtractedFile>, InventoryError> {
    use sevenz_rust2::{Archive, ArchiveReader, Password};
    let mut f = File::open(archive).map_err(ioe("open archive"))?;
    let a = Archive::read_with_memory_limit(&mut f, &Password::empty(), limits.memory_limit_kb)
        .map_err(|e| InventoryError::Archive(e.to_string()))?;
    if a.files.len() > limits.max_entries {
        return Err(InventoryError::TooManyEntries(limits.max_entries));
    }
    let mut selected: BTreeMap<String, String> = BTreeMap::new();
    let mut total = 0u64;
    for e in &a.files {
        let Ok(p) = sanitize_entry_path(&e.name) else {
            continue;
        };
        if e.is_directory
            || !e.has_stream
            || e.is_anti_item
            || attributes_are_link(e.has_windows_attributes, e.windows_attributes)
            || e.size > limits.max_entry_bytes
        {
            continue;
        }
        if include.is_empty() || include.iter().any(|i| p.contains(i.as_str())) {
            total = total.saturating_add(e.size);
            selected.insert(e.name.clone(), p);
        }
    }
    if total > limits.max_total_bytes {
        return Err(InventoryError::TotalTooLarge {
            total,
            max: limits.max_total_bytes,
        });
    }
    fs::create_dir_all(dest).map_err(ioe("create destination"))?;
    let mut reader = ArchiveReader::from_archive(a, f, Password::empty());
    reader.set_thread_count(limits.threads.max(1));
    let mut out = Vec::new();
    let mut err: Option<InventoryError> = None;
    reader
        .for_each_entries(|e, r| {
            let Some(p) = selected.get(&e.name) else {
                return Ok(true);
            };
            let target = dest_path(dest, p);
            // Set once this call has created `target`; only then may the
            // error path remove it (never delete a pre-existing file).
            let mut created = false;
            let res = (|| -> Result<ExtractedFile, InventoryError> {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(ioe("create directory"))?;
                }
                let mut w = File::create_new(&target).map_err(ioe("create file (no overwrite)"))?;
                created = true;
                let mut n = 0u64;
                let mut buf = vec![0u8; 256 * 1024];
                let mut lim = r.take(e.size + 1);
                let mut hasher = Sha256::new();
                loop {
                    let k = lim.read(&mut buf).map_err(ioe("read entry"))?;
                    if k == 0 {
                        break;
                    }
                    n += k as u64;
                    if n > e.size {
                        return Err(InventoryError::Archive(format!(
                            "{p}: more data than declared size"
                        )));
                    }
                    hasher.update(&buf[..k]);
                    w.write_all(&buf[..k]).map_err(ioe("write file"))?;
                }
                if n != e.size {
                    return Err(InventoryError::Archive(format!(
                        "{p}: {n} bytes, declared {}",
                        e.size
                    )));
                }
                w.sync_all().map_err(ioe("fsync"))?;
                Ok(ExtractedFile {
                    path: p.clone(),
                    size: n,
                    sha256: telemetry_core::hash::to_hex(&hasher.finalize()),
                })
            })();
            match res {
                Ok(x) => {
                    out.push(x);
                    Ok(true)
                }
                Err(e2) => {
                    if created {
                        let _ = fs::remove_file(&target);
                    }
                    err = Some(e2);
                    Ok(false)
                }
            }
        })
        .map_err(|e| InventoryError::Archive(e.to_string()))?;
    if let Some(e) = err {
        return Err(e);
    }
    Ok(out)
}
