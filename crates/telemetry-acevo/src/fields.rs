//! Diagnostic field statistics of a raw recording (`simtel raw-decode
//! --fields`): what every non-personal ledger field did over a recording,
//! including `candidate` fields that never reach the decoder output. A
//! research aid for the ABI ledger; private to the machine it runs on.

use crate::abi::{AbiProfile, Confidence, RegionId, Repr};
use crate::raw::{FrameKind, RawReader};
use serde::Serialize;
use std::io::{self, Read};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FieldStat {
    pub key: String,
    /// Element index of an array field.
    pub index: usize,
    pub offset: usize,
    pub repr: Repr,
    pub confidence: Confidence,
    /// Observations that contained the element.
    pub observations: u64,
    pub non_finite: u64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub first: Option<f64>,
    pub last: Option<f64>,
    /// Number of times the value differed from the previous observation.
    pub changes: u64,
    /// Observations with a value of exactly zero.
    pub zeros: u64,
}

fn num(b: &[u8], off: usize, repr: Repr) -> Option<f64> {
    let s = b.get(off..off.checked_add(repr.width())?)?;
    Some(match repr {
        Repr::F32 => f64::from(f32::from_le_bytes([s[0], s[1], s[2], s[3]])),
        Repr::I32 => f64::from(i32::from_le_bytes([s[0], s[1], s[2], s[3]])),
        Repr::U32 => f64::from(u32::from_le_bytes([s[0], s[1], s[2], s[3]])),
        Repr::I16 => f64::from(i16::from_le_bytes([s[0], s[1]])),
        Repr::U8 => f64::from(s[0]),
        Repr::Bool8 => f64::from(u8::from(s[0] != 0)),
        Repr::Char | Repr::U64Pair => return None,
    })
}

/// Statistics of every numeric, non-personal field element of `profile`
/// over the unique observations of a recording. Arrays longer than
/// `max_elements` are cut (the 60-vehicle coordinate table).
pub fn scan<R: Read>(
    rd: &mut RawReader<R>,
    profile: &AbiProfile,
    max_elements: usize,
) -> io::Result<Vec<FieldStat>> {
    let regions: Vec<Option<RegionId>> = rd
        .header()
        .regions
        .iter()
        .map(|r| RegionId::from_id(&r.id))
        .collect();
    let mut stats: Vec<(RegionId, FieldStat, Option<f64>)> = Vec::new();
    for f in profile.fields {
        if f.personal || matches!(f.repr, Repr::Char | Repr::U64Pair) {
            continue;
        }
        for i in 0..f.count.min(max_elements) {
            stats.push((
                f.region,
                FieldStat {
                    key: f.key.to_string(),
                    index: i,
                    offset: f.offset + i * f.repr.width(),
                    repr: f.repr,
                    confidence: f.confidence,
                    observations: 0,
                    non_finite: 0,
                    min: None,
                    max: None,
                    first: None,
                    last: None,
                    changes: 0,
                    zeros: 0,
                },
                None,
            ));
        }
    }
    let mut prev: Vec<Vec<u8>> = vec![Vec::new(); regions.len()];
    while let Ok(Some(f)) = rd.next_frame()? {
        if f.kind != FrameKind::Snapshot {
            continue;
        }
        let ri = usize::from(f.region);
        let Some(Some(region)) = regions.get(ri).copied() else {
            continue;
        };
        if prev[ri] == f.payload {
            continue; // unique observations only
        }
        for (r, s, last) in stats.iter_mut().filter(|(r, ..)| *r == region) {
            let _ = r;
            let Some(v) = num(&f.payload, s.offset, s.repr) else {
                continue;
            };
            s.observations += 1;
            if !v.is_finite() {
                s.non_finite += 1;
                continue;
            }
            s.min = Some(s.min.map_or(v, |m| m.min(v)));
            s.max = Some(s.max.map_or(v, |m| m.max(v)));
            s.first.get_or_insert(v);
            s.last = Some(v);
            if v == 0.0 {
                s.zeros += 1;
            }
            if last.is_some_and(|l| l != v) {
                s.changes += 1;
            }
            *last = Some(v);
        }
        prev[ri] = f.payload;
    }
    Ok(stats.into_iter().map(|(_, s, _)| s).collect())
}

/// Write every numeric, non-personal ledger field element of the unique
/// observations of a recording as CSV, one file per region
/// (`<region>.csv`; first columns `mono_ns`, `seq`, `consistency`). For ABI
/// research on private captures: the output is private data and belongs
/// outside the repository. Returns the rows written per region.
pub fn dump<R: Read>(
    rd: &mut RawReader<R>,
    profile: &AbiProfile,
    max_elements: usize,
    out_dir: &std::path::Path,
) -> io::Result<Vec<(String, u64)>> {
    use std::io::Write as _;
    let regions: Vec<Option<RegionId>> = rd
        .header()
        .regions
        .iter()
        .map(|r| RegionId::from_id(&r.id))
        .collect();
    // (offset, repr) columns per region
    let mut cols: Vec<Vec<(usize, Repr)>> = vec![Vec::new(); 3];
    let mut out: Vec<Option<std::io::BufWriter<std::fs::File>>> = Vec::new();
    for r in RegionId::ALL {
        let mut head = String::from("mono_ns,seq,consistency");
        for f in profile.fields.iter().filter(|f| f.region == r) {
            if f.personal || matches!(f.repr, Repr::Char | Repr::U64Pair) {
                continue;
            }
            for i in 0..f.count.min(max_elements) {
                cols[r as usize].push((f.offset + i * f.repr.width(), f.repr));
                if f.count > 1 {
                    head.push_str(&format!(",{}[{i}]", f.key));
                } else {
                    head.push_str(&format!(",{}", f.key));
                }
            }
        }
        let file = std::fs::File::create_new(out_dir.join(format!("{}.csv", r.as_str())))?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, file);
        writeln!(w, "{head}")?;
        out.push(Some(w));
    }
    let mut rows = [0u64; 3];
    let mut prev: Vec<Vec<u8>> = vec![Vec::new(); regions.len()];
    let mut line = String::new();
    while let Ok(Some(f)) = rd.next_frame()? {
        if f.kind != FrameKind::Snapshot {
            continue;
        }
        let ri = usize::from(f.region);
        let Some(Some(region)) = regions.get(ri).copied() else {
            continue;
        };
        if prev[ri] == f.payload {
            continue;
        }
        let k = region as usize;
        line.clear();
        line.push_str(&format!("{},{},{}", f.mono_ns, f.seq, f.consistency as u8));
        for (off, repr) in &cols[k] {
            match num(&f.payload, *off, *repr) {
                // shortest representation that round-trips
                Some(v) => line.push_str(&format!(",{v:?}")),
                None => line.push(','),
            }
        }
        if let Some(w) = out[k].as_mut() {
            writeln!(w, "{line}")?;
        }
        rows[k] += 1;
        prev[ri] = f.payload;
    }
    for w in out.iter_mut().flatten() {
        w.flush()?;
    }
    Ok(RegionId::ALL
        .iter()
        .map(|r| (r.as_str().to_string(), rows[*r as usize]))
        .collect())
}
