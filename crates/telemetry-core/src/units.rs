//! Units and source-unit normalization.
//!
//! Internally all canonical values are SI (or explicitly dimensionless).
//! Source units are preserved verbatim. A source unit is only normalized
//! when its string matches an entry of [`UNIT_TABLE`] exactly; unknown
//! units are never guessed (`TELEMETRY.md`).

use serde::{Deserialize, Serialize};
use std::fmt;

/// Internal unit of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    MetrePerSecond,
    MetrePerSecondSquared,
    Metre,
    Second,
    Radian,
    RadianPerSecond,
    Newton,
    NewtonMetre,
    Pascal,
    DegreeCelsius,
    Litre,
    /// Dimensionless ratio, nominally 0..1 for pedal inputs.
    Ratio,
    RevolutionsPerMinute,
    Watt,
    Joule,
    /// Discrete integer quantity (gear, counters).
    Integer,
    Boolean,
}

impl Unit {
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::MetrePerSecond => "m/s",
            Unit::MetrePerSecondSquared => "m/s²",
            Unit::Metre => "m",
            Unit::Second => "s",
            Unit::Radian => "rad",
            Unit::RadianPerSecond => "rad/s",
            Unit::Newton => "N",
            Unit::NewtonMetre => "N·m",
            Unit::Pascal => "Pa",
            Unit::DegreeCelsius => "°C",
            Unit::Litre => "L",
            Unit::Ratio => "ratio",
            Unit::RevolutionsPerMinute => "rpm",
            Unit::Watt => "W",
            Unit::Joule => "J",
            Unit::Integer => "integer",
            Unit::Boolean => "bool",
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

/// Affine transform `si = source * scale + offset`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Affine {
    pub scale: f64,
    pub offset: f64,
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        scale: 1.0,
        offset: 0.0,
    };

    #[inline]
    pub fn apply(&self, v: f64) -> f64 {
        v * self.scale + self.offset
    }
}

/// Result of resolving a source unit string.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitResolution {
    /// Internal SI unit.
    pub unit: Unit,
    /// Transform from source unit to `unit`.
    pub to_si: Affine,
    /// Version of the unit table that produced this resolution.
    pub table_version: String,
    /// Caveat that must be shown alongside converted values, if any.
    pub caveat: Option<String>,
}

/// Version identifier of [`UNIT_TABLE`]. Bump when entries change.
pub const UNIT_TABLE_VERSION: &str = "units-2";

const DEG: f64 = std::f64::consts::PI / 180.0;
/// Standard gravity (CGPM 1901), used only for the literal "G" unit.
pub const STANDARD_GRAVITY: f64 = 9.806_65;

/// `(source unit string, unit, scale, offset, caveat)`.
///
/// Only physically unambiguous unit symbols are listed. Ambiguous symbols
/// (for example lowercase `g`, which may mean gram or g-force) are
/// intentionally absent and stay unknown.
pub const UNIT_TABLE: &[(&str, Unit, f64, f64, Option<&str>)] = &[
    ("m/s", Unit::MetrePerSecond, 1.0, 0.0, None),
    ("km/h", Unit::MetrePerSecond, 1.0 / 3.6, 0.0, None),
    ("mph", Unit::MetrePerSecond, 0.447_04, 0.0, None),
    ("m/s2", Unit::MetrePerSecondSquared, 1.0, 0.0, None),
    ("m/s^2", Unit::MetrePerSecondSquared, 1.0, 0.0, None),
    ("m/s²", Unit::MetrePerSecondSquared, 1.0, 0.0, None),
    (
        "G",
        Unit::MetrePerSecondSquared,
        STANDARD_GRAVITY,
        0.0,
        Some(
            "g-force scaled by standard gravity; whether the source includes gravity and its axis signs are unverified",
        ),
    ),
    ("m", Unit::Metre, 1.0, 0.0, None),
    ("cm", Unit::Metre, 0.01, 0.0, None),
    ("mm", Unit::Metre, 0.001, 0.0, None),
    ("km", Unit::Metre, 1000.0, 0.0, None),
    ("s", Unit::Second, 1.0, 0.0, None),
    ("ms", Unit::Second, 0.001, 0.0, None),
    ("rad", Unit::Radian, 1.0, 0.0, None),
    ("deg", Unit::Radian, DEG, 0.0, None),
    ("°", Unit::Radian, DEG, 0.0, None),
    ("rad/s", Unit::RadianPerSecond, 1.0, 0.0, None),
    ("deg/s", Unit::RadianPerSecond, DEG, 0.0, None),
    ("N", Unit::Newton, 1.0, 0.0, None),
    ("kN", Unit::Newton, 1000.0, 0.0, None),
    ("Nm", Unit::NewtonMetre, 1.0, 0.0, None),
    ("N.m", Unit::NewtonMetre, 1.0, 0.0, None),
    ("N·m", Unit::NewtonMetre, 1.0, 0.0, None),
    (
        "Pa",
        Unit::Pascal,
        1.0,
        0.0,
        Some("gauge vs absolute pressure unverified"),
    ),
    (
        "kPa",
        Unit::Pascal,
        1000.0,
        0.0,
        Some("gauge vs absolute pressure unverified"),
    ),
    (
        "bar",
        Unit::Pascal,
        100_000.0,
        0.0,
        Some("gauge vs absolute pressure unverified"),
    ),
    (
        "psi",
        Unit::Pascal,
        6_894.757_293_168_361,
        0.0,
        Some("gauge vs absolute pressure unverified"),
    ),
    ("C", Unit::DegreeCelsius, 1.0, 0.0, None),
    ("°C", Unit::DegreeCelsius, 1.0, 0.0, None),
    ("degC", Unit::DegreeCelsius, 1.0, 0.0, None),
    ("l", Unit::Litre, 1.0, 0.0, None),
    ("L", Unit::Litre, 1.0, 0.0, None),
    ("%", Unit::Ratio, 0.01, 0.0, None),
    ("rpm", Unit::RevolutionsPerMinute, 1.0, 0.0, None),
    // units-2: seen in the owner's MoTeC exports (docs/data/MOTEC-INVENTORY.md).
    ("1/min", Unit::RevolutionsPerMinute, 1.0, 0.0, None),
    ("W", Unit::Watt, 1.0, 0.0, None),
    ("kW", Unit::Watt, 1000.0, 0.0, None),
    ("J", Unit::Joule, 1.0, 0.0, None),
    ("kJ", Unit::Joule, 1000.0, 0.0, None),
];

/// Resolve a source unit string. Matching is exact after trimming ASCII
/// whitespace; `None` means the unit is unknown and values must remain in
/// source units, flagged accordingly.
pub fn resolve_source_unit(source_unit: &str) -> Option<UnitResolution> {
    let key = source_unit.trim();
    UNIT_TABLE
        .iter()
        .find(|(s, ..)| *s == key)
        .map(|&(_, unit, scale, offset, caveat)| UnitResolution {
            unit,
            to_si: Affine { scale, offset },
            table_version: UNIT_TABLE_VERSION.to_string(),
            caveat: caveat.map(str::to_string),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_units_resolve_exactly() {
        let kmh = resolve_source_unit("km/h").unwrap();
        assert_eq!(kmh.unit, Unit::MetrePerSecond);
        assert!((kmh.to_si.apply(36.0) - 10.0).abs() < 1e-12);
        let deg = resolve_source_unit(" deg ").unwrap();
        assert!((deg.to_si.apply(180.0) - std::f64::consts::PI).abs() < 1e-12);
        let pct = resolve_source_unit("%").unwrap();
        assert_eq!(pct.unit, Unit::Ratio);
        assert!((pct.to_si.apply(50.0) - 0.5).abs() < 1e-15);
        assert!(resolve_source_unit("bar").unwrap().caveat.is_some());
        let kj = resolve_source_unit("kJ").unwrap();
        assert_eq!(kj.unit, Unit::Joule);
        assert_eq!(kj.to_si.apply(2.0), 2000.0);
        assert_eq!(
            resolve_source_unit("1/min").unwrap().unit,
            Unit::RevolutionsPerMinute
        );
    }

    #[test]
    fn unknown_or_ambiguous_units_are_not_guessed() {
        for u in [
            "", "g", "KM/H", "kmh", "deg C", "unknown", "Volts", "..", "no", "w", "kj",
        ] {
            assert!(resolve_source_unit(u).is_none(), "{u:?} must stay unknown");
        }
    }

    #[test]
    fn table_has_no_duplicate_keys() {
        let mut keys: Vec<_> = UNIT_TABLE.iter().map(|e| e.0).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(n, keys.len());
    }
}
