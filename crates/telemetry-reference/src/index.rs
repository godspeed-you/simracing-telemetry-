//! Recording relations (`overlap-1`): indexing one session against the
//! store, and families with owner overrides (ADR-0005 §2).

use crate::{Library, Result, ServiceError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use telemetry_analysis::OVERLAP_VERSION;
use telemetry_analysis::relations::{
    MIN_RUN, RelationKind, best_overlap, block_hashes, families, key_bits, raw_prefix_eq,
    rolling_hashes,
};
use telemetry_analysis::roles::{Role, resolve};
use telemetry_core::sample::ChannelData;
use telemetry_core::session::{SessionId, SessionMeta};
use telemetry_storage::Store;
use telemetry_storage::v2::{Fingerprint, RelationRow};

/// Candidate sessions verified per import (beyond: not evaluated).
pub const MAX_CANDIDATES: usize = 64;
/// Bound on index rows read per import.
pub const MAX_CANDIDATE_ROWS: usize = 200_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexReport {
    pub session: String,
    pub status: String,
    pub reason: Option<String>,
    pub blocks: usize,
    pub candidates: usize,
    pub capped: bool,
    pub relations: Vec<RelationRow>,
}

fn channel_set_hash(meta: &SessionMeta) -> String {
    let mut h = Sha256::new();
    let mut ids: Vec<_> = meta
        .channels
        .iter()
        .map(|c| format!("{}:{:?}:{}", c.id, c.scalar_type, c.sample_count))
        .collect();
    ids.sort();
    for i in ids {
        h.update(i.as_bytes());
        h.update([0]);
    }
    telemetry_core::hash::to_hex(&h.finalize())
}

fn speed_channel(store: &Store, id: &str) -> Result<(SessionMeta, Option<ChannelData>)> {
    let sid = SessionId(id.to_string());
    let meta = store.meta(&sid)?;
    let roles = resolve(&meta);
    let Some(i) = roles.index(Role::Speed) else {
        return Ok((meta, None));
    };
    let (meta, mut ch) = store.load_channels(&sid, &[i])?;
    Ok((meta, ch.pop()))
}

fn values(ch: &ChannelData) -> Vec<f64> {
    (0..ch.len())
        .map(|i| ch.value(i).map_or(f64::NAN, |(v, _)| v))
        .collect()
}

/// Verify every channel of two sessions with the same channel set:
/// `a` equals (or is a prefix of) `b`, sample for sample.
fn all_channels_prefix(store: &Store, a: &str, b: &str) -> Result<bool> {
    let sa = store.load(&SessionId(a.into()))?;
    let sb = store.load(&SessionId(b.into()))?;
    if sa.channels.len() != sb.channels.len() {
        return Ok(false);
    }
    Ok(sa
        .channels
        .iter()
        .zip(&sb.channels)
        .all(|(x, y)| x.descriptor.id == y.descriptor.id && raw_prefix_eq(&x.raw, &y.raw)))
}

/// Index one session and evaluate its relations to every indexed session
/// (needs a writable handle).
pub fn index_session(lib: &mut Library, id: &str) -> Result<IndexReport> {
    if !lib.writable() {
        return Err(ServiceError::Refused(
            "indexing needs a writable store".into(),
        ));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (meta, speed) = speed_channel(&lib.store, id)?;
    let csh = channel_set_hash(&meta);
    let Some(speed) = speed.filter(|c| !c.is_empty()) else {
        let fp = Fingerprint {
            session_id: id.into(),
            rule: OVERLAP_VERSION.into(),
            status: "not-evaluated".into(),
            reason: Some("no SPEED channel with samples".into()),
            channel_set_hash: Some(csh),
            speed_samples: 0,
            indexed_at_unix: now,
        };
        lib.store.put_index(&fp, &[], &[])?;
        return Ok(IndexReport {
            session: id.into(),
            status: fp.status,
            reason: fp.reason,
            blocks: 0,
            candidates: 0,
            capped: false,
            relations: Vec::new(),
        });
    };
    let bits = key_bits(&speed.raw);
    let vals = values(&speed);
    let blocks = block_hashes(&bits, &vals);
    let roll = rolling_hashes(&bits);
    let mut uniq: Vec<u64> = roll
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    uniq.sort_unstable();
    let hits = lib.store.block_candidates(&uniq, MAX_CANDIDATE_ROWS)?;
    let mut cands: BTreeSet<String> = hits.into_iter().map(|h| h.0).filter(|s| s != id).collect();
    let fps: BTreeMap<String, Fingerprint> = lib
        .store
        .fingerprints()?
        .into_iter()
        .map(|f| (f.session_id.clone(), f))
        .collect();
    // identical data or prefixes need not share a dynamic block at the
    // same offset if the shorter one is tiny; same channel set + same first
    // samples is checked for every indexed session with that channel set
    for (s, f) in &fps {
        if s != id && f.channel_set_hash.as_deref() == Some(csh.as_str()) {
            cands.insert(s.clone());
        }
    }
    let capped = cands.len() > MAX_CANDIDATES;
    let mut rows = Vec::new();
    for (k, other) in cands.iter().enumerate() {
        let (a, b) = if id < other.as_str() {
            (id.to_string(), other.clone())
        } else {
            (other.clone(), id.to_string())
        };
        if k >= MAX_CANDIDATES {
            rows.push(RelationRow {
                a,
                b,
                kind: RelationKind::NotEvaluated.as_str().into(),
                run_samples: 0,
                a_start: 0,
                b_start: 0,
                rule: OVERLAP_VERSION.into(),
                evidence: format!("candidate cap {MAX_CANDIDATES} reached"),
                evaluated_at_unix: now,
            });
            continue;
        }
        let (_, oc) = speed_channel(&lib.store, other)?;
        let Some(oc) = oc else { continue };
        let ob = key_bits(&oc.raw);
        let oblocks = lib.store.block_hashes(other)?;
        let (sa, sb, n) = best_overlap(&bits, &roll, &ob, &oblocks);
        // prefix / identical candidates (offset 0 in both, shorter covered)
        let short = bits.len().min(ob.len());
        let starts_equal = short > 0 && bits[..short] == ob[..short];
        let (kind, run, (st_new, st_other), evidence) = if starts_equal {
            let (pa, pb) = if bits.len() <= ob.len() {
                (id, other.as_str())
            } else {
                (other.as_str(), id)
            };
            let same_set =
                fps.get(other).and_then(|f| f.channel_set_hash.as_deref()) == Some(csh.as_str());
            if bits.len() == ob.len() && same_set && all_channels_prefix(&lib.store, pa, pb)? {
                (
                    RelationKind::IdenticalData,
                    short,
                    (0, 0),
                    "every channel identical sample for sample".to_string(),
                )
            } else if bits.len() != ob.len() && all_channels_prefix(&lib.store, pa, pb)? {
                (
                    RelationKind::Prefix,
                    short,
                    (0, 0),
                    format!("{pa} is a prefix of {pb} on every channel"),
                )
            } else if short >= MIN_RUN {
                (
                    RelationKind::PartialOverlap,
                    short,
                    (0, 0),
                    "SPEED identical from the start; other channels differ".to_string(),
                )
            } else {
                (
                    RelationKind::Distinct,
                    short,
                    (0, 0),
                    "shared start shorter than 600 samples".to_string(),
                )
            }
        } else if n >= MIN_RUN {
            (
                RelationKind::PartialOverlap,
                n,
                (sa, sb),
                format!("verified SPEED run of {n} samples"),
            )
        } else {
            (
                RelationKind::Distinct,
                n,
                (sa, sb),
                format!("longest verified SPEED run {n} samples (< {MIN_RUN})"),
            )
        };
        let (a_start, b_start) = if a == id {
            (st_new, st_other)
        } else {
            (st_other, st_new)
        };
        rows.push(RelationRow {
            a,
            b,
            kind: kind.as_str().into(),
            run_samples: run as u64,
            a_start: a_start as u64,
            b_start: b_start as u64,
            rule: OVERLAP_VERSION.into(),
            evidence,
            evaluated_at_unix: now,
        });
    }
    let fp = Fingerprint {
        session_id: id.into(),
        rule: OVERLAP_VERSION.into(),
        status: "indexed".into(),
        reason: capped.then(|| format!("candidate cap {MAX_CANDIDATES} reached")),
        channel_set_hash: Some(csh),
        speed_samples: bits.len() as u64,
        indexed_at_unix: now,
    };
    lib.store.put_index(&fp, &blocks, &rows)?;
    Ok(IndexReport {
        session: id.into(),
        status: fp.status,
        reason: fp.reason,
        blocks: blocks.len(),
        candidates: cands.len(),
        capped,
        relations: rows,
    })
}

/// Relation of a pair as seen on read (`distinct` only when both were
/// evaluated by the current rule).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRelation {
    pub a: String,
    pub b: String,
    pub kind: RelationKind,
    pub run_samples: u64,
    pub evidence: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Family {
    pub members: Vec<String>,
    pub representative: String,
    /// `proven`: every member is identical to or a prefix of the
    /// representative; `incomplete` otherwise.
    pub coverage: String,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Families {
    pub rule: String,
    pub families: Vec<Family>,
    /// Sessions not indexed (relations not evaluated).
    pub not_evaluated: Vec<String>,
    pub relations: Vec<RelationRow>,
}

impl Families {
    pub fn family_of(&self, s: &str) -> Option<&Family> {
        self.families
            .iter()
            .find(|f| f.members.iter().any(|m| m == s))
    }

    pub fn is_representative(&self, s: &str) -> bool {
        self.family_of(s).is_some_and(|f| f.representative == s)
    }
}

/// Families of all sessions: union-find over linking relations, with
/// active owner overrides (merge adds a link, split removes the direct
/// links between two sessions, representative chooses the member used for
/// statistics). Overrides never change relation evidence.
pub fn families_of(store: &Store) -> Result<Families> {
    let ids: Vec<String> = store.list()?.into_iter().map(|s| s.id).collect();
    if store.layout_version() < 2 {
        return Ok(Families {
            rule: OVERLAP_VERSION.into(),
            families: ids
                .iter()
                .map(|i| Family {
                    members: vec![i.clone()],
                    representative: i.clone(),
                    coverage: "proven".into(),
                    notes: vec!["store_not_migrated: relations not evaluated".into()],
                })
                .collect(),
            not_evaluated: ids,
            relations: Vec::new(),
        });
    }
    let fps: BTreeMap<String, Fingerprint> = store
        .fingerprints()?
        .into_iter()
        .map(|f| (f.session_id.clone(), f))
        .collect();
    let rels = store.relations()?;
    let ovs: Vec<_> = store
        .overrides()?
        .into_iter()
        .filter(|o| o.active)
        .collect();
    let split: HashSet<(String, String)> = ovs
        .iter()
        .filter(|o| o.op == "split")
        .filter_map(|o| o.b.as_ref().map(|b| ordered(&o.a, b)))
        .collect();
    let mut links: Vec<(String, String)> = rels
        .iter()
        .filter(|r| RelationKind::parse(&r.kind).is_some_and(|k| k.links()))
        .filter(|r| !split.contains(&ordered(&r.a, &r.b)))
        .map(|r| (r.a.clone(), r.b.clone()))
        .collect();
    for o in ovs.iter().filter(|o| o.op == "merge") {
        if let Some(b) = &o.b {
            links.push((o.a.clone(), b.clone()));
        }
    }
    let reps: HashSet<&str> = ovs
        .iter()
        .filter(|o| o.op == "representative")
        .map(|o| o.a.as_str())
        .collect();
    let mut out = Vec::new();
    for members in families(&ids, &links) {
        let mut notes = Vec::new();
        let chosen: Vec<&String> = members
            .iter()
            .filter(|m| reps.contains(m.as_str()))
            .collect();
        let representative = if let Some(c) = chosen.last() {
            if chosen.len() > 1 {
                notes.push("several representative overrides; the newest member id wins".into());
            }
            (*c).clone()
        } else {
            members
                .iter()
                .max_by_key(|m| {
                    (
                        fps.get(*m).map_or(0, |f| f.speed_samples),
                        std::cmp::Reverse((*m).clone()),
                    )
                })
                .cloned()
                .unwrap_or_default()
        };
        let proven = members.iter().filter(|m| **m != representative).all(|m| {
            rels.iter().any(|r| {
                let k = RelationKind::parse(&r.kind);
                (k == Some(RelationKind::IdenticalData)
                    && ordered(&r.a, &r.b) == ordered(m, &representative))
                    || (k == Some(RelationKind::Prefix)
                        && ordered(&r.a, &r.b) == ordered(m, &representative)
                        && r.evidence.starts_with(&format!("{m} is a prefix")))
            })
        });
        if split
            .iter()
            .any(|(a, b)| members.contains(a) && members.contains(b))
        {
            notes.push("a split override is ineffective: the sessions stay connected through other relations".into());
        }
        out.push(Family {
            members,
            representative,
            coverage: if proven { "proven" } else { "incomplete" }.into(),
            notes,
        });
    }
    let not_evaluated = ids
        .iter()
        .filter(|i| {
            fps.get(*i)
                .is_none_or(|f| f.status != "indexed" || f.rule != OVERLAP_VERSION)
        })
        .cloned()
        .collect();
    Ok(Families {
        rule: OVERLAP_VERSION.into(),
        families: out,
        not_evaluated,
        relations: rels,
    })
}

fn ordered(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.into(), b.into())
    } else {
        (b.into(), a.into())
    }
}

/// Relation of two sessions as reported to users.
pub fn pair(store: &Store, a: &str, b: &str) -> Result<PairRelation> {
    let (x, y) = ordered(a, b);
    let fps: BTreeMap<String, Fingerprint> = store
        .fingerprints()?
        .into_iter()
        .map(|f| (f.session_id.clone(), f))
        .collect();
    if let Some(r) = store
        .relations()?
        .into_iter()
        .find(|r| r.a == x && r.b == y)
    {
        return Ok(PairRelation {
            kind: RelationKind::parse(&r.kind).unwrap_or(RelationKind::NotEvaluated),
            a: r.a,
            b: r.b,
            run_samples: r.run_samples,
            evidence: r.evidence,
        });
    }
    let both = [&x, &y].iter().all(|s| {
        fps.get(*s)
            .is_some_and(|f| f.status == "indexed" && f.rule == OVERLAP_VERSION)
    });
    Ok(PairRelation {
        a: x,
        b: y,
        kind: if both {
            RelationKind::Distinct
        } else {
            RelationKind::NotEvaluated
        },
        run_samples: 0,
        evidence: if both {
            "no verified overlap found by the index".into()
        } else {
            "not indexed (run `simtel analyze`)".into()
        },
    })
}
