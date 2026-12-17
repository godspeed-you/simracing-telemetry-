//! Analytical map overlays (ADR-0010 §1.5): interfaces only in v0.0.3.
//!
//! A future overlay (Delta, Speed, Brake/Throttle, Segment Time, Vehicle
//! Balance, Tyre Condition) colours geometry sections by a value whose
//! quality travels with it. None is implemented: no validated
//! progress-to-geometry mapping exists for the current recordings, and
//! vehicle-balance or tyre-condition analysis is out of scope (SPEC-004).

/// Kinds of planned overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayKind {
    Delta,
    Speed,
    BrakeThrottle,
    SegmentTime,
    VehicleBalance,
    TyreCondition,
}

/// Quality of an overlay value; an overlay never upgrades the quality of
/// its inputs (an estimated delta stays estimated on the map).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayQuality {
    Unavailable,
    Estimated,
    Measured,
    Verified,
}

/// One coloured span along a geometry section.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct OverlaySpan {
    pub section: String,
    /// Arc length range along the section (m).
    pub from_m: f64,
    pub to_m: f64,
    pub value: Option<f64>,
    pub quality: OverlayQuality,
}

/// A provider of overlay spans for a geometry and a comparison.
pub trait OverlayProvider {
    fn kind(&self) -> OverlayKind;
    /// `None` when the overlay cannot be computed for this geometry (for
    /// example without a validated progress mapping).
    fn spans(&self, geometry_id: &str) -> Option<Vec<OverlaySpan>>;
}
