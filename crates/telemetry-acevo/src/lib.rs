//! Assetto Corsa EVO adapter (SPEC-005A).
//!
//! * [`abi`]: the versioned per-field ABI ledger. It is the only place
//!   that knows offsets; every entry carries provenance and a confidence
//!   class (ADR-0012, `docs/ACEVO-ABI.md`).
//! * [`decode`]: the versioned decoder, a pure state machine from region
//!   observations to canonical samples, shared by live acquisition and
//!   raw replay.
//! * [`acquire`]: the read-only polling engine with reconnect and stale
//!   handling; [`region`] and (on Windows) the `windows` module provide the
//!   regions.
//! * [`raw`]: the checksummed raw recording format, versions 1 and 2
//!   (ADR-0013); [`capture`]: the concurrent recorder; [`recorder`]: the
//!   version-1 discovery recorder of v0.0.1 to v0.0.3.
//! * [`live`]: the live [`telemetry_core::source::TelemetrySource`];
//!   [`import`]: raw replay into sessions; [`synth`]: a synthetic producer
//!   for tests.
//!
//! Nothing here writes to the simulator, injects code or reads anything
//! but the three named mappings of the ledger.

pub mod abi;
pub mod acquire;
pub mod capture;
pub mod decode;
pub mod devsim;
pub mod fields;
pub mod import;
pub mod live;
pub mod raw;
pub mod recorder;
pub mod region;
pub mod session;
pub mod synth;
#[cfg(windows)]
pub mod windows;
