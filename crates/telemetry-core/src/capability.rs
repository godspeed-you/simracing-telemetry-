//! Source capability report: which canonical channels are available,
//! missing, ambiguous or unsupported, plus native sampling rates.

use crate::canonical::catalog;
use crate::channel::{Cadence, ChannelDescriptor, ChannelStatus, QualityFlag};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CanonicalStatus {
    Available {
        channel_index: u32,
        source_name: String,
        hz: Option<u32>,
        verified: bool,
    },
    /// Mapped, but the channel carries a quality flag that makes values
    /// uncertain (unit caveat, ambiguous conversion, truncation).
    Ambiguous {
        channel_index: u32,
        source_name: String,
        reasons: Vec<String>,
    },
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityReport {
    pub canonical: BTreeMap<String, CanonicalStatus>,
    pub source_channels_total: usize,
    pub source_channels_available: usize,
    pub source_channels_unsupported: Vec<String>,
    pub source_channels_unknown_unit: Vec<String>,
    pub source_channels_flagged: Vec<String>,
    /// Nominal rate (Hz) -> number of channels. Key `irregular`/`unknown` for others.
    pub rates: BTreeMap<String, usize>,
}

fn flag_reason(f: &QualityFlag) -> Option<String> {
    match f {
        QualityFlag::UnitCaveat { note } => Some(format!("unit caveat: {note}")),
        QualityFlag::ConversionAmbiguous { note } => Some(format!("conversion ambiguous: {note}")),
        QualityFlag::ConversionInvalid { note } => Some(format!("conversion invalid: {note}")),
        QualityFlag::DatatypeAmbiguous { note } => Some(format!("datatype ambiguous: {note}")),
        QualityFlag::Truncated {
            declared,
            available,
        } => Some(format!("truncated: {available}/{declared} samples")),
        QualityFlag::RateUnknown => Some("rate unknown".into()),
        QualityFlag::UnitUnknown
        | QualityFlag::MappingUnverified { .. }
        | QualityFlag::Note { .. } => None,
    }
}

impl CapabilityReport {
    pub fn from_channels(channels: &[ChannelDescriptor]) -> Self {
        let mut canonical: BTreeMap<String, CanonicalStatus> = catalog()
            .into_iter()
            .map(|c| (c.id, CanonicalStatus::Missing))
            .collect();
        let mut rates = BTreeMap::new();
        let mut unsupported = Vec::new();
        let mut unknown_unit = Vec::new();
        let mut flagged = Vec::new();
        let mut available = 0;
        for ch in channels {
            match &ch.status {
                ChannelStatus::Available => available += 1,
                ChannelStatus::Unsupported { reason } => {
                    unsupported.push(format!("{}: {reason}", ch.source_name));
                    continue;
                }
            }
            let key = match ch.cadence {
                Cadence::Uniform { hz } => hz.to_string(),
                Cadence::Irregular => "irregular".into(),
                Cadence::Unknown => "unknown".into(),
            };
            *rates.entry(key).or_insert(0usize) += 1;
            if ch.unit.is_none() {
                unknown_unit.push(format!("{} [{}]", ch.source_name, ch.source_unit));
            }
            let reasons: Vec<String> = ch.quality.iter().filter_map(flag_reason).collect();
            if !reasons.is_empty() {
                flagged.push(format!("{}: {}", ch.source_name, reasons.join("; ")));
            }
            if let Some(m) = &ch.canonical {
                let status = if reasons.is_empty() {
                    CanonicalStatus::Available {
                        channel_index: ch.index,
                        source_name: ch.source_name.clone(),
                        hz: ch.nominal_hz(),
                        verified: m.verified,
                    }
                } else {
                    CanonicalStatus::Ambiguous {
                        channel_index: ch.index,
                        source_name: ch.source_name.clone(),
                        reasons,
                    }
                };
                canonical.insert(m.canonical_id.clone(), status);
            }
        }
        CapabilityReport {
            canonical,
            source_channels_total: channels.len(),
            source_channels_available: available,
            source_channels_unsupported: unsupported,
            source_channels_unknown_unit: unknown_unit,
            source_channels_flagged: flagged,
            rates,
        }
    }

    pub fn canonical_available(&self) -> usize {
        self.canonical
            .values()
            .filter(|s| matches!(s, CanonicalStatus::Available { .. }))
            .count()
    }
}
