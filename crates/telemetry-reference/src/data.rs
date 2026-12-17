//! Loading the channels the analysis needs from a stored session.

use crate::ServiceError;
use std::collections::BTreeMap;
use telemetry_analysis::roles::{Role, RoleMap, resolve};
use telemetry_analysis::series::Series;
use telemetry_core::session::{SessionId, SessionMeta};
use telemetry_storage::Store;

/// `LAP_BEACON` is loaded only to report that it carries no timing.
pub const LAP_BEACON_ID: &str = "motec.LAP_BEACON";

/// Native series of the resolved roles of one session.
#[derive(Clone, Debug)]
pub struct SessionData {
    pub meta: SessionMeta,
    pub roles: RoleMap,
    pub series: BTreeMap<Role, Series>,
    pub lap_beacon: Option<Series>,
    /// LDX marker times with the inferred unit and its ns factor.
    pub markers: Vec<(i64, String, f64)>,
}

impl SessionData {
    /// Load the given roles (and `LAP_BEACON` if `beacon`) from the store,
    /// verifying their chunk checksums. Roles whose channel is missing or
    /// has an unaccepted unit stay absent; `roles.missing` says why.
    pub fn load(
        store: &Store,
        id: &str,
        want: &[Role],
        beacon: bool,
    ) -> Result<SessionData, ServiceError> {
        let sid = SessionId(id.to_string());
        let meta = store.meta(&sid)?;
        let roles = resolve(&meta);
        let mut idx: Vec<usize> = want.iter().filter_map(|r| roles.index(*r)).collect();
        let beacon_idx = beacon
            .then(|| {
                meta.channels
                    .iter()
                    .find(|c| c.id == LAP_BEACON_ID)
                    .map(|c| c.index as usize)
            })
            .flatten();
        idx.extend(beacon_idx);
        idx.sort_unstable();
        idx.dedup();
        let (meta, chans) = store.load_channels(&sid, &idx)?;
        let mut series = BTreeMap::new();
        let mut lap_beacon = None;
        for ch in &chans {
            let i = ch.descriptor.index as usize;
            if Some(i) == beacon_idx {
                lap_beacon = Series::from_channel(ch, false);
            }
            for r in want {
                if roles.index(*r) == Some(i)
                    && let Some(s) = Series::from_channel(ch, false)
                {
                    series.insert(*r, s);
                }
            }
        }
        let markers = markers(&meta);
        Ok(SessionData {
            meta,
            roles,
            series,
            lap_beacon,
            markers,
        })
    }

    pub fn get(&self, r: Role) -> Option<&Series> {
        self.series.get(&r)
    }
}

/// LDX marker boundaries reconstructed from the stored laps: every lap
/// start except the recording start. The unit is the one the importer
/// inferred (stated in the lap reasons); nothing is re-guessed.
pub fn markers(meta: &SessionMeta) -> Vec<(i64, String, f64)> {
    let mut out = Vec::new();
    for lap in meta
        .laps
        .iter()
        .filter(|l| l.boundary_source == "ldx.marker")
        .skip(1)
    {
        let unit = match &lap.certainty {
            telemetry_core::session::LapCertainty::Uncertain { reasons } => reasons
                .iter()
                .find_map(|r| r.strip_prefix("marker time unit inferred as "))
                .map(str::to_string),
            telemetry_core::session::LapCertainty::Verified { .. } => None,
        };
        let (unit, k) = match unit.as_deref() {
            Some("microseconds") => ("microseconds".to_string(), 1e3),
            Some("seconds") => ("seconds".to_string(), 1e9),
            Some(other) => (other.to_string(), 1.0),
            None => ("unknown".to_string(), 1.0),
        };
        out.push((lap.start_ns, unit, k));
    }
    out
}

/// Car identity used for compatibility: the LD vehicle field.
pub fn car(meta: &SessionMeta) -> Option<String> {
    meta.identity
        .car
        .as_ref()
        .filter(|a| a.origin.starts_with("ld."))
        .map(|a| a.value.clone())
        .filter(|v| !v.trim().is_empty())
}

/// Simulator, only when the user asserted it at import.
pub fn simulator(meta: &SessionMeta) -> Option<String> {
    meta.identity
        .simulator
        .as_ref()
        .filter(|a| a.origin == "user")
        .map(|a| a.value.clone())
}
