//! Wire protocol v1 (`docs/PROTOCOL-002.md`): binary telemetry frames and
//! display decimation.

use std::sync::Arc;

pub const PROTOCOL_VERSION: u8 = 1;
/// Versions this server negotiates, highest first (ADR-0007 §1).
pub const SUPPORTED_PROTOCOLS: [u8; 2] = [2, 1];
pub const MSG_FRAME: u8 = 1;
pub const HEADER_LEN: usize = 48;
pub const BLOCK_HEADER_LEN: usize = 12;
pub const SAMPLE_LEN: usize = 17;
/// Maximum samples per block on the wire.
pub const MAX_BLOCK_SAMPLES: usize = 64;
/// Maximum blocks per frame.
pub const MAX_BLOCKS: usize = 256;
/// Maximum server→client message size.
pub const MAX_MESSAGE: usize = 1 << 20;
/// Display decimation bound per channel and frame (*K*).
pub const K_PER_FRAME: usize = 16;

pub const FLAG_DECIMATED: u16 = 1;
pub const BLOCK_DECIMATED: u8 = 1;

pub const V_VALID: u8 = 0;
pub const V_INVALID: u8 = 1;
pub const V_STALE: u8 = 2;
pub const V_GAP: u8 = 3;
pub const CANONICAL_NAN: u64 = 0x7FF8_0000_0000_0000;

/// One sample on the wire.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireSample {
    pub t_ns: i64,
    pub value: f64,
    pub validity: u8,
}

impl WireSample {
    pub fn gap(t_ns: i64) -> Self {
        WireSample {
            t_ns,
            value: f64::from_bits(CANONICAL_NAN),
            validity: V_GAP,
        }
    }

    fn keep_always(&self) -> bool {
        self.validity == V_GAP || self.validity == V_INVALID
    }
}

/// Samples of one channel in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameBlock {
    pub channel: u32,
    pub decimated: bool,
    pub represented: u32,
    pub samples: Vec<WireSample>,
}

/// A flushed display frame, shared by every client of one rate.
#[derive(Clone, Debug, PartialEq)]
pub struct HubFrame {
    pub epoch: u32,
    pub rate_hz: u16,
    pub seq: u64,
    pub position_ns: i64,
    pub flush_us: u64,
    pub oldest_ingest_us: u64,
    /// Ordered by channel index.
    pub blocks: Vec<FrameBlock>,
}

/// Reduce `samples` (time-ordered) to at most `k` actual samples, without
/// ever drawing a line across a gap or invalid sample (PROTOCOL-002 §5).
///
/// The input is split into runs of drawable samples (valid/stale) and runs
/// of markers (gap/invalid). Every marker run keeps its first and last
/// marker, so the client breaks the line and shows the marker extent. Each
/// drawable run keeps its first and last sample plus, budget permitting, the
/// minimum and maximum per bucket. If even that does not fit in `k`, the
/// shortest drawable run lying between two marker runs is dropped and the
/// three runs become one marker span (first marker .. last marker): visible
/// data is lost (the block is flagged decimated), but no invalid region is
/// ever bridged. Nothing is interpolated and timestamps are never changed.
pub fn decimate(samples: &[WireSample], k: usize) -> Vec<WireSample> {
    let n = samples.len();
    if n <= k {
        return samples.to_vec();
    }
    // After coarsening, at most [drawable] marker [drawable] remain: cost 6.
    let k = k.max(6);
    // (start, end exclusive, is_marker)
    let mut runs: Vec<(usize, usize, bool)> = Vec::new();
    for (i, s) in samples.iter().enumerate() {
        let m = s.keep_always();
        match runs.last_mut() {
            Some(r) if r.2 == m => r.1 = i + 1,
            _ => runs.push((i, i + 1, m)),
        }
    }
    let min_cost = |r: &(usize, usize, bool)| (r.1 - r.0).min(2);
    loop {
        let total: usize = runs.iter().map(min_cost).sum();
        if total <= k {
            break;
        }
        let pick = (1..runs.len().saturating_sub(1))
            .filter(|&j| !runs[j].2 && runs[j - 1].2 && runs[j + 1].2)
            .min_by_key(|&j| runs[j].1 - runs[j].0);
        let Some(j) = pick else { break };
        runs[j - 1].1 = runs[j + 1].1;
        runs.drain(j..=j + 1);
    }
    let base: usize = runs.iter().map(min_cost).sum();
    let extra = k.saturating_sub(base);
    let excess: usize = runs
        .iter()
        .filter(|r| !r.2)
        .map(|r| (r.1 - r.0) - min_cost(r))
        .sum();
    let mut keep: Vec<usize> = Vec::with_capacity(k);
    for r in &runs {
        let (lo, hi) = (r.0, r.1);
        let len = hi - lo;
        if r.2 || len <= 2 {
            keep.push(lo);
            keep.push(hi - 1);
            continue;
        }
        let share = if excess == 0 {
            0
        } else {
            extra * (len - 2) / excess
        };
        let budget = 2 + share;
        if len <= budget {
            keep.extend(lo..hi);
            continue;
        }
        keep.push(lo);
        keep.push(hi - 1);
        let buckets = (budget - 2) / 2;
        let m = len - 2;
        for b in 0..buckets {
            let blo = lo + 1 + b * m / buckets;
            let bhi = lo + 1 + (b + 1) * m / buckets;
            if blo >= bhi {
                continue;
            }
            let mut min_i = blo;
            let mut max_i = blo;
            for i in blo..bhi {
                if samples[i].value < samples[min_i].value {
                    min_i = i;
                }
                if samples[i].value > samples[max_i].value {
                    max_i = i;
                }
            }
            keep.push(min_i);
            keep.push(max_i);
        }
    }
    keep.sort_unstable();
    keep.dedup();
    keep.into_iter().map(|i| samples[i]).collect()
}

/// Encode the blocks of `frame` whose channel is in `subscribed`
/// (indexed by channel) into `out`. Returns the encoded length.
pub fn encode_frame(frame: &HubFrame, subscribed: &[bool], out: &mut Vec<u8>) -> usize {
    out.clear();
    out.resize(HEADER_LEN, 0);
    let mut blocks = 0u16;
    let mut any_dec = false;
    for b in &frame.blocks {
        if !subscribed.get(b.channel as usize).copied().unwrap_or(false) || b.samples.is_empty() {
            continue;
        }
        if usize::from(blocks) == MAX_BLOCKS {
            break;
        }
        let n = b.samples.len().min(MAX_BLOCK_SAMPLES);
        out.extend_from_slice(&b.channel.to_le_bytes());
        out.extend_from_slice(&(n as u16).to_le_bytes());
        let dec = b.decimated || n < b.samples.len();
        out.push(if dec { BLOCK_DECIMATED } else { 0 });
        out.push(0);
        out.extend_from_slice(&b.represented.max(n as u32).to_le_bytes());
        for s in &b.samples[..n] {
            out.extend_from_slice(&s.t_ns.to_le_bytes());
            let v = if s.validity == V_VALID || s.validity == V_STALE {
                s.value
            } else {
                f64::from_bits(CANONICAL_NAN)
            };
            out.extend_from_slice(&v.to_bits().to_le_bytes());
            out.push(s.validity);
        }
        any_dec |= dec;
        blocks += 1;
    }
    let len = out.len();
    out[0] = PROTOCOL_VERSION;
    out[1] = MSG_FRAME;
    out[2..4].copy_from_slice(&(if any_dec { FLAG_DECIMATED } else { 0 }).to_le_bytes());
    out[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    out[8..12].copy_from_slice(&frame.epoch.to_le_bytes());
    out[12..14].copy_from_slice(&frame.rate_hz.to_le_bytes());
    out[14..16].copy_from_slice(&blocks.to_le_bytes());
    out[16..24].copy_from_slice(&frame.seq.to_le_bytes());
    out[24..32].copy_from_slice(&frame.position_ns.to_le_bytes());
    out[32..40].copy_from_slice(&frame.flush_us.to_le_bytes());
    out[40..48].copy_from_slice(&frame.oldest_ingest_us.to_le_bytes());
    len
}

/// Why a frame was rejected by the decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    Short,
    Version(u8),
    Type(u8),
    Length { declared: u32, actual: usize },
    TooLarge,
    Flags,
    TooManyBlocks(u16),
    BlockOverrun,
    SampleCount(u16),
    Represented,
    Channel(u32),
    TimeOrder,
    Validity(u8),
    NonFinite,
    Trailing,
}

/// Decoded frame (tests, tooling and the golden vectors).
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedFrame {
    pub flags: u16,
    pub frame: HubFrame,
}

fn rd_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn rd_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

/// Strict decoder. `channel_count` is the number of channels in the schema.
pub fn decode_frame(b: &[u8], channel_count: u32) -> Result<DecodedFrame, FrameError> {
    if b.len() > MAX_MESSAGE {
        return Err(FrameError::TooLarge);
    }
    if b.len() < HEADER_LEN {
        return Err(FrameError::Short);
    }
    if b[0] != PROTOCOL_VERSION {
        return Err(FrameError::Version(b[0]));
    }
    if b[1] != MSG_FRAME {
        return Err(FrameError::Type(b[1]));
    }
    let flags = rd_u16(b, 2);
    if flags & !FLAG_DECIMATED != 0 {
        return Err(FrameError::Flags);
    }
    let declared = rd_u32(b, 4);
    if declared as usize != b.len() {
        return Err(FrameError::Length {
            declared,
            actual: b.len(),
        });
    }
    let nblocks = rd_u16(b, 14);
    if usize::from(nblocks) > MAX_BLOCKS {
        return Err(FrameError::TooManyBlocks(nblocks));
    }
    let mut frame = HubFrame {
        epoch: rd_u32(b, 8),
        rate_hz: rd_u16(b, 12),
        seq: rd_u64(b, 16),
        position_ns: rd_u64(b, 24) as i64,
        flush_us: rd_u64(b, 32),
        oldest_ingest_us: rd_u64(b, 40),
        blocks: Vec::with_capacity(usize::from(nblocks)),
    };
    let mut o = HEADER_LEN;
    for _ in 0..nblocks {
        if b.len() - o < BLOCK_HEADER_LEN {
            return Err(FrameError::BlockOverrun);
        }
        let channel = rd_u32(b, o);
        let n = rd_u16(b, o + 4);
        let bflags = b[o + 6];
        let reserved = b[o + 7];
        let represented = rd_u32(b, o + 8);
        if channel >= channel_count {
            return Err(FrameError::Channel(channel));
        }
        if n == 0 || usize::from(n) > MAX_BLOCK_SAMPLES {
            return Err(FrameError::SampleCount(n));
        }
        if bflags & !BLOCK_DECIMATED != 0 || reserved != 0 {
            return Err(FrameError::Flags);
        }
        if represented < u32::from(n) {
            return Err(FrameError::Represented);
        }
        o += BLOCK_HEADER_LEN;
        let need = usize::from(n) * SAMPLE_LEN;
        if b.len() - o < need {
            return Err(FrameError::BlockOverrun);
        }
        let mut samples = Vec::with_capacity(usize::from(n));
        let mut prev = i64::MIN;
        for _ in 0..n {
            let t_ns = rd_u64(b, o) as i64;
            let value = f64::from_bits(rd_u64(b, o + 8));
            let validity = b[o + 16];
            if t_ns < prev {
                return Err(FrameError::TimeOrder);
            }
            prev = t_ns;
            if validity > V_GAP {
                return Err(FrameError::Validity(validity));
            }
            if (validity == V_VALID || validity == V_STALE) && !value.is_finite() {
                return Err(FrameError::NonFinite);
            }
            samples.push(WireSample {
                t_ns,
                value,
                validity,
            });
            o += SAMPLE_LEN;
        }
        frame.blocks.push(FrameBlock {
            channel,
            decimated: bflags & BLOCK_DECIMATED != 0,
            represented,
            samples,
        });
    }
    if o != b.len() {
        return Err(FrameError::Trailing);
    }
    Ok(DecodedFrame { flags, frame })
}

/// Shared outgoing text message.
pub type Text = Arc<str>;

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: i64, v: f64) -> WireSample {
        WireSample {
            t_ns: t,
            value: v,
            validity: V_VALID,
        }
    }

    fn frame(blocks: Vec<FrameBlock>) -> HubFrame {
        HubFrame {
            epoch: 3,
            rate_hz: 60,
            seq: 9,
            position_ns: 1_000,
            flush_us: 5,
            oldest_ingest_us: 4,
            blocks,
        }
    }

    #[test]
    fn roundtrip_and_subscription_filter() {
        let f = frame(vec![
            FrameBlock {
                channel: 0,
                decimated: false,
                represented: 2,
                samples: vec![s(1, 0.0), s(2, -0.0)],
            },
            FrameBlock {
                channel: 2,
                decimated: false,
                represented: 2,
                samples: vec![WireSample::gap(5), s(6, 3.5)],
            },
        ]);
        let mut buf = Vec::new();
        let n = encode_frame(&f, &[true, true, true], &mut buf);
        assert_eq!(n, HEADER_LEN + 2 * BLOCK_HEADER_LEN + 4 * SAMPLE_LEN);
        let d = decode_frame(&buf, 3).unwrap();
        assert_eq!(d.frame.blocks.len(), 2);
        assert_eq!(
            d.frame.blocks[0].samples[1].value.to_bits(),
            (-0.0f64).to_bits()
        );
        assert_eq!(d.frame.blocks[1].samples[0].validity, V_GAP);
        encode_frame(&f, &[false, false, true], &mut buf);
        let d = decode_frame(&buf, 3).unwrap();
        assert_eq!(d.frame.blocks.len(), 1);
        assert_eq!(d.frame.blocks[0].channel, 2);
        // Channel outside the schema is rejected.
        encode_frame(&f, &[true, true, true], &mut buf);
        assert_eq!(decode_frame(&buf, 2).unwrap_err(), FrameError::Channel(2));
    }

    #[test]
    fn decoder_rejects_malformed() {
        let f = frame(vec![FrameBlock {
            channel: 0,
            decimated: false,
            represented: 1,
            samples: vec![s(1, 1.0)],
        }]);
        let mut good = Vec::new();
        encode_frame(&f, &[true], &mut good);
        decode_frame(&good, 1).unwrap();
        let mutate = |off: usize, val: u8| {
            let mut b = good.clone();
            b[off] = val;
            decode_frame(&b, 1)
        };
        assert_eq!(mutate(0, 2), Err(FrameError::Version(2)));
        assert_eq!(mutate(1, 9), Err(FrameError::Type(9)));
        assert_eq!(mutate(2, 2), Err(FrameError::Flags));
        assert!(matches!(mutate(4, 0), Err(FrameError::Length { .. })));
        assert_eq!(mutate(15, 0x01), Err(FrameError::TooManyBlocks(0x0101)));
        assert_eq!(mutate(14, 2), Err(FrameError::BlockOverrun));
        assert_eq!(mutate(HEADER_LEN + 4, 0), Err(FrameError::SampleCount(0)));
        assert_eq!(mutate(HEADER_LEN + 7, 1), Err(FrameError::Flags));
        assert_eq!(mutate(HEADER_LEN + 8, 0), Err(FrameError::Represented));
        assert_eq!(
            mutate(HEADER_LEN + BLOCK_HEADER_LEN + 16, 7),
            Err(FrameError::Validity(7))
        );
        let mut nan = good.clone();
        let o = HEADER_LEN + BLOCK_HEADER_LEN + 8;
        nan[o..o + 8].copy_from_slice(&f64::INFINITY.to_bits().to_le_bytes());
        assert_eq!(decode_frame(&nan, 1), Err(FrameError::NonFinite));
        let mut trailing = good.clone();
        trailing.push(0);
        let l = trailing.len() as u32;
        trailing[4..8].copy_from_slice(&l.to_le_bytes());
        assert_eq!(decode_frame(&trailing, 1), Err(FrameError::Trailing));
        assert_eq!(decode_frame(&good[..10], 1), Err(FrameError::Short));
        // Truncated block.
        let mut cut = good[..good.len() - 1].to_vec();
        let l = cut.len() as u32;
        cut[4..8].copy_from_slice(&l.to_le_bytes());
        assert_eq!(decode_frame(&cut, 1), Err(FrameError::BlockOverrun));
    }

    #[test]
    fn decimation_keeps_extremes_markers_and_order() {
        let mut v: Vec<WireSample> = (0..200).map(|i| s(i, (i % 17) as f64)).collect();
        v[50] = s(50, 1000.0);
        v[120] = s(120, -1000.0);
        v[77] = WireSample::gap(77);
        v[150] = WireSample {
            t_ns: 150,
            value: f64::NAN,
            validity: V_INVALID,
        };
        let d = decimate(&v, K_PER_FRAME);
        assert!(d.len() <= K_PER_FRAME, "{}", d.len());
        assert_eq!(d.first().unwrap().t_ns, 0);
        assert_eq!(d.last().unwrap().t_ns, 199);
        for w in d.windows(2) {
            assert!(w[0].t_ns <= w[1].t_ns);
        }
        let has = |t: i64| d.iter().any(|x| x.t_ns == t);
        assert!(has(50) && has(120) && has(77) && has(150));
        // Every kept sample is one of the inputs (no invented values).
        for x in &d {
            assert!(
                v.iter()
                    .any(|y| y.t_ns == x.t_ns && y.validity == x.validity)
            );
        }
        let small: Vec<_> = (0..5).map(|i| s(i, i as f64)).collect();
        assert_eq!(decimate(&small, K_PER_FRAME), small);
    }

    /// No kept pair of adjacent drawable samples may have a marker between
    /// them in the input (that would draw a line across invalid data).
    fn assert_never_bridges(input: &[WireSample], out: &[WireSample]) {
        for w in out.windows(2) {
            if w[0].keep_always() || w[1].keep_always() {
                continue;
            }
            let bridged = input
                .iter()
                .any(|x| x.keep_always() && x.t_ns > w[0].t_ns && x.t_ns < w[1].t_ns);
            assert!(
                !bridged,
                "line {} -> {} bridges a marker",
                w[0].t_ns, w[1].t_ns
            );
        }
    }

    #[test]
    fn decimation_never_bridges_markers() {
        let inv = |t: i64| WireSample {
            t_ns: t,
            value: f64::NAN,
            validity: V_INVALID,
        };
        // Several markers per bucket (review finding): G, a, I, b in one bucket.
        let mut v: Vec<WireSample> = (0..64).map(|i| s(i, (i * 7 % 13) as f64)).collect();
        for t in [3, 5, 9, 20, 21, 40, 41, 42, 55] {
            v[t as usize] = if t % 2 == 0 {
                WireSample::gap(t)
            } else {
                inv(t)
            };
        }
        let d = decimate(&v, K_PER_FRAME);
        assert!(d.len() <= K_PER_FRAME, "{}", d.len());
        assert_never_bridges(&v, &d);
        // Alternating valid/invalid (worst case): bounded and never bridged.
        let alt: Vec<WireSample> = (0..64)
            .map(|i| if i % 2 == 0 { s(i, i as f64) } else { inv(i) })
            .collect();
        let d = decimate(&alt, K_PER_FRAME);
        assert!(d.len() <= K_PER_FRAME, "{}", d.len());
        assert_never_bridges(&alt, &d);
        assert!(d.first().unwrap().t_ns == 0 && d.last().unwrap().t_ns == 63);
        // Pseudo-random mixes.
        let mut x = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..500 {
            let n = 17 + (x % 48) as usize;
            let v: Vec<WireSample> = (0..n as i64)
                .map(|i| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    match x % 5 {
                        0 => inv(i),
                        1 => WireSample::gap(i),
                        _ => s(i, (x % 1000) as f64),
                    }
                })
                .collect();
            let d = decimate(&v, K_PER_FRAME);
            assert!(d.len() <= K_PER_FRAME, "{}", d.len());
            assert_never_bridges(&v, &d);
            for w in d.windows(2) {
                assert!(w[0].t_ns < w[1].t_ns);
            }
        }
    }
}
