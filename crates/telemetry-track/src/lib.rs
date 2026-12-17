//! Simulator-independent track geometry and vehicle positions (ADR-0010,
//! CR-018).
//!
//! Static geometry, dynamic positions, track/layout identity and quality /
//! provenance are separate concepts. Nothing here derives positions from
//! speed, yaw rate, integrated distance or curvature alignment; current
//! production recordings have no position source and are reported as
//! unavailable. Synthetic geometry and positions exist for development and
//! tests and are always labelled synthetic.

pub mod geometry;
pub mod overlay;
pub mod position;
pub mod source;

pub use geometry::{Geometry, GeometryError, TrackIdentity};
pub use position::{PosQuality, PositionFrame, VehiclePosition};
