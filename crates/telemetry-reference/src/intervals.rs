//! Interval facts (cached), layout identity and classification on read
//! (ADR-0005 §3-§4).

use crate::data::{SessionData, car, simulator};
use crate::index::{Families, families_of};
use crate::{Library, Result, ServiceError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use telemetry_analysis::intervals::{
    BoundarySource, FactInputs, Interval, IntervalClass, LayoutStats, SessionFacts, classify,
    facts, intervals, layout_stats,
};
use telemetry_analysis::roles::Role;
use telemetry_analysis::{LAPS_VERSION, ODOMETER_VERSION};
use telemetry_storage::Store;
use telemetry_storage::v2::{LayoutEvidence, cache_key};

/// Roles the interval facts read.
pub const FACT_ROLES: [Role; 5] = [
    Role::Speed,
    Role::YawRate,
    Role::Fuel,
    Role::Rpm,
    Role::Gear,
];

/// Timing domain of LDX beacon markers and limiter-speed edge crossings of
/// the same layout (inferred to be the same line, LAP-BOUNDARIES.md §4).
pub const TIMING_DOMAIN: &str = "ldx-beacon-line";

/// Effective layout identity of a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutIdentity {
    /// `assigned` (owner), `agreed` (import evidence), `conflict`, `unknown`.
    pub status: String,
    pub layout: Option<String>,
    pub evidence: Vec<LayoutEvidence>,
    pub reason: Option<String>,
}

impl LayoutIdentity {
    pub fn resolved(&self) -> Option<&str> {
        matches!(self.status.as_str(), "assigned" | "agreed")
            .then_some(self.layout.as_deref())
            .flatten()
    }
}

/// Resolve from active evidence: an owner assignment wins; otherwise all
/// import evidence must agree; disagreement or no evidence fails closed.
pub fn resolve_layout(evidence: Vec<LayoutEvidence>) -> LayoutIdentity {
    let active: Vec<&LayoutEvidence> = evidence.iter().filter(|e| e.active).collect();
    if let Some(o) = active.iter().rev().find(|e| e.source == "owner") {
        let layout = Some(o.layout.clone());
        return LayoutIdentity {
            status: "assigned".into(),
            layout,
            evidence,
            reason: None,
        };
    }
    let mut slugs: Vec<&str> = active.iter().map(|e| e.layout.as_str()).collect();
    slugs.sort_unstable();
    slugs.dedup();
    match slugs.as_slice() {
        [] => LayoutIdentity {
            status: "unknown".into(),
            layout: None,
            evidence,
            reason: Some(
                "no layout evidence (import with --layout or --layout-from-folder, or assign)"
                    .into(),
            ),
        },
        [one] => {
            let layout = Some((*one).to_string());
            LayoutIdentity {
                status: "agreed".into(),
                layout,
                evidence,
                reason: None,
            }
        }
        many => {
            let reason = Some(format!(
                "import evidence disagrees ({}); assign the layout",
                many.join(", ")
            ));
            LayoutIdentity {
                status: "conflict".into(),
                layout: None,
                evidence,
                reason,
            }
        }
    }
}

pub fn layout_identity(store: &Store, session: &str) -> Result<LayoutIdentity> {
    if store.layout_version() < 2 {
        return Ok(LayoutIdentity {
            status: "unknown".into(),
            layout: None,
            evidence: Vec::new(),
            reason: Some("store_not_migrated".into()),
        });
    }
    Ok(resolve_layout(store.layout_evidence(session)?))
}

fn facts_key(session: &str) -> String {
    cache_key(&["facts", LAPS_VERSION, ODOMETER_VERSION, session])
}

fn compute_facts(store: &Store, session: &str) -> Result<SessionFacts> {
    let d = SessionData::load(store, session, &FACT_ROLES, true)?;
    let Some(speed) = d.get(Role::Speed) else {
        let mut f = SessionFacts {
            version: LAPS_VERSION.into(),
            duration_ns: d.meta.duration_ns,
            ..SessionFacts::default()
        };
        f.missing
            .push("speed: channel missing or unit not accepted".into());
        return Ok(f);
    };
    let mut f = facts(&FactInputs {
        speed,
        yaw: d.get(Role::YawRate),
        fuel: d.get(Role::Fuel),
        rpm: d.get(Role::Rpm),
        gear: d.get(Role::Gear),
        lap_beacon: d.lap_beacon.as_ref(),
        duration_ns: d.meta.duration_ns,
        markers: &d.markers,
    });
    for (r, why) in &d.roles.missing {
        f.missing.push(format!("{}: {why}", r.key()));
    }
    Ok(f)
}

/// Interval facts of a session (cached by session and rule version).
pub fn session_facts(lib: &mut Library, session: &str) -> Result<SessionFacts> {
    let key = facts_key(session);
    lib.cached(&key, "facts", LAPS_VERSION, |st| compute_facts(st, session))
}

/// One session's classified intervals with the identity they used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionIntervals {
    pub session: String,
    pub car: Option<String>,
    pub simulator: Option<String>,
    pub layout: LayoutIdentity,
    /// Family representative used for layout statistics (`None`: this
    /// session is the representative or relations were not evaluated).
    pub duplicate_of: Option<String>,
    pub family_coverage: Option<String>,
    pub stats: LayoutStats,
    pub timing_domain: String,
    pub intervals: Vec<Interval>,
    pub missing: Vec<String>,
    pub lap_beacon: String,
    pub rules: Vec<(String, String)>,
}

/// Classify the intervals of the given sessions (all sessions when
/// `only` is empty). Layout statistics come from the family
/// representatives of each resolved layout.
pub fn classify_sessions(lib: &mut Library, only: &[String]) -> Result<Vec<SessionIntervals>> {
    let all: Vec<String> = lib.store.list()?.into_iter().map(|s| s.id).collect();
    let fam: Families = families_of(&lib.store)?;
    let mut ident: BTreeMap<String, LayoutIdentity> = BTreeMap::new();
    for s in &all {
        ident.insert(s.clone(), layout_identity(&lib.store, s)?);
    }
    let wanted: Vec<&String> = if only.is_empty() {
        all.iter().collect()
    } else {
        all.iter().filter(|s| only.contains(s)).collect()
    };
    if !only.is_empty() {
        for o in only {
            if !all.contains(o) {
                return Err(ServiceError::NotFound(o.clone()));
            }
        }
    }
    // layouts needed and their representatives
    let mut by_layout: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for s in &all {
        if let Some(l) = ident[s].resolved()
            && fam.is_representative(s)
        {
            by_layout.entry(l.to_string()).or_default().push(s.clone());
        }
    }
    let mut facts_cache: BTreeMap<String, SessionFacts> = BTreeMap::new();
    let mut stats: BTreeMap<String, LayoutStats> = BTreeMap::new();
    for s in &wanted {
        if let Some(l) = ident[*s].resolved()
            && !stats.contains_key(l)
        {
            let reps = by_layout.get(l).cloned().unwrap_or_default();
            for r in &reps {
                if !facts_cache.contains_key(r) {
                    let f = session_facts(lib, r)?;
                    facts_cache.insert(r.clone(), f);
                }
            }
            let refs: Vec<&SessionFacts> = reps.iter().map(|r| &facts_cache[r]).collect();
            stats.insert(l.to_string(), layout_stats(&refs));
        }
    }
    let mut out = Vec::new();
    for s in wanted {
        let f = match facts_cache.get(s) {
            Some(f) => f.clone(),
            None => session_facts(lib, s)?,
        };
        let li = ident[s].clone();
        let st = li
            .resolved()
            .and_then(|l| stats.get(l))
            .copied()
            .unwrap_or_default();
        let mut ivs = intervals(&f, st.limiter_mps);
        classify(&mut ivs, &st);
        if li.resolved().is_none() {
            // without a layout no layout statistics exist: never consistent
            for iv in &mut ivs {
                if iv.class == IntervalClass::Consistent {
                    iv.class = IntervalClass::Inconsistent;
                }
                iv.reasons.push(format!(
                    "layout {}: {}",
                    li.status,
                    li.reason.clone().unwrap_or_default()
                ));
            }
        }
        let meta = lib
            .store
            .meta(&telemetry_core::session::SessionId(s.clone()))?;
        let family = fam.family_of(s);
        out.push(SessionIntervals {
            session: s.clone(),
            car: car(&meta),
            simulator: simulator(&meta),
            layout: li,
            duplicate_of: family
                .filter(|f| f.representative != *s)
                .map(|f| f.representative.clone()),
            family_coverage: family
                .filter(|f| f.members.len() > 1)
                .map(|f| f.coverage.clone()),
            stats: st,
            timing_domain: TIMING_DOMAIN.into(),
            intervals: ivs,
            missing: f.missing.clone(),
            lap_beacon: f.lap_beacon.clone(),
            rules: telemetry_analysis::rule_versions()
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        });
    }
    Ok(out)
}

/// Direction of an interval from its heading change (inferred).
pub fn direction(iv: &Interval) -> Option<&str> {
    iv.direction.as_deref()
}

/// Whether the boundary is in the comparable timing domain.
pub fn comparable_boundary(src: BoundarySource) -> bool {
    src.is_crossing()
}
