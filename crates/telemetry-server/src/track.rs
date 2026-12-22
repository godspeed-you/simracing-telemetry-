//! Track map support of the server (ADR-0010, CR-018): local geometry
//! files, the session's position source, `track_state` messages and
//! position frames (protocol v2 extension `track-1`).
//!
//! * Geometry lives in `<store>/tracks/<content id>.json` (validated,
//!   bounded, written by `simtel track import` or `synth-ld --geometry-out`
//!   followed by an import). Nothing is downloaded or bundled.
//! * Positions come only from an explicit channel mapping
//!   (`telemetry_track::source`); the synthetic field generator is attached
//!   only to synthetic sessions with synthetic geometry. Real MoTeC
//!   recordings have no position source: the state is `unavailable`.
//! * Frames are computed from the replay position with the newest sample
//!   at or before it (no future data).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use telemetry_core::session::Session;
use telemetry_track::geometry::{Geometry, ProvenanceKind};
use telemetry_track::position::{PosQuality, PositionFrame, geometry_tag};
use telemetry_track::source::{
    ChannelPositionSource, Continuity, NO_POSITION_SOURCE, SyntheticField,
};

/// Geometry files read per store (bounded).
pub const MAX_GEOMETRY_FILES: usize = 64;
/// Position rates: index 0 = 20 Hz, 1 = 10 Hz.
pub const POS_RATES_HZ: [u16; 2] = [20, 10];

pub fn tracks_dir(root: &Path) -> PathBuf {
    root.join("tracks")
}

/// A validated geometry and its canonical encoding.
#[derive(Debug)]
pub struct GeometryEntry {
    pub id: String,
    pub tag: u32,
    pub json: Arc<[u8]>,
    pub geometry: Geometry,
}

impl GeometryEntry {
    pub fn new(g: Geometry) -> GeometryEntry {
        let id = g.content_id();
        GeometryEntry {
            tag: geometry_tag(&id),
            json: Arc::from(g.canonical_json()),
            id,
            geometry: g,
        }
    }

    /// Everything but the points (sent in `track_state`).
    pub fn descriptor(&self) -> Value {
        let g = &self.geometry;
        json!({
            "id": self.id,
            "version": g.version,
            "identity": g.identity,
            "coordinate_system": g.coordinate_system,
            "provenance": g.provenance,
            "completeness": g.completeness,
            "bounds": g.bounds(),
            "sections": g.sections.iter().map(|s| json!({"id": s.id, "kind": s.kind, "closed": s.closed, "points": s.points.len()})).collect::<Vec<_>>(),
            "markers": g.markers.len(),
            "bytes": self.json.len(),
        })
    }
}

fn hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Validate and store a geometry; returns its content id.
pub fn import_geometry(root: &Path, bytes: &[u8]) -> Result<String, String> {
    let g = Geometry::from_json(bytes).map_err(|e| e.to_string())?;
    let e = GeometryEntry::new(g);
    let dir = tracks_dir(root);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("cannot create the tracks directory: {e}"))?;
    let path = dir.join(format!("{}.json", e.id));
    if !path.exists() {
        let tmp = dir.join(format!(".{}.{}.tmp", e.id, std::process::id()));
        std::fs::write(&tmp, &*e.json).map_err(|e| format!("cannot write the geometry: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("cannot store the geometry: {e}"))?;
    }
    Ok(e.id)
}

/// Read one stored geometry by content id (validated again).
pub fn read_geometry(root: &Path, id: &str) -> Option<GeometryEntry> {
    if !hex64(id) {
        return None;
    }
    let b = std::fs::read(tracks_dir(root).join(format!("{id}.json"))).ok()?;
    let g = Geometry::from_json(&b).ok()?;
    let e = GeometryEntry::new(g);
    (e.id == id).then_some(e)
}

/// All stored geometries (at most `MAX_GEOMETRY_FILES`; invalid files are
/// skipped).
pub fn load_geometries(root: &Path) -> Vec<GeometryEntry> {
    let Ok(rd) = std::fs::read_dir(tracks_dir(root)) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter_map(|n| n.strip_suffix(".json").map(str::to_string))
        .filter(|n| hex64(n))
        .collect();
    ids.sort();
    ids.truncate(MAX_GEOMETRY_FILES);
    ids.iter()
        .filter_map(|id| read_geometry(root, id))
        .collect()
}

/// Layout keys of a session: slugs of its asserted layout and venue.
fn session_keys(s: &Session) -> Vec<String> {
    let id = &s.meta.identity;
    [id.layout.as_ref(), id.venue.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|a| telemetry_storage::v2::layout_slug(&a.value))
        .collect()
}

/// Prepared map inputs of the loaded session.
#[derive(Debug)]
pub struct TrackPrepared {
    pub session_id: Option<String>,
    pub status: &'static str,
    pub reason: Option<String>,
    pub geometry: Option<Arc<GeometryEntry>>,
    pub source: Option<ChannelPositionSource>,
    pub field: Option<SyntheticField>,
    pub opponents: usize,
}

impl TrackPrepared {
    pub fn inactive() -> TrackPrepared {
        TrackPrepared {
            session_id: None,
            status: "inactive",
            reason: Some("no session loaded".into()),
            geometry: None,
            source: None,
            field: None,
            opponents: 0,
        }
    }

    /// The live native source: positions are not validated (SPEC-005B).
    pub fn live_unavailable(session_id: &str) -> TrackPrepared {
        TrackPrepared {
            session_id: Some(session_id.to_string()),
            status: "unavailable",
            reason: Some(
                "native positions are not validated yet; the live map is not available in this version"
                    .into(),
            ),
            geometry: None,
            source: None,
            field: None,
            opponents: 0,
        }
    }

    pub fn available(&self) -> bool {
        self.status == "available"
    }

    /// The `track_state` message.
    pub fn state_text(&self, epoch: u32, rate_hz: u16) -> crate::protocol::Text {
        let source = self.source.as_ref().map(|s| {
            json!({
                "kind": s.map.name,
                "coordinate_system": s.map.coordinate_system,
                "quality": s.map.quality,
                "heading": s.map.heading.is_some(),
                "opponents": self.opponents,
                "own_vehicle": 0,
            })
        });
        let v = json!({
            "type": "track_state",
            "epoch": epoch,
            "session_id": self.session_id,
            "status": self.status,
            "reason": self.reason,
            "geometry": self.geometry.as_ref().map(|g| g.descriptor()),
            "source": source,
            "rate_hz": rate_hz,
            "stale_after_ms": telemetry_track::source::STALE_NS / 1_000_000,
        });
        Arc::from(v.to_string().as_str())
    }

    /// Position frame at replay time `t_ns` (own vehicle first).
    pub fn frame(
        &self,
        epoch: u32,
        t_ns: i64,
        seq: u64,
        cont: &mut Continuity,
        reset: bool,
    ) -> Option<PositionFrame> {
        let g = self.geometry.as_ref()?;
        let src = self.source.as_ref()?;
        if reset {
            cont.reset();
        }
        let mut vs = vec![src.sample(t_ns)];
        if let Some(f) = &self.field {
            vs.extend(f.sample(t_ns));
        }
        for v in &mut vs {
            if v.quality == PosQuality::Unavailable {
                v.xy = None;
            }
            v.discontinuity = cont.is_discontinuous(v.id, t_ns, v.xy);
        }
        Some(PositionFrame {
            epoch,
            geometry_tag: g.tag,
            seq,
            t_ns,
            reset,
            own: Some(0),
            vehicles: vs,
        })
    }
}

/// Prepare the map for `session` (blocking: reads the tracks directory).
/// `field`: total synthetic vehicles (`--synthetic-field`; 0 or 1 = none).
pub fn prepare(root: &Path, session: Option<&Arc<Session>>, field: usize) -> TrackPrepared {
    let Some(s) = session else {
        return TrackPrepared::inactive();
    };
    let sid = Some(s.meta.id.as_str().to_string());
    let unavailable = |reason: &str| TrackPrepared {
        session_id: sid.clone(),
        status: "unavailable",
        reason: Some(reason.into()),
        geometry: None,
        source: None,
        field: None,
        opponents: 0,
    };
    let Some(src) = ChannelPositionSource::find(s) else {
        return unavailable(NO_POSITION_SOURCE);
    };
    let keys = session_keys(s);
    let cs = src.map.coordinate_system;
    let best = load_geometries(root)
        .into_iter()
        .filter(|e| e.geometry.coordinate_system.id == cs)
        .filter(|e| {
            let id = &e.geometry.identity;
            keys.iter().any(|k| {
                *k == id.layout
                    || id
                        .aliases
                        .iter()
                        .any(|a| telemetry_storage::v2::layout_slug(a).as_deref() == Some(k))
            })
        })
        // synthetic positions only on synthetic geometry
        .filter(|e| {
            src.map.quality != PosQuality::Synthetic
                || e.geometry.provenance.kind == ProvenanceKind::Synthetic
        })
        .max_by_key(|e| e.geometry.version);
    let Some(g) = best else {
        return unavailable(
            "No compatible track geometry is stored for this layout and coordinate system.",
        );
    };
    let field = if field > 1 && s.meta.source.synthetic {
        SyntheticField::new(&g.geometry, field)
    } else {
        None
    };
    TrackPrepared {
        session_id: sid,
        status: "available",
        reason: None,
        opponents: field.as_ref().map_or(0, |_| field_count(field.as_ref())),
        geometry: Some(Arc::new(g)),
        source: Some(src),
        field,
    }
}

fn field_count(f: Option<&SyntheticField>) -> usize {
    f.map_or(0, |f| f.sample(0).len())
}
