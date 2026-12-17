//! Track and layout identity and static geometry (`simtel-geometry-1`).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const GEOMETRY_FORMAT: &str = "simtel-geometry-1";
pub const MAX_GEOMETRY_BYTES: usize = 8 << 20;
pub const MAX_SECTIONS: usize = 16;
pub const MAX_POINTS_PER_SECTION: usize = 20_000;
pub const MAX_POINTS_TOTAL: usize = 60_000;
pub const MAX_MARKERS: usize = 64;
/// Coordinates beyond this magnitude (m) are refused (no real circuit spans
/// 1,000 km; protects rendering and f32 precision).
pub const MAX_ABS_COORD_M: f64 = 1.0e6;
const MAX_TEXT: usize = 200;

/// Canonical identity of a track layout. Layouts are never interchangeable
/// (Touristenfahrten, closed-circuit Nordschleife, GP and combined layouts
/// are different layouts).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackIdentity {
    /// `None`: unknown / not simulator-specific.
    pub simulator: Option<String>,
    /// Canonical track slug.
    pub track: String,
    /// Canonical layout slug (SPEC-003 layout identity).
    pub layout: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// The coordinate system positions and geometry are expressed in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinateSystem {
    /// Identity, e.g. `simtel-synthetic-xy-1`. Geometry and positions match
    /// only when the ids are equal.
    pub id: String,
    /// Always `m` in this format.
    pub unit: String,
    /// Human description of the axes and handedness.
    pub axes: String,
    /// Heading convention, e.g. `rad, counter-clockwise from +x`.
    pub heading: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceKind {
    /// Independently verified (no current source is).
    Verified,
    /// Imported from a local file the owner supplied.
    Imported,
    /// Learned from driven trajectories (not a verified centreline).
    Learned,
    /// Incomplete geometry.
    Partial,
    /// Generated test data.
    Synthetic,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub kind: ProvenanceKind,
    /// Where it came from (no file paths).
    pub source: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    Racing,
    Pit,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub id: String,
    pub kind: SectionKind,
    /// A closed loop: the last point connects to the first. Open sections
    /// are never closed implicitly.
    pub closed: bool,
    /// Projected 2-D points (m).
    pub points: Vec<[f32; 2]>,
    /// Original 3-D points, when the source had them (same count).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points3d: Option<Vec<[f32; 3]>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    StartFinish,
    TimingLine,
    PitEntry,
    PitExit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub kind: MarkerKind,
    #[serde(default)]
    pub label: String,
    /// A segment across the track in map coordinates.
    pub a: [f32; 2],
    pub b: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    Partial,
}

/// Static geometry of one layout in one coordinate system.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Geometry {
    pub format: String,
    /// Version of this geometry for its identity (increments on change).
    pub version: u32,
    pub identity: TrackIdentity,
    pub coordinate_system: CoordinateSystem,
    pub sections: Vec<Section>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    pub completeness: Completeness,
    pub provenance: Provenance,
}

/// Axis-aligned bounds (computed, never trusted from input).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GeometryError {
    TooLarge,
    Malformed(String),
    Invalid(String),
}

impl std::fmt::Display for GeometryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GeometryError::TooLarge => {
                write!(f, "geometry file larger than {MAX_GEOMETRY_BYTES} bytes")
            }
            GeometryError::Malformed(m) => write!(f, "malformed geometry: {m}"),
            GeometryError::Invalid(m) => write!(f, "invalid geometry: {m}"),
        }
    }
}

impl std::error::Error for GeometryError {}

fn text_ok(s: &str) -> bool {
    s.len() <= MAX_TEXT && !s.chars().any(char::is_control)
}

fn slug_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn finite_in_range(v: f32) -> bool {
    v.is_finite() && f64::from(v).abs() <= MAX_ABS_COORD_M
}

impl Geometry {
    /// Parse and validate (`<= 8 MiB`, unknown fields refused).
    pub fn from_json(bytes: &[u8]) -> Result<Geometry, GeometryError> {
        if bytes.len() > MAX_GEOMETRY_BYTES {
            return Err(GeometryError::TooLarge);
        }
        let g: Geometry =
            serde_json::from_slice(bytes).map_err(|e| GeometryError::Malformed(e.to_string()))?;
        g.validate()?;
        Ok(g)
    }

    /// Check format, limits, finiteness and references.
    pub fn validate(&self) -> Result<(), GeometryError> {
        let bad = |m: &str| Err(GeometryError::Invalid(m.into()));
        if self.format != GEOMETRY_FORMAT {
            return bad("unknown format");
        }
        let id = &self.identity;
        if !slug_ok(&id.track) || !slug_ok(&id.layout) {
            return bad("track and layout must be slugs (a-z, 0-9, -)");
        }
        if id
            .simulator
            .as_deref()
            .is_some_and(|s| !text_ok(s) || s.is_empty())
            || !text_ok(&id.display_name)
            || id.aliases.len() > 16
            || id.aliases.iter().any(|a| !text_ok(a))
        {
            return bad("identity text");
        }
        let cs = &self.coordinate_system;
        if cs.unit != "m"
            || cs.id.is_empty()
            || !text_ok(&cs.id)
            || !text_ok(&cs.axes)
            || !text_ok(&cs.heading)
        {
            return bad("coordinate system (unit must be m)");
        }
        if !text_ok(&self.provenance.source) || self.provenance.notes.len() > 2000 {
            return bad("provenance text");
        }
        if self.provenance.kind == ProvenanceKind::Partial
            && self.completeness != Completeness::Partial
        {
            return bad("partial provenance needs partial completeness");
        }
        if self.sections.is_empty() || self.sections.len() > MAX_SECTIONS {
            return bad("1..=16 sections");
        }
        let mut total = 0usize;
        let mut ids = std::collections::HashSet::new();
        for s in &self.sections {
            if !slug_ok(&s.id) || !ids.insert(s.id.as_str()) {
                return bad("section ids must be unique slugs");
            }
            if s.points.len() < 2 || s.points.len() > MAX_POINTS_PER_SECTION {
                return bad("2..=20000 points per section");
            }
            if s.closed && s.points.len() < 3 {
                return bad("a closed section needs >= 3 points");
            }
            total += s.points.len();
            if s.points
                .iter()
                .any(|p| !finite_in_range(p[0]) || !finite_in_range(p[1]))
            {
                return bad("non-finite or out-of-range point");
            }
            if let Some(p3) = &s.points3d
                && (p3.len() != s.points.len()
                    || p3.iter().any(|p| p.iter().any(|v| !finite_in_range(*v))))
            {
                return bad("3-D points must match the 2-D points and be finite");
            }
        }
        if total > MAX_POINTS_TOTAL {
            return bad("more than 60000 points");
        }
        if self.markers.len() > MAX_MARKERS {
            return bad("more than 64 markers");
        }
        for m in &self.markers {
            if !text_ok(&m.label) || !m.a.iter().chain(&m.b).all(|v| finite_in_range(*v)) {
                return bad("marker");
            }
        }
        Ok(())
    }

    /// Canonical encoding (field order fixed by the struct; no whitespace).
    pub fn canonical_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Content identity: hex SHA-256 of the canonical encoding.
    pub fn content_id(&self) -> String {
        let h: [u8; 32] = Sha256::digest(self.canonical_json()).into();
        h.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Computed bounds over all sections.
    pub fn bounds(&self) -> Bounds {
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for p in self.sections.iter().flat_map(|s| &s.points) {
            for k in 0..2 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        Bounds { min, max }
    }

    /// Total number of points.
    pub fn point_count(&self) -> usize {
        self.sections.iter().map(|s| s.points.len()).sum()
    }
}

/// Arc-length parametrized polyline of one section (synthetic opponents,
/// future progress mappings).
#[derive(Clone, Debug)]
pub struct Polyline {
    pts: Vec<[f64; 2]>,
    cum: Vec<f64>,
    closed: bool,
}

impl Polyline {
    pub fn new(s: &Section) -> Polyline {
        let mut pts: Vec<[f64; 2]> = s
            .points
            .iter()
            .map(|p| [f64::from(p[0]), f64::from(p[1])])
            .collect();
        if s.closed
            && let Some(&f) = pts.first()
        {
            pts.push(f);
        }
        let mut cum = Vec::with_capacity(pts.len());
        let mut acc = 0.0;
        for (i, p) in pts.iter().enumerate() {
            if i > 0 {
                let q = pts[i - 1];
                acc += ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
            }
            cum.push(acc);
        }
        Polyline {
            pts,
            cum,
            closed: s.closed,
        }
    }

    pub fn length(&self) -> f64 {
        *self.cum.last().unwrap_or(&0.0)
    }

    /// Point and heading (rad, counter-clockwise from +x) at arc length
    /// `s`. Closed sections wrap; open sections clamp (never joined).
    pub fn at(&self, s: f64) -> ([f64; 2], f64) {
        let len = self.length();
        let s = if self.closed && len > 0.0 {
            s.rem_euclid(len)
        } else {
            s.clamp(0.0, len)
        };
        let i = self
            .cum
            .partition_point(|&c| c <= s)
            .clamp(1, self.pts.len().max(2) - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i]);
        let seg = self.cum[i] - self.cum[i - 1];
        let f = if seg > 0.0 {
            (s - self.cum[i - 1]) / seg
        } else {
            0.0
        };
        let p = [a[0] + f * (b[0] - a[0]), a[1] + f * (b[1] - a[1])];
        (p, (b[1] - a[1]).atan2(b[0] - a[0]))
    }
}
