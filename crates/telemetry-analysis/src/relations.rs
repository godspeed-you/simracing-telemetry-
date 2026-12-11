//! Recording relations (`overlap-1`), pure parts.
//!
//! Port of `docs/research/SESSION-OVERLAP.md` with bounded indexing
//! (ADR-0005 §2): every recording stores hashes of its non-overlapping,
//! dynamic 60-sample SPEED blocks; a new recording computes a rolling hash
//! at every offset and looks those up. Hash equality is only a candidate:
//! every relation is verified sample by sample.

use serde::{Deserialize, Serialize};
use telemetry_core::sample::RawValues;

/// Samples per block (1 s at 60 Hz).
pub const BLOCK: usize = 60;
/// Minimum verified run for `partial-overlap` (10 s at 60 Hz).
pub const MIN_RUN: usize = 600;
/// Minimum SPEED range of a block to count as dynamic (m/s).
pub const DYNAMIC_RANGE: f64 = 0.5;
/// Hash base (odd 64-bit constant).
const BASE: u64 = 0x9E37_79B9_7F4A_7C15 | 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RelationKind {
    IdenticalFile,
    IdenticalData,
    Prefix,
    PartialOverlap,
    Distinct,
    NotEvaluated,
}

impl RelationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RelationKind::IdenticalFile => "identical-file",
            RelationKind::IdenticalData => "identical-data",
            RelationKind::Prefix => "prefix",
            RelationKind::PartialOverlap => "partial-overlap",
            RelationKind::Distinct => "distinct",
            RelationKind::NotEvaluated => "not-evaluated",
        }
    }

    pub fn parse(s: &str) -> Option<RelationKind> {
        [
            RelationKind::IdenticalFile,
            RelationKind::IdenticalData,
            RelationKind::Prefix,
            RelationKind::PartialOverlap,
            RelationKind::Distinct,
            RelationKind::NotEvaluated,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }

    /// Kinds that join two recordings into one family.
    pub fn links(self) -> bool {
        matches!(
            self,
            RelationKind::IdenticalFile
                | RelationKind::IdenticalData
                | RelationKind::Prefix
                | RelationKind::PartialOverlap
        )
    }
}

/// Raw f32 bit patterns of a SPEED channel (the research compared raw
/// bits). Non-f32 channels are widened deterministically.
pub fn key_bits(raw: &RawValues) -> Vec<u64> {
    match raw {
        RawValues::F32(v) => v.iter().map(|x| u64::from(x.to_bits())).collect(),
        RawValues::F64(v) => v.iter().map(|x| x.to_bits()).collect(),
        RawValues::I16(v) => v.iter().map(|x| *x as u16 as u64).collect(),
        RawValues::I32(v) => v.iter().map(|x| *x as u32 as u64).collect(),
        RawValues::F16(v) => v.iter().map(|x| u64::from(*x)).collect(),
    }
}

fn block_hash(bits: &[u64]) -> u64 {
    bits.iter().fold(0u64, |h, &b| {
        h.wrapping_mul(BASE).wrapping_add(b.wrapping_add(1))
    })
}

/// Hashes of the aligned, dynamic blocks: `(block index, hash)`.
pub fn block_hashes(bits: &[u64], values: &[f64]) -> Vec<(u32, u64)> {
    let mut out = Vec::new();
    for (k, (cb, cv)) in bits
        .chunks_exact(BLOCK)
        .zip(values.chunks_exact(BLOCK))
        .enumerate()
    {
        let (lo, hi) = cv
            .iter()
            .filter(|x| x.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| {
                (a.min(x), b.max(x))
            });
        if hi - lo >= DYNAMIC_RANGE {
            out.push((k as u32, block_hash(cb)));
        }
    }
    out
}

/// Rolling hash of every window of `BLOCK` samples (same function as
/// [`block_hashes`]); element `i` covers `bits[i..i + BLOCK]`.
pub fn rolling_hashes(bits: &[u64]) -> Vec<u64> {
    if bits.len() < BLOCK {
        return Vec::new();
    }
    let mut pow = 1u64;
    for _ in 0..BLOCK - 1 {
        pow = pow.wrapping_mul(BASE);
    }
    let mut h = block_hash(&bits[..BLOCK]);
    let mut out = Vec::with_capacity(bits.len() - BLOCK + 1);
    out.push(h);
    for i in BLOCK..bits.len() {
        let drop = bits[i - BLOCK].wrapping_add(1).wrapping_mul(pow);
        h = h
            .wrapping_sub(drop)
            .wrapping_mul(BASE)
            .wrapping_add(bits[i].wrapping_add(1));
        out.push(h);
    }
    out
}

/// Longest exact run through `(ia, ib)`: `(start_a, start_b, len)`.
pub fn longest_run(a: &[u64], b: &[u64], ia: usize, ib: usize) -> (usize, usize, usize) {
    let mut s = 0;
    while ia > s && ib > s && a[ia - s - 1] == b[ib - s - 1] {
        s += 1;
    }
    let mut e = 0;
    while ia + e < a.len() && ib + e < b.len() && a[ia + e] == b[ib + e] {
        e += 1;
    }
    (ia - s, ib - s, s + e)
}

/// Is `a` a bit-identical prefix of `b` (same scalar type)?
pub fn raw_prefix_eq(a: &RawValues, b: &RawValues) -> bool {
    fn pre<T: PartialEq + Copy, U: Fn(T) -> u64>(a: &[T], b: &[T], bits: U) -> bool {
        a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| bits(*x) == bits(*y))
    }
    match (a, b) {
        (RawValues::F32(x), RawValues::F32(y)) => pre(x, y, |v: f32| u64::from(v.to_bits())),
        (RawValues::F64(x), RawValues::F64(y)) => pre(x, y, |v: f64| v.to_bits()),
        (RawValues::I16(x), RawValues::I16(y)) => pre(x, y, |v: i16| v as u16 as u64),
        (RawValues::I32(x), RawValues::I32(y)) => pre(x, y, |v: i32| v as u32 as u64),
        (RawValues::F16(x), RawValues::F16(y)) => pre(x, y, u64::from),
        _ => false,
    }
}

/// Verified overlap candidate search between a new recording (`a`, all
/// offsets) and a recording with known aligned block hashes (`b`).
/// Returns the longest verified run as `(start_a, start_b, len)`.
pub fn best_overlap(
    a: &[u64],
    a_roll: &[u64],
    b: &[u64],
    b_blocks: &[(u32, u64)],
) -> (usize, usize, usize) {
    use std::collections::HashMap;
    let mut idx: HashMap<u64, Vec<u32>> = HashMap::new();
    for &(k, h) in b_blocks {
        let e = idx.entry(h).or_default();
        if e.len() < 8 {
            e.push(k);
        }
    }
    let mut best = (0, 0, 0);
    let mut seen_offsets = std::collections::HashSet::new();
    for (i, h) in a_roll.iter().enumerate() {
        let Some(ks) = idx.get(h) else { continue };
        for &k in ks {
            let j = k as usize * BLOCK;
            if j + BLOCK > b.len() || a[i..i + BLOCK] != b[j..j + BLOCK] {
                continue; // hash collision: rejected by verification
            }
            let off = j as i64 - i as i64;
            if !seen_offsets.insert(off) {
                continue;
            }
            let run = longest_run(a, b, i, j);
            if run.2 > best.2 {
                best = run;
            }
        }
        if seen_offsets.len() > 4096 {
            break; // bounded work; caller reports the cap
        }
    }
    best
}

/// Union-find families over linking relations (sorted members).
pub fn families(ids: &[String], links: &[(String, String)]) -> Vec<Vec<String>> {
    use std::collections::BTreeMap;
    let mut parent: BTreeMap<&str, &str> = ids.iter().map(|i| (i.as_str(), i.as_str())).collect();
    fn find<'a>(p: &mut std::collections::BTreeMap<&'a str, &'a str>, x: &'a str) -> &'a str {
        let mut r = x;
        while p[r] != r {
            r = p[r];
        }
        let mut c = x;
        while p[c] != r {
            let n = p[c];
            p.insert(c, r);
            c = n;
        }
        r
    }
    for (a, b) in links {
        if !parent.contains_key(a.as_str()) || !parent.contains_key(b.as_str()) {
            continue;
        }
        let ra = find(&mut parent, a);
        let rb = find(&mut parent, b);
        if ra != rb {
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            parent.insert(hi, lo);
        }
    }
    let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for i in ids {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i.clone());
    }
    let mut out: Vec<Vec<String>> = groups
        .into_values()
        .map(|mut g| {
            g.sort();
            g
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(v: &[f64]) -> Vec<u64> {
        v.iter().map(|x| u64::from((*x as f32).to_bits())).collect()
    }

    fn signal(n: usize, seed: f64) -> Vec<f64> {
        (0..n)
            .map(|i| 30.0 + 10.0 * ((i as f64 + seed) / 37.0).sin())
            .collect()
    }

    #[test]
    fn rolling_matches_block_hash() {
        let v = signal(500, 0.0);
        let b = bits(&v);
        let r = rolling_hashes(&b);
        for (k, h) in block_hashes(&b, &v) {
            assert_eq!(r[k as usize * BLOCK], h);
        }
    }

    #[test]
    fn finds_partial_overlap_at_offset_and_rejects_short() {
        let a = signal(3000, 0.0);
        let mut b = signal(3000, 500.0);
        b[1000..1000 + 1200].copy_from_slice(&a[200..1400]);
        let (ab, bb) = (bits(&a), bits(&b));
        let (sa, sb, n) = best_overlap(&ab, &rolling_hashes(&ab), &bb, &block_hashes(&bb, &b));
        assert_eq!((sa, sb, n), (200, 1000, 1200));
        let mut c = signal(3000, 900.0);
        c[60..360].copy_from_slice(&a[0..300]); // 5 s: known false negative
        let cb = bits(&c);
        let (_, _, n) = best_overlap(&ab, &rolling_hashes(&ab), &cb, &block_hashes(&cb, &c));
        assert!(n < MIN_RUN);
    }

    #[test]
    fn static_blocks_are_not_evidence() {
        let a = vec![0.0; 2000];
        let b = vec![0.0; 2000];
        assert!(block_hashes(&bits(&b), &b).is_empty());
        let (_, _, n) = best_overlap(&bits(&a), &rolling_hashes(&bits(&a)), &bits(&b), &[]);
        assert_eq!(n, 0);
    }

    #[test]
    fn collisions_are_rejected_by_verification() {
        let a = signal(1000, 0.0);
        let b = signal(1000, 300.0);
        let ab = bits(&a);
        let bb = bits(&b);
        // forge: claim b's block 2 has the hash of a's window 0
        let forged = vec![(2u32, rolling_hashes(&ab)[0])];
        assert_eq!(best_overlap(&ab, &rolling_hashes(&ab), &bb, &forged).2, 0);
    }

    #[test]
    fn families_union() {
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let f = families(&ids, &[("b".into(), "a".into()), ("c".into(), "b".into())]);
        assert_eq!(
            f,
            vec![
                vec!["a".to_string(), "b".into(), "c".into()],
                vec!["d".to_string()]
            ]
        );
    }
}
