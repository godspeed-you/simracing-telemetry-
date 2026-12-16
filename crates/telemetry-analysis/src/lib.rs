//! Reference-comparison algorithms for SPEC-003B (ADR-0006).
//!
//! Pure functions and state machines: no I/O, no async, no platform code.
//! Inputs are native samples; nothing is globally resampled. Every result
//! carries the algorithm versions it was computed with, and changing any
//! parameter changes a version string (ADR-0005 §5, ADR-0006 §2).
//!
//! Nothing here validates real track position or timing. "Anchored" means
//! "matched curvature features", not a verified position.

pub mod align;
pub mod anchors;
pub mod curvature;
pub mod intervals;
pub mod metrics;
pub mod odometer;
pub mod reference;
pub mod relations;
pub mod roles;
pub mod series;
pub mod synth;

use serde::{Deserialize, Serialize};

/// Odometer rule (gap-aware trapezoid on native SPEED).
pub const ODOMETER_VERSION: &str = "odometer-1";
/// Curvature grid rule.
pub const CURVATURE_VERSION: &str = "curvature-1";
/// Anchor detection and matching rule.
pub const ANCHORS_VERSION: &str = "anchors-1";
/// Mapping, horizon and correction rule.
pub const ALIGN_VERSION: &str = "align-1";
/// Interval boundary and classification rule.
pub const LAPS_VERSION: &str = "laps-1";
/// Recording relation rule.
pub const OVERLAP_VERSION: &str = "overlap-1";
/// Event and segment metric rule.
pub const METRICS_VERSION: &str = "metrics-1";
/// Source channel role table (MoTeC export names, inferred semantics).
pub const ROLES_VERSION: &str = "roles-1";

/// All rule versions that influence a comparison result, in a fixed order.
pub fn rule_versions() -> [(&'static str, &'static str); 8] {
    [
        ("odometer", ODOMETER_VERSION),
        ("curvature", CURVATURE_VERSION),
        ("anchors", ANCHORS_VERSION),
        ("align", ALIGN_VERSION),
        ("laps", LAPS_VERSION),
        ("overlap", OVERLAP_VERSION),
        ("metrics", METRICS_VERSION),
        ("roles", ROLES_VERSION),
    ]
}

/// Alignment state of one output sample (ADR-0006 §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Quality {
    Unavailable = 0,
    Provisional = 1,
    Anchored = 2,
    Normalized = 3,
    DistanceOnly = 4,
    /// Reserved for a future verified position provider (SPEC-005). Never
    /// produced by this crate.
    Position = 5,
}

impl Quality {
    pub fn code(self) -> u8 {
        self as u8
    }

    /// Stable machine key (the serde name).
    pub fn key(self) -> &'static str {
        match self {
            Quality::Unavailable => "unavailable",
            Quality::Provisional => "provisional",
            Quality::Anchored => "anchored",
            Quality::Normalized => "normalized",
            Quality::DistanceOnly => "distance_only",
            Quality::Position => "position",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Quality::Unavailable => "unavailable",
            Quality::Provisional => "provisional",
            Quality::Anchored => "anchored estimate",
            Quality::Normalized => "normalized estimate",
            Quality::DistanceOnly => "distance-only estimate",
            Quality::Position => "position",
        }
    }
}

/// Why an output is unavailable (or a qualifier of an available one).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Reason {
    None = 0,
    /// No comparable start boundary has been crossed yet.
    NoStart = 1,
    /// Beyond the provisional horizon after the last accepted anchor.
    Horizon = 2,
    /// Mapped progress beyond the reference interval.
    BeyondReference = 3,
    /// Reset (respawn) detected; unavailable until the next boundary.
    Reset = 4,
    /// Missing data longer than the bridging limit.
    Gap = 5,
    /// Reverse gear (inferred) seen; unavailable until the next boundary.
    Reverse = 6,
    /// Non-increasing timestamp.
    InvalidTime = 7,
    /// The matched reference point lies on a stationary plateau.
    ReferenceStationary = 8,
    /// Current run exceeds the configured length cap.
    RunTooLong = 9,
    /// The sample lies inside a bridged (estimated) gap.
    BridgedGap = 10,
    /// Invalid SPEED sample.
    InvalidSample = 11,
}

impl Reason {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn text(self) -> &'static str {
        match self {
            Reason::None => "",
            Reason::NoStart => "waiting for a comparable start boundary",
            Reason::Horizon => "beyond the provisional horizon; waiting for the next anchor",
            Reason::BeyondReference => "beyond the reference interval",
            Reason::Reset => "reset detected; unavailable until the next boundary",
            Reason::Gap => "data gap longer than 1 s; unavailable until the next boundary",
            Reason::Reverse => "reverse motion; unavailable until the next boundary",
            Reason::InvalidTime => "non-increasing timestamp",
            Reason::ReferenceStationary => {
                "reference stationary at this point; time delta withheld"
            }
            Reason::RunTooLong => "run longer than the supported maximum",
            Reason::BridgedGap => "inside a bridged data gap (estimate only)",
            Reason::InvalidSample => "invalid speed sample",
        }
    }
}

/// Finite-or-none helper: arithmetic results that feed outputs must be
/// finite; anything else becomes a typed absence.
#[inline]
pub(crate) fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}
