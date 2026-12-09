//! Session identity, provenance and lap boundaries.

use crate::SchemaVersion;
use crate::channel::ChannelDescriptor;
use crate::sample::ChannelData;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Stable session identifier, derived from the source content hash so that
/// re-importing identical bytes yields the same ID.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub String);

impl SessionId {
    /// `s-` + first 16 hex chars of the source SHA-256.
    pub fn from_source_sha256(hex: &str) -> Self {
        SessionId(format!("s-{}", &hex[..hex.len().min(16)]))
    }

    /// Accepts only IDs of the form produced by [`Self::from_source_sha256`]
    /// (safe for file names).
    pub fn parse(s: &str) -> Option<Self> {
        let ok = s.len() == 18
            && s.starts_with("s-")
            && s[2..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        ok.then(|| SessionId(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A metadata value together with where it came from. Unknown values are
/// represented by `None`, never by a guessed default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attributed {
    pub value: String,
    /// e.g. `ld.header.vehicle_id`, `cli --simulator`, `ldx.details`.
    pub origin: String,
}

impl Attributed {
    pub fn new(value: impl Into<String>, origin: impl Into<String>) -> Self {
        Attributed {
            value: value.into(),
            origin: origin.into(),
        }
    }

    /// `None` for empty/whitespace values.
    pub fn non_empty(value: &str, origin: &str) -> Option<Self> {
        let v = value.trim();
        (!v.is_empty()).then(|| Attributed::new(v, origin))
    }
}

/// Session identity (`TELEMETRY.md`). Every field may be unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionIdentity {
    pub simulator: Option<Attributed>,
    pub simulator_build: Option<Attributed>,
    pub car: Option<Attributed>,
    pub venue: Option<Attributed>,
    pub layout: Option<Attributed>,
    pub conditions: Option<Attributed>,
    pub setup: Option<Attributed>,
    pub event: Option<Attributed>,
    pub session_name: Option<Attributed>,
    pub recorded_date: Option<Attributed>,
    pub recorded_time: Option<Attributed>,
    pub device: Option<Attributed>,
    /// Personal data. Stored locally only; redacted in reports by default.
    pub driver: Option<Attributed>,
    /// Free text; may contain personal data. Redacted in reports by default.
    pub comment: Option<Attributed>,
}

impl SessionIdentity {
    /// Copy with personal fields replaced by a redaction marker (presence is kept).
    pub fn redacted(&self) -> Self {
        let mut c = self.clone();
        let red = |f: &Option<Attributed>| {
            f.as_ref()
                .map(|a| Attributed::new("<redacted>", a.origin.clone()))
        };
        c.driver = red(&self.driver);
        c.comment = red(&self.comment);
        c
    }
}

/// Kind of recording the session was imported from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    MotecLd,
    /// Raw snapshots from a native live collector.
    NativeRaw,
    /// Synthetic data generated for tests.
    Synthetic,
}

/// A file that contributed to the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    pub role: String,
    pub file_name: String,
    pub sha256: String,
    pub size: u64,
    /// `parsed`, `absent`, `rejected: <reason>` ...
    pub status: String,
}

/// Provenance of the imported data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInfo {
    pub kind: SourceKind,
    pub files: Vec<SourceFile>,
    /// Parser name and version, e.g. `telemetry-motec 0.0.1 (ld-reader-1)`.
    pub parser: String,
    pub mapping_version: String,
    /// True when the source is marked as synthetic test data.
    pub synthetic: bool,
}

impl SourceInfo {
    /// SHA-256 of the primary file (role `primary`).
    pub fn primary_sha256(&self) -> Option<&str> {
        self.files
            .iter()
            .find(|f| f.role == "primary")
            .map(|f| f.sha256.as_str())
    }
}

/// Tri-state flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tristate {
    Yes,
    No,
    Unknown,
}

/// Certainty of a lap boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "certainty", rename_all = "snake_case")]
pub enum LapCertainty {
    Verified { evidence: String },
    Uncertain { reasons: Vec<String> },
}

/// A lap (or timed segment) within a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lap {
    /// 0-based position in the session.
    pub index: u32,
    pub start_ns: i64,
    pub end_ns: i64,
    /// Where the boundary came from, e.g. `ldx.marker`.
    pub boundary_source: String,
    pub certainty: LapCertainty,
    /// Lap validity as reported by the source; unknown unless stated.
    pub valid: Tristate,
    /// Whether the lap covers a complete timed lap (not out/in lap).
    pub complete: Tristate,
}

impl Lap {
    pub fn duration_ns(&self) -> i64 {
        self.end_ns - self.start_ns
    }

    /// Only confidently valid, complete, verified laps may become PB candidates.
    pub fn is_pb_candidate(&self) -> bool {
        matches!(self.certainty, LapCertainty::Verified { .. })
            && self.valid == Tristate::Yes
            && self.complete == Tristate::Yes
    }
}

/// Session metadata (everything except sample data).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub schema_version: SchemaVersion,
    pub id: SessionId,
    pub source: SourceInfo,
    pub identity: SessionIdentity,
    /// Max over channels of last sample timestamp (0 if no samples).
    pub duration_ns: i64,
    pub laps: Vec<Lap>,
    /// Additional verbatim source metadata (e.g. LDX details).
    pub source_metadata: BTreeMap<String, String>,
    /// Session-level notes about uncertainty and limitations.
    pub notes: Vec<String>,
    pub channels: Vec<ChannelDescriptor>,
}

/// A complete session: metadata plus channel samples. `channels[i]` and
/// `meta.channels[i]` describe the same channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub meta: SessionMeta,
    pub channels: Vec<ChannelData>,
}

impl Session {
    pub fn total_samples(&self) -> u64 {
        self.channels.iter().map(|c| c.len() as u64).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_parse_is_strict() {
        let id = SessionId::from_source_sha256(
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        );
        assert_eq!(id.as_str(), "s-e3b0c44298fc1c14");
        assert_eq!(SessionId::parse(id.as_str()), Some(id));
        for bad in [
            "",
            "s-",
            "s-../../etc/pas",
            "s-E3B0C44298FC1C14",
            "x-e3b0c44298fc1c14",
        ] {
            assert!(SessionId::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn redaction_keeps_presence() {
        let id = SessionIdentity {
            driver: Some(Attributed::new("Jane Doe", "ld.header.driver")),
            car: Some(Attributed::new("Car", "x")),
            ..Default::default()
        };
        let r = id.redacted();
        assert_eq!(r.driver.unwrap().value, "<redacted>");
        assert!(r.comment.is_none());
        assert_eq!(r.car.unwrap().value, "Car");
    }

    #[test]
    fn uncertain_laps_are_not_pb_candidates() {
        let lap = Lap {
            index: 0,
            start_ns: 0,
            end_ns: 1,
            boundary_source: "test".into(),
            certainty: LapCertainty::Uncertain {
                reasons: vec!["x".into()],
            },
            valid: Tristate::Yes,
            complete: Tristate::Yes,
        };
        assert!(!lap.is_pb_candidate());
        let lap = Lap {
            certainty: LapCertainty::Verified {
                evidence: "e".into(),
            },
            ..lap
        };
        assert!(lap.is_pb_candidate());
        assert!(
            !Lap {
                valid: Tristate::Unknown,
                ..lap
            }
            .is_pb_candidate()
        );
    }
}
