//! Assetto Corsa EVO adapter — **preparation only** (SPEC-001 req. 6, F07).
//!
//! Status: no official, provenance-documented AC EVO shared-memory ABI was
//! available while this was written, and the gaming PC was unavailable.
//! Therefore this crate contains **no** struct layout, mapping name, region
//! size, unit or sign convention for AC EVO. It provides:
//!
//! * [`region::RegionSpec`]: a caller-supplied description of a read-only
//!   memory region (name, optional packet-counter offset). Nothing is
//!   assumed; candidate names reported by community projects are listed in
//!   `docs/ACEVO-ABI.md` as unverified leads only.
//! * [`region::RegionSource`]: the read-only snapshot contract, with an
//!   in-memory implementation for synthetic tests and a Windows named
//!   file-mapping implementation (`cfg(windows)`, read-only view).
//! * [`recorder`]: a bounded raw snapshot recorder with monotonic
//!   timestamps, sequence numbers, packet-counter consistency checks and
//!   explicit gap / overrun / unavailable markers.
//! * [`raw`]: the checksummed, compressed raw recording format and a
//!   verifying reader (truncation detected, never silently accepted).
//!
//! Decoding raw snapshots into normalized telemetry is blocked until the
//! ABI is verified on the gaming PC (SPEC-005, gate N01/N02).

pub mod raw;
pub mod recorder;
pub mod region;
#[cfg(windows)]
pub mod windows;
