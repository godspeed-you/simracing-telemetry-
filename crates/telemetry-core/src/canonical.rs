//! Canonical channel catalog (`TELEMETRY.md`) and source-to-canonical mapping.
//!
//! Mapping rules match a source channel by exact source name *and* exact
//! source unit. A rule is rejected when the source unit does not resolve to
//! the canonical unit. Rules carry a `verified` flag; unverified rules are
//! applied but flagged ([`crate::channel::QualityFlag::MappingUnverified`])
//! and never silently treated as validated.
//!
//! No default AC EVO / MoTeC rules ship with v0.0.1: the real recordings
//! have not been inventoried yet (see `STATE.md`). Rules are supplied as
//! JSON (`simtel import --mapping rules.json`).

use crate::channel::{CanonicalMapping, ChannelDescriptor, QualityFlag, Scope};
use crate::units::Unit;
use serde::{Deserialize, Serialize};

/// A canonical channel definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CanonicalChannel {
    pub id: String,
    pub unit: Unit,
    pub scope: Scope,
    pub note: &'static str,
}

const WHEELS: [(&str, Scope); 4] = [
    ("fl", Scope::WheelFl),
    ("fr", Scope::WheelFr),
    ("rl", Scope::WheelRl),
    ("rr", Scope::WheelRr),
];

/// The canonical catalog from `TELEMETRY.md`, wheel channels expanded.
pub fn catalog() -> Vec<CanonicalChannel> {
    use Unit::*;
    let v = |id: &str, unit, note| CanonicalChannel {
        id: id.to_string(),
        unit,
        scope: Scope::Vehicle,
        note,
    };
    let mut out = vec![
        v("vehicle.speed", MetrePerSecond, "nonnegative magnitude"),
        v("input.throttle", Ratio, "0..1"),
        v("input.brake", Ratio, "0..1, not brake pressure"),
        v("input.clutch", Ratio, "0..1"),
        v(
            "input.steering",
            Radian,
            "steering wheel angle, not road wheel",
        ),
        v("engine.rpm", RevolutionsPerMinute, "nonnegative"),
        v("gearbox.gear", Integer, "reverse -1, neutral 0, forward 1+"),
        v(
            "accel.longitudinal",
            MetrePerSecondSquared,
            "forward positive (proposed)",
        ),
        v(
            "accel.lateral",
            MetrePerSecondSquared,
            "left positive (proposed)",
        ),
        v(
            "accel.vertical",
            MetrePerSecondSquared,
            "up positive (proposed)",
        ),
        v("pose.x", Metre, "source frame metadata required"),
        v("pose.y", Metre, "source frame metadata required"),
        v("pose.z", Metre, "source frame metadata required"),
        v("pose.yaw", Radian, "sign documented"),
        v("pose.yaw_rate", RadianPerSecond, "sign documented"),
        v("track.distance", Metre, "circuit progress, not odometer"),
        v("lap.elapsed", Second, "lap boundary source"),
        v(
            "vehicle.ride_height_front",
            Metre,
            "measurement point metadata",
        ),
        v(
            "vehicle.ride_height_rear",
            Metre,
            "measurement point metadata",
        ),
        v("assist.abs_active", Boolean, "intervention, not setting"),
        v("assist.tc_active", Boolean, "intervention, not setting"),
        v(
            "setup.brake_bias",
            Ratio,
            "front fraction after verification",
        ),
        v("fuel.remaining", Litre, "if available"),
    ];
    let wheel_channels: [(&str, Unit, &'static str); 11] = [
        ("load", Newton, "vertical load"),
        ("slip_angle", Radian, "source definition required"),
        ("slip_ratio", Ratio, "source definition required"),
        ("force_long", Newton, "tyre frame"),
        ("force_lat", Newton, "tyre frame"),
        ("travel", Metre, "compression direction explicit"),
        ("pressure", Pascal, "gauge/absolute metadata"),
        ("temp_inner", DegreeCelsius, "surface/core distinction"),
        ("temp_middle", DegreeCelsius, "surface/core distinction"),
        ("temp_outer", DegreeCelsius, "surface/core distinction"),
        ("brake_torque", NewtonMetre, "source convention"),
    ];
    for (w, scope) in WHEELS {
        for (name, unit, note) in wheel_channels {
            out.push(CanonicalChannel {
                id: format!("wheel.{w}.{name}"),
                unit,
                scope,
                note,
            });
        }
    }
    out
}

/// One mapping rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappingRule {
    pub id: String,
    pub source_name: String,
    pub source_unit: String,
    pub canonical_id: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub note: String,
}

/// A versioned set of mapping rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappingTable {
    pub version: String,
    pub rules: Vec<MappingRule>,
}

impl MappingTable {
    /// The built-in table for MoTeC imports: intentionally empty until the
    /// real AC EVO recordings are inventoried.
    pub fn builtin_empty() -> Self {
        MappingTable {
            version: "builtin-0 (no rules; real-data inventory pending)".to_string(),
            rules: Vec::new(),
        }
    }

    /// Validate rule references against the catalog.
    pub fn validate(&self) -> Result<(), String> {
        let cat = catalog();
        let mut ids = std::collections::BTreeSet::new();
        for r in &self.rules {
            if !ids.insert(&r.id) {
                return Err(format!("duplicate rule id {}", r.id));
            }
            if !cat.iter().any(|c| c.id == r.canonical_id) {
                return Err(format!(
                    "rule {}: unknown canonical id {}",
                    r.id, r.canonical_id
                ));
            }
        }
        Ok(())
    }

    /// Apply rules to descriptors. Returns human-readable rejection notes.
    /// A canonical ID is assigned to at most one channel; later matches are
    /// rejected as ambiguous.
    pub fn apply(&self, channels: &mut [ChannelDescriptor]) -> Vec<String> {
        let cat = catalog();
        let mut notes = Vec::new();
        let mut taken = std::collections::BTreeMap::<String, u32>::new();
        for ch in channels.iter_mut() {
            if !ch.is_available() {
                continue;
            }
            for r in self
                .rules
                .iter()
                .filter(|r| r.source_name == ch.source_name && r.source_unit == ch.source_unit)
            {
                let Some(c) = cat.iter().find(|c| c.id == r.canonical_id) else {
                    notes.push(format!("rule {}: unknown canonical id", r.id));
                    continue;
                };
                if ch.si_unit() != Some(c.unit) {
                    notes.push(format!(
                        "rule {} rejected for channel {:?}: unit {:?} does not resolve to {}",
                        r.id, ch.source_name, ch.source_unit, c.unit
                    ));
                    continue;
                }
                if let Some(other) = taken.get(&c.id) {
                    notes.push(format!(
                        "rule {} rejected for channel {:?}: {} already mapped to channel #{other}",
                        r.id, ch.source_name, c.id
                    ));
                    continue;
                }
                taken.insert(c.id.clone(), ch.index);
                ch.scope = c.scope;
                ch.canonical = Some(CanonicalMapping {
                    canonical_id: c.id.clone(),
                    rule_id: r.id.clone(),
                    mapping_version: self.version.clone(),
                    verified: r.verified,
                });
                if !r.verified {
                    ch.quality
                        .push(QualityFlag::MappingUnverified { rule: r.id.clone() });
                }
                break;
            }
        }
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_ids_unique_and_complete() {
        let c = catalog();
        let mut ids: Vec<_> = c.iter().map(|c| c.id.clone()).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(n, ids.len());
        assert_eq!(n, 23 + 4 * 11);
        assert!(ids.contains(&"wheel.rr.brake_torque".to_string()));
    }

    #[test]
    fn validate_rejects_unknown_and_duplicate() {
        let mut t = MappingTable {
            version: "t".into(),
            rules: vec![MappingRule {
                id: "a".into(),
                source_name: "S".into(),
                source_unit: "km/h".into(),
                canonical_id: "vehicle.nope".into(),
                verified: false,
                note: String::new(),
            }],
        };
        assert!(t.validate().is_err());
        t.rules[0].canonical_id = "vehicle.speed".into();
        assert!(t.validate().is_ok());
        t.rules.push(t.rules[0].clone());
        assert!(t.validate().is_err());
    }
}
