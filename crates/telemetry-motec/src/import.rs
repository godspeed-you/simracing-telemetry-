//! Conversion of a parsed LD (+ optional LDX) into a normalized [`Session`].

use crate::ld::{LdDatatype, LdError, LdFile, LdLimits, LdString, READER_VERSION};
use crate::ldx::{LdxFile, LdxLimits, derive_laps};
use crate::writer::{SYNTHETIC_COMMENT, SYNTHETIC_DEVICE};
use std::collections::{BTreeMap, BTreeSet};
use telemetry_core::SCHEMA_VERSION;
use telemetry_core::canonical::MappingTable;
use telemetry_core::channel::{
    Cadence, ChannelDescriptor, ChannelStatus, Provenance, QualityFlag, Scope, SourceConversion,
};
use telemetry_core::hash::sha256_hex;
use telemetry_core::sample::{ChannelData, RawValues, Timestamps, Validity};
use telemetry_core::session::{
    Attributed, Session, SessionId, SessionIdentity, SessionMeta, SourceFile, SourceInfo,
    SourceKind,
};
use telemetry_core::units::resolve_source_unit;

/// Identity fields the user asserts (never inferred from file names).
#[derive(Clone, Debug, Default)]
pub struct IdentityOverrides {
    pub simulator: Option<String>,
    pub simulator_build: Option<String>,
    pub layout: Option<String>,
    pub conditions: Option<String>,
    pub setup: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ImportOptions {
    pub ld_limits: LdLimits,
    pub ldx_limits: LdxLimits,
    pub mapping: MappingTable,
    pub identity: IdentityOverrides,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions {
            ld_limits: LdLimits::default(),
            ldx_limits: LdxLimits::default(),
            mapping: MappingTable::builtin_empty(),
            identity: IdentityOverrides::default(),
        }
    }
}

/// An input file in memory.
#[derive(Clone, Copy, Debug)]
pub struct InputFile<'a> {
    pub file_name: &'a str,
    pub bytes: &'a [u8],
}

/// Import an LD file with an optional LDX sidecar.
///
/// LDX problems never fail the import: the sidecar is optional, and a
/// rejected sidecar is recorded in the source file list and session notes.
pub fn import_ld(
    ld: InputFile<'_>,
    ldx: Option<InputFile<'_>>,
    opts: &ImportOptions,
) -> Result<Session, LdError> {
    let parsed = LdFile::parse(ld.bytes, &opts.ld_limits)?;
    let sha = sha256_hex(ld.bytes);
    let mut notes: Vec<String> = parsed.warnings.iter().map(|w| w.to_string()).collect();
    notes.push(
        "LD channels are assumed to start at the same instant (t = 0); \
         the format stores no per-channel start time (see docs/formats/MOTEC-LD.md)"
            .into(),
    );

    let mut descriptors = Vec::with_capacity(parsed.channels.len());
    let mut data = Vec::with_capacity(parsed.channels.len());
    let mut used_ids = BTreeSet::new();

    for (idx, m) in parsed.channels.iter().enumerate() {
        let index = idx as u32;
        let mut quality = Vec::new();
        let base_id = if m.name.text.is_empty() {
            format!("motec.#{idx}")
        } else {
            format!("motec.{}", m.name.text)
        };
        let mut id = base_id.clone();
        let mut k = 2;
        while !used_ids.insert(id.clone()) {
            id = format!("{base_id}#{k}");
            k += 1;
        }
        let unit = resolve_source_unit(&m.unit.text);
        match &unit {
            None => quality.push(QualityFlag::UnitUnknown),
            Some(u) => {
                if let Some(c) = &u.caveat {
                    quality.push(QualityFlag::UnitCaveat { note: c.clone() });
                }
            }
        }
        let conversion = SourceConversion::MotecLinear {
            shift: m.shift,
            mul: m.mul,
            scale: m.scale,
            dec_places: m.dec_places,
        };
        if conversion.is_order_ambiguous() {
            quality.push(QualityFlag::ConversionAmbiguous {
                note: "shift != 0 and mul != 1: reviewed parsers disagree whether shift is \
                       applied before or after mul; value computed as raw/scale/10^dec*mul+shift"
                    .into(),
            });
        }
        if let LdDatatype::Ambiguous(_) = m.datatype {
            quality.push(QualityFlag::DatatypeAmbiguous {
                note: format!(
                    "datatype code ({:#x}, {}) decoded as integer; one reviewed parser treats it as a beacon type",
                    m.dtype_a, m.dtype_size
                ),
            });
        }
        let mut status = ChannelStatus::Available;
        let mut raw = RawValues::empty(
            m.datatype
                .scalar()
                .unwrap_or(telemetry_core::channel::ScalarType::I16),
        );
        let mut sample_count = 0u64;
        if m.datatype == LdDatatype::Unsupported {
            status = ChannelStatus::Unsupported {
                reason: format!(
                    "datatype code ({:#x}, {}) not supported",
                    m.dtype_a, m.dtype_size
                ),
            };
        } else if m.rate_hz == 0 {
            quality.push(QualityFlag::RateUnknown);
            status = ChannelStatus::Unsupported {
                reason: "sample rate 0: timestamps cannot be established".into(),
            };
        } else if let Some(dec) = LdFile::decode(ld.bytes, m, &opts.ld_limits) {
            if dec.available < dec.declared {
                quality.push(QualityFlag::Truncated {
                    declared: dec.declared,
                    available: dec.available,
                });
            }
            sample_count = dec.available;
            raw = dec.raw;
        }
        if m.scale == 0 && status == ChannelStatus::Available {
            quality.push(QualityFlag::ConversionInvalid {
                note: "scale = 0; all samples invalid".into(),
            });
        }
        let mut source_fields = serde_json::Map::new();
        for (k, v) in [
            ("record_ptr", u64::from(m.record_ptr)),
            ("data_ptr", u64::from(m.data_ptr)),
            ("declared_samples", u64::from(m.sample_count)),
            ("counter", u64::from(m.counter)),
            ("dtype_a", u64::from(m.dtype_a)),
            ("dtype_size", u64::from(m.dtype_size)),
        ] {
            source_fields.insert(k.into(), v.into());
        }
        let desc = ChannelDescriptor {
            index,
            id,
            display_name: if m.name.text.is_empty() {
                format!("channel #{idx}")
            } else {
                m.name.text.clone()
            },
            source_name: m.name.text.clone(),
            source_short_name: m.short_name.text.clone(),
            source_unit: m.unit.text.clone(),
            unit,
            scalar_type: m.datatype.scalar(),
            conversion,
            scope: Scope::Unknown,
            cadence: if m.rate_hz == 0 {
                Cadence::Unknown
            } else {
                Cadence::Uniform {
                    hz: u32::from(m.rate_hz),
                }
            },
            provenance: Provenance::Measured {
                source: "motec-ld".into(),
            },
            status,
            canonical: None,
            quality,
            sample_count,
            source_fields,
        };
        data.push(ChannelData {
            descriptor: desc.clone(),
            timestamps: Timestamps::Uniform {
                start_ns: 0,
                hz: u32::from(m.rate_hz),
            },
            raw,
            validity: Validity::AllValid,
        });
        descriptors.push(desc);
    }

    let mapping_notes = opts.mapping.apply(&mut descriptors);
    notes.extend(mapping_notes);
    for (d, c) in descriptors.iter().zip(data.iter_mut()) {
        c.descriptor = d.clone();
    }

    let duration_ns = data
        .iter()
        .filter_map(|c| c.time_bounds().map(|(_, e)| e))
        .max()
        .unwrap_or(0);

    // Source files.
    let mut files = vec![SourceFile {
        role: "primary".into(),
        file_name: ld.file_name.to_string(),
        sha256: sha.clone(),
        size: ld.bytes.len() as u64,
        status: "parsed".into(),
    }];
    let mut laps = Vec::new();
    let mut source_metadata = BTreeMap::new();
    match ldx {
        None => {
            notes.push("no LDX sidecar supplied; no lap boundaries available".into());
        }
        Some(x) => {
            let status = match LdxFile::parse(x.bytes, &opts.ldx_limits) {
                Ok(l) => {
                    for (k, v) in &l.details {
                        source_metadata.insert(format!("ldx.details.{k}"), v.clone());
                    }
                    source_metadata.insert("ldx.markers".into(), l.markers.len().to_string());
                    let d = derive_laps(&l, duration_ns);
                    notes.extend(d.notes);
                    laps = d.laps;
                    "parsed".to_string()
                }
                Err(e) => {
                    notes.push(format!("LDX sidecar rejected: {e}"));
                    format!("rejected: {e}")
                }
            };
            files.push(SourceFile {
                role: "ldx".into(),
                file_name: x.file_name.to_string(),
                sha256: sha256_hex(x.bytes),
                size: x.bytes.len() as u64,
                status,
            });
        }
    }

    let h = &parsed.header;
    let attr = |s: &LdString, origin: &str| Attributed::non_empty(&s.text, origin);
    let user = |v: &Option<String>| v.as_deref().and_then(|s| Attributed::non_empty(s, "user"));
    let ev = parsed.event.as_ref();
    let identity = SessionIdentity {
        simulator: user(&opts.identity.simulator),
        simulator_build: user(&opts.identity.simulator_build),
        car: attr(&h.vehicle_id, "ld.header.vehicle_id").or_else(|| {
            ev.and_then(|e| e.venue.as_ref())
                .and_then(|v| v.vehicle.as_ref())
                .and_then(|v| attr(&v.id, "ld.vehicle.id"))
        }),
        venue: attr(&h.venue, "ld.header.venue").or_else(|| {
            ev.and_then(|e| e.venue.as_ref())
                .and_then(|v| attr(&v.name, "ld.venue.name"))
        }),
        layout: user(&opts.identity.layout),
        conditions: user(&opts.identity.conditions),
        setup: user(&opts.identity.setup),
        event: ev.and_then(|e| attr(&e.name, "ld.event.name")),
        session_name: ev.and_then(|e| attr(&e.session, "ld.event.session")),
        recorded_date: attr(&h.date, "ld.header.date"),
        recorded_time: attr(&h.time, "ld.header.time"),
        device: Attributed::non_empty(
            &format!(
                "{} v{} serial {}",
                h.device_type.text, h.device_version, h.device_serial
            ),
            "ld.header.device",
        ),
        driver: attr(&h.driver, "ld.header.driver"),
        comment: attr(&h.short_comment, "ld.header.short_comment")
            .or_else(|| ev.and_then(|e| attr(&e.comment, "ld.event.comment"))),
    };
    let synthetic = h.device_type.text == SYNTHETIC_DEVICE
        && h.short_comment.text.starts_with(SYNTHETIC_COMMENT);
    if synthetic {
        notes.push("source is marked as SYNTHETIC test data".into());
    }
    if data.iter().all(|c: &ChannelData| c.is_empty()) {
        notes.push(
            "recording contains no samples (header-only export); nothing to analyse or replay"
                .into(),
        );
    }

    let meta = SessionMeta {
        schema_version: SCHEMA_VERSION,
        id: SessionId::from_source_sha256(&sha),
        source: SourceInfo {
            kind: if synthetic {
                SourceKind::Synthetic
            } else {
                SourceKind::MotecLd
            },
            files,
            parser: format!(
                "telemetry-motec {} ({READER_VERSION})",
                env!("CARGO_PKG_VERSION")
            ),
            mapping_version: opts.mapping.version.clone(),
            synthetic,
        },
        identity,
        duration_ns,
        laps,
        source_metadata,
        notes,
        channels: descriptors,
    };
    Ok(Session {
        meta,
        channels: data,
    })
}
