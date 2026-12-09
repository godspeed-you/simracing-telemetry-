//! Simulator-independent telemetry core.
//!
//! This crate defines the normalized telemetry contract described in
//! `TELEMETRY.md`: units, channel descriptors with provenance, sample
//! buffers with explicit validity, session identity, lap boundaries with
//! certainty, capability reports and the [`source::TelemetrySource`]
//! contract that both recorded (replay) and live sources implement.
//!
//! The core has no dependency on any simulator, file format or operating
//! system API. Source adapters (MoTeC import, AC EVO collector, ...) depend
//! on this crate, never the other way round.

pub mod canonical;
pub mod capability;
pub mod channel;
pub mod f16;
pub mod hash;
pub mod sample;
pub mod session;
pub mod source;
pub mod units;

use serde::{Deserialize, Serialize};
use std::fmt;

/// Version of the normalized telemetry schema (channel descriptors, sample
/// semantics, session metadata).
///
/// Compatibility policy (see `docs/SCHEMA.md`):
/// * `major` changes when existing fields change meaning or are removed.
///   Readers must reject data with an unknown major version.
/// * `minor` changes when optional fields are added. Readers accept any
///   minor version of a known major version and ignore unknown fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SchemaVersion {
    pub major: u16,
    pub minor: u16,
}

/// The schema version produced by this build.
pub const SCHEMA_VERSION: SchemaVersion = SchemaVersion { major: 1, minor: 0 };

impl SchemaVersion {
    /// Returns `true` when data written with `self` can be read by a reader
    /// implementing [`SCHEMA_VERSION`].
    pub fn is_readable(self) -> bool {
        self.major == SCHEMA_VERSION.major
    }
}

impl fmt::Display for SchemaVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_compatibility_policy() {
        assert!(SchemaVersion { major: 1, minor: 0 }.is_readable());
        assert!(SchemaVersion { major: 1, minor: 7 }.is_readable());
        assert!(!SchemaVersion { major: 2, minor: 0 }.is_readable());
        assert!(!SchemaVersion { major: 0, minor: 9 }.is_readable());
        assert_eq!(SCHEMA_VERSION.to_string(), "1.0");
    }
}
