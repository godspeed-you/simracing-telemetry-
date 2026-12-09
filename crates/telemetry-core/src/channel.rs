//! Channel descriptors, provenance and quality flags.

use crate::units::{Unit, UnitResolution};
use serde::{Deserialize, Serialize};

/// Storage representation of raw source values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarType {
    I16,
    I32,
    /// IEEE binary16 stored as raw bits.
    F16,
    F32,
    F64,
}

impl ScalarType {
    pub fn width(self) -> usize {
        match self {
            ScalarType::I16 | ScalarType::F16 => 2,
            ScalarType::I32 | ScalarType::F32 => 4,
            ScalarType::F64 => 8,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            ScalarType::I16 => 1,
            ScalarType::I32 => 2,
            ScalarType::F16 => 3,
            ScalarType::F32 => 4,
            ScalarType::F64 => 5,
        }
    }

    pub fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            1 => ScalarType::I16,
            2 => ScalarType::I32,
            3 => ScalarType::F16,
            4 => ScalarType::F32,
            5 => ScalarType::F64,
            _ => return None,
        })
    }
}

/// Conversion from raw stored values to source engineering values (in the
/// source unit).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceConversion {
    /// Raw value is already the engineering value.
    Identity,
    /// MoTeC LD linear conversion. Evaluated as
    /// `raw / (scale * 10^dec_places) * mul + shift` (see
    /// `docs/formats/MOTEC-LD.md` for provenance and the documented
    /// ambiguity of the `shift`/`mul` order).
    MotecLinear {
        shift: i16,
        mul: i16,
        scale: i16,
        dec_places: i16,
    },
}

impl SourceConversion {
    /// `None` when the conversion is not evaluable (for example `scale == 0`).
    #[inline]
    pub fn apply(&self, raw: f64) -> Option<f64> {
        match *self {
            SourceConversion::Identity => Some(raw),
            SourceConversion::MotecLinear {
                shift,
                mul,
                scale,
                dec_places,
            } => {
                if scale == 0 {
                    return None;
                }
                // A single division by the combined divisor keeps the
                // result correctly rounded (e.g. 32767 / (10 * 10^1) = 327.67).
                let p = pow10(dec_places.unsigned_abs());
                let v = if dec_places >= 0 {
                    raw / (f64::from(scale) * p)
                } else {
                    raw * p / f64::from(scale)
                };
                // Identity steps are skipped so they cannot alter values
                // (e.g. -0.0 + 0.0 would become +0.0).
                let v = if mul == 1 { v } else { v * f64::from(mul) };
                Some(if shift == 0 { v } else { v + f64::from(shift) })
            }
        }
    }

    /// Whether this conversion is subject to the documented order ambiguity.
    pub fn is_order_ambiguous(&self) -> bool {
        matches!(*self, SourceConversion::MotecLinear { shift, mul, .. } if shift != 0 && mul != 1)
    }
}

/// Exact powers of ten for |exp| <= 22 (exactly representable in f64);
/// larger exponents fall back to repeated multiplication.
fn pow10(exp: u16) -> f64 {
    const T: [f64; 23] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
        1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
    ];
    match T.get(usize::from(exp)) {
        Some(v) => *v,
        None => {
            let mut v = 1e22;
            for _ in 22..exp {
                v *= 10.0;
            }
            v
        }
    }
}

/// Sampling cadence of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cadence {
    /// Nominal uniform rate declared by the source.
    Uniform {
        hz: u32,
    },
    /// Samples carry individual native timestamps.
    Irregular,
    Unknown,
}

/// Where a channel's values come from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provenance {
    /// Value reported by the source (simulator export or live interface).
    /// "Measured" from the platform's point of view: the platform did not
    /// compute it. Whether the simulator itself derived it is unknown.
    Measured { source: String },
    /// Computed by this platform.
    Derived {
        algorithm: String,
        algorithm_version: String,
        dependencies: Vec<String>,
    },
}

/// Body/wheel scope of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Session,
    Vehicle,
    WheelFl,
    WheelFr,
    WheelRl,
    WheelRr,
    /// Scope not known (unmapped source channel).
    Unknown,
}

/// Quality flags attached to a channel. Flags never alter data; they inform
/// consumers which interpretations are uncertain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "flag", rename_all = "snake_case")]
pub enum QualityFlag {
    /// Source unit string is not in the unit table; values remain in source units.
    UnitUnknown,
    /// Unit conversion carries a caveat (gravity convention, gauge pressure ...).
    UnitCaveat { note: String },
    /// Raw-to-engineering conversion has a documented ambiguity.
    ConversionAmbiguous { note: String },
    /// Conversion cannot be evaluated (e.g. zero scale); all samples invalid.
    ConversionInvalid { note: String },
    /// Source data type code is interpreted inconsistently by known parsers.
    DatatypeAmbiguous { note: String },
    /// Declared sample count exceeded available bytes; only complete samples kept.
    Truncated { declared: u64, available: u64 },
    /// Canonical mapping rule applied but not yet verified against real data.
    MappingUnverified { rule: String },
    /// Channel rate is zero/absent; timestamps could not be established.
    RateUnknown,
    /// Free-form note.
    Note { note: String },
}

/// Availability of a channel's samples.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ChannelStatus {
    /// Samples decoded and available.
    Available,
    /// Channel present in the source, but its encoding is unsupported.
    /// No samples are produced; nothing is guessed.
    Unsupported { reason: String },
}

/// Canonical mapping of a source channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanonicalMapping {
    pub canonical_id: String,
    pub rule_id: String,
    pub mapping_version: String,
    pub verified: bool,
}

/// Full description of one channel in a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelDescriptor {
    /// Position in the session channel list.
    pub index: u32,
    /// Stable identifier within the session (namespaced source ID, e.g.
    /// `motec.Speed`; canonical IDs are reported via `canonical`).
    pub id: String,
    pub display_name: String,
    pub source_name: String,
    pub source_short_name: String,
    /// Source unit string, verbatim.
    pub source_unit: String,
    /// Resolution of the source unit to SI, if known.
    pub unit: Option<UnitResolution>,
    pub scalar_type: Option<ScalarType>,
    pub conversion: SourceConversion,
    pub scope: Scope,
    pub cadence: Cadence,
    pub provenance: Provenance,
    pub status: ChannelStatus,
    pub canonical: Option<CanonicalMapping>,
    pub quality: Vec<QualityFlag>,
    pub sample_count: u64,
    /// Opaque source-specific fields preserved for diagnostics.
    #[serde(default)]
    pub source_fields: serde_json::Map<String, serde_json::Value>,
}

impl ChannelDescriptor {
    pub fn si_unit(&self) -> Option<Unit> {
        self.unit.as_ref().map(|u| u.unit)
    }

    pub fn is_available(&self) -> bool {
        matches!(self.status, ChannelStatus::Available)
    }

    pub fn nominal_hz(&self) -> Option<u32> {
        match self.cadence {
            Cadence::Uniform { hz } => Some(hz),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motec_linear_conversion() {
        let c = SourceConversion::MotecLinear {
            shift: 0,
            mul: 1,
            scale: 10,
            dec_places: 1,
        };
        assert_eq!(c.apply(1234.0), Some(12.34));
        let c = SourceConversion::MotecLinear {
            shift: 5,
            mul: 2,
            scale: 1,
            dec_places: -2,
        };
        assert_eq!(c.apply(3.0), Some(3.0 * 100.0 * 2.0 + 5.0));
        assert!(c.is_order_ambiguous());
        let zero = SourceConversion::MotecLinear {
            shift: 0,
            mul: 1,
            scale: 0,
            dec_places: 0,
        };
        assert_eq!(zero.apply(1.0), None);
        assert!(!zero.is_order_ambiguous());
        assert_eq!(SourceConversion::Identity.apply(-0.5), Some(-0.5));
    }

    #[test]
    fn pow10_extremes() {
        assert_eq!(pow10(0), 1.0);
        assert_eq!(pow10(22), 1e22);
        assert!(pow10(400).is_infinite());
    }

    #[test]
    fn scalar_codes_roundtrip() {
        for t in [
            ScalarType::I16,
            ScalarType::I32,
            ScalarType::F16,
            ScalarType::F32,
            ScalarType::F64,
        ] {
            assert_eq!(ScalarType::from_code(t.code()), Some(t));
        }
        assert_eq!(ScalarType::from_code(0), None);
    }
}
