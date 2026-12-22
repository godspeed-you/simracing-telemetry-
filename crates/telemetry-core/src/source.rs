//! Source contract shared by recorded (replay) and live sources.
//!
//! A source emits [`SourceEvent`]s. Consumers (recorder, analysis, display
//! fanout) handle replay and live data through the same trait, so they
//! cannot tell — and must not depend on — whether data is recorded or live,
//! except through the explicit [`SourceMode`] in the session header.

use crate::channel::ChannelDescriptor;
use crate::sample::SampleValidity;
use crate::session::SessionMeta;
use crate::{SCHEMA_VERSION, SchemaVersion};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// Whether events come from a replay or a live source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceMode {
    Replay,
    Live,
}

/// Snapshot sent at stream start and after every reconnect: schema version,
/// session identity and channel list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamHeader {
    pub schema_version: SchemaVersion,
    pub mode: SourceMode,
    /// Incremented on every (re)connect; samples carry the epoch they belong to.
    pub epoch: u32,
    pub session: Arc<SessionMeta>,
}

impl StreamHeader {
    pub fn new(mode: SourceMode, epoch: u32, session: Arc<SessionMeta>) -> Self {
        StreamHeader {
            schema_version: SCHEMA_VERSION,
            mode,
            epoch,
            session,
        }
    }

    pub fn channels(&self) -> &[ChannelDescriptor] {
        &self.session.channels
    }
}

/// One timestamped sample.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// Monotonic sequence number within the stream (never reused).
    pub seq: u64,
    pub epoch: u32,
    pub channel: u32,
    /// Monotonic timestamp (ns, session time origin). For replay this is the
    /// recorded sample time; for live sources the acquisition time.
    pub t_ns: i64,
    /// Native source timestamp, when the source provides one.
    pub source_t_ns: Option<i64>,
    /// Engineering value in the channel's source unit. NaN when invalid.
    pub value: f64,
    pub validity: SampleValidity,
}

/// Why samples are missing in an interval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    /// Injected for testing (replay fault injection).
    Injected,
    /// Source-reported or detected (counter jump, read failure ...).
    SourceGap,
    /// Consumer queue overflowed; samples were dropped.
    Overflow,
    Disconnect,
}

/// Why a stream ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Completed,
    Cancelled,
    Error(String),
}

/// Events emitted by a source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SourceEvent {
    Header(StreamHeader),
    /// Samples ordered by `(t_ns, channel, sample index)`.
    Samples(Vec<Sample>),
    Gap {
        /// `None` = all channels.
        channels: Option<Vec<u32>>,
        from_ns: i64,
        to_ns: i64,
        reason: GapReason,
    },
    Disconnected {
        at_ns: i64,
    },
    Paused {
        at_ns: i64,
    },
    Resumed {
        at_ns: i64,
    },
    Seeked {
        from_ns: i64,
        to_ns: i64,
    },
    SpeedChanged {
        speed: String,
    },
    Looped {
        iteration: u32,
    },
    Ended {
        reason: EndReason,
    },
}

/// Errors from receiving source events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The producer side terminated without an `Ended` event.
    Disconnected,
    Failed(String),
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SourceError::Disconnected => f.write_str("source disconnected"),
            SourceError::Failed(m) => write!(f, "source failed: {m}"),
        }
    }
}

impl std::error::Error for SourceError {}

/// Contract implemented by replay and live sources.
pub trait TelemetrySource: Send {
    fn mode(&self) -> SourceMode;

    /// Wait up to `timeout` for the next event. `Ok(None)` = timeout. After
    /// an `Ended` event, further calls return `Err(Disconnected)`.
    fn next_event(&mut self, timeout: Duration) -> Result<Option<SourceEvent>, SourceError>;
}

/// State of a live source (ADR-0014 §3). Replay sources have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveState {
    /// The simulator's interface has not been seen yet.
    Waiting,
    Live,
    /// The simulator reports a paused session.
    Paused,
    /// The simulator plays one of its own replays (not a stored replay).
    GameReplay,
    /// The interface is readable but the producer stopped updating it.
    Stale,
    /// The interface disappeared after having been readable.
    Disconnected,
    /// The interface is readable but not one this build may decode.
    Unsupported,
}

/// What a live source reports about itself. Contains no raw source bytes
/// and no personal data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveStatus {
    /// Source kind, e.g. `acevo`.
    pub kind: String,
    pub state: LiveState,
    /// Human-readable reason or qualification of `state`.
    pub detail: String,
    /// Compatibility result, e.g. `supported`, `untested_build`.
    pub compat: Option<String>,
    /// Interface description and decoder versions in use.
    pub abi: Option<String>,
    pub decoder: Option<String>,
    /// `off`, `on` or `stopped: <reason>`.
    pub recording: String,
    /// The source is a synthetic producer (tests, development).
    pub synthetic: bool,
}

/// Thread-safe view of a live source for the server (state, counters).
pub trait LiveProbe: Send + Sync {
    fn status(&self) -> LiveStatus;
    /// Bounded diagnostics (counters, rates); no raw bytes, no paths.
    fn diagnostics(&self) -> serde_json::Value;
}

/// A live source: the event stream plus its probe.
pub trait LiveSource: TelemetrySource {
    fn probe(&self) -> Arc<dyn LiveProbe>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_with_tags() {
        let e = SourceEvent::Gap {
            channels: None,
            from_ns: 1,
            to_ns: 2,
            reason: GapReason::Injected,
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"event\":\"gap\""), "{s}");
        let back: SourceEvent = serde_json::from_str(&s).unwrap();
        assert_eq!(back, e);
    }
}
