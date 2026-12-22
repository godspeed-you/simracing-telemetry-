//! Read-only catalog access (constraints S1, S7; D1, D2, D6).
//!
//! The server only ever opens the store read-only. Listings are cached and
//! invalidated when the catalog's `data_version` changes, so a concurrent
//! CLI import shows up without a restart.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use telemetry_core::channel::{
    Cadence, ChannelDescriptor, ChannelStatus, Provenance, QualityFlag, Scope,
};
use telemetry_core::session::{Lap, LapCertainty, SessionId, SessionMeta, Tristate};
use telemetry_storage::{Store, StoreError, StoreOptions};

/// Public catalog entry: no file names, paths, driver or comment.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CatalogItem {
    pub id: String,
    pub status: String,
    pub synthetic: bool,
    pub non_empty: bool,
    pub car: Option<String>,
    pub venue: Option<String>,
    pub layout: Option<String>,
    pub duration_ns: i64,
    pub channel_count: usize,
    pub available_channels: usize,
    pub total_samples: u64,
    pub laps: usize,
    pub uncertain_laps: usize,
    pub rates_hz: Vec<u32>,
    pub overlap: Overlap,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Overlap {
    /// `unknown` or `possible`; never `none` (no dedup rule is verified).
    pub status: &'static str,
    pub with: Vec<String>,
    pub rule: &'static str,
}

pub const OVERLAP_RULE: &str = "same car and identical first lap boundary (start_ns, end_ns) from source LDX markers; heuristic, unverified (constraint D2)";

/// Public channel descriptor (`docs/PROTOCOL-002.md` §4).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ChannelInfo {
    pub index: u32,
    pub id: String,
    pub name: String,
    pub source_unit: String,
    pub si_unit: Option<String>,
    /// `si = source * scale + offset`, when the source unit is known.
    pub to_si: Option<[f64; 2]>,
    pub unit_caveat: Option<String>,
    pub nominal_hz: Option<u32>,
    pub cadence: &'static str,
    pub scope: &'static str,
    pub provenance: &'static str,
    pub status: &'static str,
    pub unsupported_reason: Option<String>,
    pub canonical_id: Option<String>,
    pub mapping_verified: bool,
    pub quality: Vec<String>,
    pub sample_count: u64,
    pub kind: &'static str,
    /// Explicit unit interpretation rule (ADR-0008 §4); absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_interpretation: Option<UnitInterpretation>,
}

/// An inferred interpretation of a channel's values; the raw values and
/// the source unit are unchanged.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UnitInterpretation {
    pub unit: &'static str,
    pub status: &'static str,
    pub rule: &'static str,
    pub evidence: &'static str,
}

/// Rule `acevo-motec-g-1`: the AC EVO MoTeC export labels G_LAT/G_LON
/// `m/s2` while the values are consistent with g (research F, inferred).
/// Applies only when the user asserted the simulator at import.
pub const RULE_ACEVO_G: &str = "acevo-motec-g-1";

pub fn is_acevo(simulator: Option<&str>) -> bool {
    simulator.is_some_and(|s| {
        let n: String = s
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        n == "assettocorsaevo" || n == "acevo"
    })
}

/// Apply metadata-only interpretation rules.
pub fn interpret(infos: &mut [ChannelInfo], m: &SessionMeta) {
    let sim = m
        .identity
        .simulator
        .as_ref()
        .filter(|a| a.origin == "user")
        .map(|a| a.value.as_str());
    if !is_acevo(sim) {
        return;
    }
    for c in infos.iter_mut() {
        if (c.id == "motec.G_LAT" || c.id == "motec.G_LON") && c.source_unit == "m/s2" {
            c.unit_interpretation = Some(UnitInterpretation {
                unit: "g",
                status: "inferred",
                rule: RULE_ACEVO_G,
                evidence: "values consistent with g despite the m/s2 export label (docs/research/TELEMETRY-SEMANTICS.md); unverified",
            });
        }
    }
}

/// Session-specific data flags: tyre surface temperature channels whose
/// samples are all exactly zero in this session are marked
/// `all_zero_unavailable` (not exported for this session; not a general
/// rule that zero is invalid).
pub fn enrich(infos: &mut [ChannelInfo], s: &telemetry_core::session::Session) {
    interpret(infos, &s.meta);
    for (c, d) in infos.iter_mut().zip(&s.channels) {
        if !c.id.contains("_SURF_TEMP_") || d.is_empty() {
            continue;
        }
        let all_zero = (0..d.len()).all(|i| d.value(i).is_some_and(|(v, _)| v == 0.0));
        if all_zero && !c.quality.iter().any(|q| q == "all_zero_unavailable") {
            c.quality.push("all_zero_unavailable".into());
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct LapInfo {
    pub index: u32,
    pub start_ns: i64,
    pub end_ns: i64,
    pub boundary_source: String,
    pub certainty: &'static str,
    pub reasons: Vec<String>,
    pub valid: &'static str,
    pub complete: &'static str,
    pub pb_candidate: bool,
}

/// Session detail (`GET /api/v1/sessions/{id}`).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub item: CatalogItem,
    pub schema_version: String,
    pub simulator: Option<String>,
    pub source_kind: String,
    pub parser: String,
    pub mapping_version: String,
    pub notes: Vec<String>,
    pub laps_detail: Vec<LapInfo>,
    pub channels: Vec<ChannelInfo>,
}

const DISCRETE_IDS: [&str; 5] = [
    "motec.GEAR",
    "motec.ABS",
    "motec.TC",
    "motec.DRS",
    "motec.LAP_BEACON",
];

fn tristate(t: &Tristate) -> &'static str {
    match t {
        Tristate::Yes => "yes",
        Tristate::No => "no",
        Tristate::Unknown => "unknown",
    }
}

fn scope(s: Scope) -> &'static str {
    match s {
        Scope::Session => "session",
        Scope::Vehicle => "vehicle",
        Scope::WheelFl => "wheel_fl",
        Scope::WheelFr => "wheel_fr",
        Scope::WheelRl => "wheel_rl",
        Scope::WheelRr => "wheel_rr",
        Scope::Unknown => "unknown",
    }
}

fn quality(q: &QualityFlag) -> String {
    match q {
        QualityFlag::UnitUnknown => "unit_unknown".into(),
        QualityFlag::UnitCaveat { note } => format!("unit_caveat: {note}"),
        QualityFlag::ConversionAmbiguous { note } => format!("conversion_ambiguous: {note}"),
        QualityFlag::ConversionInvalid { note } => format!("conversion_invalid: {note}"),
        QualityFlag::DatatypeAmbiguous { note } => format!("datatype_ambiguous: {note}"),
        QualityFlag::Truncated {
            declared,
            available,
        } => format!("truncated: {available} of {declared} samples"),
        QualityFlag::MappingUnverified { rule } => format!("mapping_unverified: {rule}"),
        QualityFlag::RateUnknown => "rate_unknown".into(),
        QualityFlag::Note { note } => format!("note: {note}"),
    }
}

pub fn channel_info(c: &ChannelDescriptor) -> ChannelInfo {
    let discrete = c.source_unit == "no"
        || DISCRETE_IDS.contains(&c.id.as_str())
        || matches!(
            c.si_unit(),
            Some(telemetry_core::units::Unit::Integer | telemetry_core::units::Unit::Boolean)
        );
    ChannelInfo {
        index: c.index,
        id: c.id.clone(),
        name: c.display_name.clone(),
        source_unit: c.source_unit.clone(),
        si_unit: c.si_unit().map(|u| u.symbol().to_string()),
        to_si: c.unit.as_ref().map(|u| [u.to_si.scale, u.to_si.offset]),
        unit_caveat: c.unit.as_ref().and_then(|u| u.caveat.clone()),
        nominal_hz: c.nominal_hz(),
        cadence: match c.cadence {
            Cadence::Uniform { .. } => "uniform",
            Cadence::Irregular => "irregular",
            Cadence::Unknown => "unknown",
        },
        scope: scope(c.scope),
        provenance: match c.provenance {
            Provenance::Measured { .. } => "measured",
            Provenance::Derived { .. } => "derived",
        },
        status: if c.is_available() {
            "available"
        } else {
            "unsupported"
        },
        unsupported_reason: match &c.status {
            ChannelStatus::Unsupported { reason } => Some(reason.clone()),
            ChannelStatus::Available => None,
        },
        canonical_id: c.canonical.as_ref().map(|m| m.canonical_id.clone()),
        mapping_verified: c.canonical.as_ref().is_some_and(|m| m.verified),
        quality: c.quality.iter().map(quality).collect(),
        sample_count: c.sample_count,
        kind: if discrete { "discrete" } else { "continuous" },
        unit_interpretation: None,
    }
}

pub fn lap_info(l: &Lap) -> LapInfo {
    let (certainty, reasons) = match &l.certainty {
        LapCertainty::Verified { evidence } => ("verified", vec![evidence.clone()]),
        LapCertainty::Uncertain { reasons } => ("uncertain", reasons.clone()),
    };
    LapInfo {
        index: l.index,
        start_ns: l.start_ns,
        end_ns: l.end_ns,
        boundary_source: l.boundary_source.clone(),
        certainty,
        reasons,
        valid: tristate(&l.valid),
        complete: tristate(&l.complete),
        pb_candidate: l.is_pb_candidate(),
    }
}

fn base_item(status: &str, m: &SessionMeta) -> CatalogItem {
    let total: u64 = m.channels.iter().map(|c| c.sample_count).sum();
    let rates: BTreeSet<u32> = m.channels.iter().filter_map(|c| c.nominal_hz()).collect();
    CatalogItem {
        id: m.id.as_str().to_string(),
        status: status.to_string(),
        synthetic: m.source.synthetic,
        non_empty: total > 0 && m.duration_ns > 0,
        car: m.identity.car.as_ref().map(|a| a.value.clone()),
        venue: m.identity.venue.as_ref().map(|a| a.value.clone()),
        layout: m.identity.layout.as_ref().map(|a| a.value.clone()),
        duration_ns: m.duration_ns,
        channel_count: m.channels.len(),
        available_channels: m
            .channels
            .iter()
            .filter(|c| c.is_available() && c.sample_count > 0)
            .count(),
        total_samples: total,
        laps: m.laps.len(),
        uncertain_laps: m
            .laps
            .iter()
            .filter(|l| matches!(l.certainty, LapCertainty::Uncertain { .. }))
            .count(),
        rates_hz: rates.into_iter().collect(),
        overlap: Overlap {
            status: "unknown",
            with: Vec::new(),
            rule: OVERLAP_RULE,
        },
    }
}

/// Catalog entry of the live source's current session (not in the store).
pub fn live_item(m: &SessionMeta) -> CatalogItem {
    let mut item = base_item("live", m);
    item.available_channels = m.channels.iter().filter(|c| c.is_available()).count();
    item
}

/// Mark sessions that share car and first lap boundary (D2). Nothing is
/// merged or hidden.
fn mark_overlaps(items: &mut [CatalogItem], metas: &[SessionMeta]) {
    let mut groups: BTreeMap<(String, i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, m) in metas.iter().enumerate() {
        if let (Some(car), Some(l0)) = (&m.identity.car, m.laps.first()) {
            groups
                .entry((car.value.clone(), l0.start_ns, l0.end_ns))
                .or_default()
                .push(i);
        }
    }
    for members in groups.values().filter(|g| g.len() > 1) {
        for &i in members {
            items[i].overlap.status = "possible";
            items[i].overlap.with = members
                .iter()
                .filter(|&&j| j != i)
                .map(|&j| items[j].id.clone())
                .collect();
        }
    }
}

#[derive(Debug)]
pub enum CatalogError {
    NotFound,
    Store(StoreError),
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CatalogError::NotFound => f.write_str("session not found"),
            // Store errors can contain paths; callers log them locally only.
            CatalogError::Store(_) => f.write_str("store error"),
        }
    }
}

/// A log-safe description of a store error: category and I/O kind only,
/// never file paths or file names (SPEC-002 §5).
pub fn redact(e: &StoreError) -> String {
    match e {
        StoreError::Io { source, .. } => format!("i/o error ({:?})", source.kind()),
        StoreError::Sql(_) => "database error".into(),
        StoreError::Json(_) => "metadata parse error".into(),
        StoreError::Corrupt { session, .. } => format!("corrupt data in session {session}"),
        StoreError::NotFound(_) => "not found".into(),
        StoreError::Incompatible(_) => "incompatible store version".into(),
        StoreError::Locked { .. } => "store locked".into(),
        _ => "store error".into(),
    }
}

struct Cache {
    version: i64,
    items: Arc<Vec<CatalogItem>>,
}

/// Read-only catalog. Not `Sync` internally; use from blocking workers.
pub struct Catalog {
    root: PathBuf,
    store: Mutex<Store>,
    cache: Mutex<Option<Cache>>,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog").finish_non_exhaustive()
    }
}

impl Catalog {
    pub fn open(root: &Path) -> Result<Catalog, StoreError> {
        let store = Store::open_read_only(root, StoreOptions::default())?;
        Ok(Catalog {
            root: root.to_path_buf(),
            store: Mutex::new(store),
            cache: Mutex::new(None),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// All sessions (cached until the catalog changes).
    pub fn list(&self) -> Result<Arc<Vec<CatalogItem>>, CatalogError> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let version = store.catalog_version().map_err(CatalogError::Store)?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = cache.as_ref()
            && c.version == version
        {
            return Ok(c.items.clone());
        }
        let summaries = store.list().map_err(CatalogError::Store)?;
        let mut metas = Vec::with_capacity(summaries.len());
        let mut items = Vec::with_capacity(summaries.len());
        for s in &summaries {
            let Some(id) = SessionId::parse(&s.id) else {
                continue;
            };
            let m = store.meta(&id).map_err(CatalogError::Store)?;
            items.push(base_item(&s.status, &m));
            metas.push(m);
        }
        mark_overlaps(&mut items, &metas);
        let items = Arc::new(items);
        *cache = Some(Cache {
            version,
            items: items.clone(),
        });
        Ok(items)
    }

    pub fn detail(&self, id: &SessionId) -> Result<SessionDetail, CatalogError> {
        let items = self.list()?;
        let item = items
            .iter()
            .find(|i| i.id == id.as_str())
            .cloned()
            .ok_or(CatalogError::NotFound)?;
        let m = self.meta(id)?;
        Ok(SessionDetail {
            item,
            schema_version: format!("{}.{}", m.schema_version.major, m.schema_version.minor),
            simulator: m.identity.simulator.as_ref().map(|a| a.value.clone()),
            source_kind: serde_json::to_value(m.source.kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            parser: m.source.parser.clone(),
            mapping_version: m.source.mapping_version.clone(),
            notes: m.notes.clone(),
            laps_detail: m.laps.iter().map(lap_info).collect(),
            channels: {
                let mut c: Vec<ChannelInfo> = m.channels.iter().map(channel_info).collect();
                interpret(&mut c, &m);
                c
            },
        })
    }

    pub fn meta(&self, id: &SessionId) -> Result<SessionMeta, CatalogError> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.meta(id).map_err(|e| match e {
            StoreError::NotFound(_) => CatalogError::NotFound,
            e => CatalogError::Store(e),
        })
    }

    /// Load all samples of a session (blocking; verifies every chunk).
    pub fn load(&self, id: &SessionId) -> Result<telemetry_core::session::Session, CatalogError> {
        // A separate read-only handle, so catalog queries are not blocked by
        // a long load.
        let store = Store::open_read_only(&self.root, StoreOptions::default())
            .map_err(CatalogError::Store)?;
        store.load(id).map_err(|e| match e {
            StoreError::NotFound(_) => CatalogError::NotFound,
            e => CatalogError::Store(e),
        })
    }
}

/// Remove path-like tokens from a message before it leaves the process.
pub fn redact_text(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            if w.contains('/') || w.contains('\\') {
                "<path>"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
