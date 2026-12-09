//! Immutable chunk format (`.stdata` files).
//!
//! ```text
//! file   := FILE_MAGIC(8) format_version(u16) flags(u16) reserved(u32) chunk*
//! chunk  := header(CHUNK_HEADER_LEN) zstd(payload)
//! header := "STCK" channel(u32) seq(u32) scalar(u8) codec(u8) validity(u8)
//!           timestamps(u8) first_sample(u64) count(u32) payload_len(u32)
//!           compressed_len(u32) t_first(i64) t_last(i64) sha256[32]
//! payload:= values(LE, count*width) [validity(count bytes)] [timestamps(count*i64 LE)]
//! ```
//!
//! `sha256` covers the header with the hash field zeroed followed by the
//! uncompressed payload, so header corruption and payload corruption are
//! both detected. All integers little-endian.

use telemetry_core::channel::ScalarType;
use telemetry_core::sample::{RawValues, SampleValidity};

pub const FILE_MAGIC: &[u8; 8] = b"STDATA01";
pub const FILE_FORMAT_VERSION: u16 = 1;
pub const FILE_HEADER_LEN: usize = 16;
pub const CHUNK_MAGIC: &[u8; 4] = b"STCK";
pub const CHUNK_HEADER_LEN: usize = 4 + 4 + 4 + 4 + 8 + 4 + 4 + 4 + 8 + 8 + 32;
pub const CODEC_ZSTD: u8 = 1;
/// Upper bound for one chunk's uncompressed payload (defensive limit).
pub const MAX_PAYLOAD: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkHeader {
    pub channel: u32,
    pub seq: u32,
    pub scalar: ScalarType,
    pub codec: u8,
    pub per_sample_validity: bool,
    pub explicit_timestamps: bool,
    pub first_sample: u64,
    pub count: u32,
    pub payload_len: u32,
    pub compressed_len: u32,
    pub t_first: i64,
    pub t_last: i64,
    pub sha256: [u8; 32],
}

impl ChunkHeader {
    pub fn encode(&self, zero_hash: bool) -> [u8; CHUNK_HEADER_LEN] {
        let mut b = [0u8; CHUNK_HEADER_LEN];
        let mut o = 0;
        let mut put = |x: &[u8]| {
            b[o..o + x.len()].copy_from_slice(x);
            o += x.len();
        };
        put(CHUNK_MAGIC);
        put(&self.channel.to_le_bytes());
        put(&self.seq.to_le_bytes());
        put(&[
            self.scalar.code(),
            self.codec,
            u8::from(self.per_sample_validity),
            u8::from(self.explicit_timestamps),
        ]);
        put(&self.first_sample.to_le_bytes());
        put(&self.count.to_le_bytes());
        put(&self.payload_len.to_le_bytes());
        put(&self.compressed_len.to_le_bytes());
        put(&self.t_first.to_le_bytes());
        put(&self.t_last.to_le_bytes());
        put(&if zero_hash { [0u8; 32] } else { self.sha256 });
        b
    }

    pub fn decode(b: &[u8]) -> Result<Self, String> {
        if b.len() < CHUNK_HEADER_LEN {
            return Err("chunk header truncated".into());
        }
        if &b[0..4] != CHUNK_MAGIC {
            return Err("bad chunk magic".into());
        }
        let u32_ = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let u64_ = |o: usize| {
            let mut a = [0u8; 8];
            a.copy_from_slice(&b[o..o + 8]);
            u64::from_le_bytes(a)
        };
        let scalar = ScalarType::from_code(b[12]).ok_or("unknown scalar code")?;
        let flag = |v: u8| match v {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("invalid flag byte".to_string()),
        };
        let mut sha = [0u8; 32];
        sha.copy_from_slice(&b[CHUNK_HEADER_LEN - 32..CHUNK_HEADER_LEN]);
        Ok(ChunkHeader {
            channel: u32_(4),
            seq: u32_(8),
            scalar,
            codec: b[13],
            per_sample_validity: flag(b[14])?,
            explicit_timestamps: flag(b[15])?,
            first_sample: u64_(16),
            count: u32_(24),
            payload_len: u32_(28),
            compressed_len: u32_(32),
            t_first: u64_(36) as i64,
            t_last: u64_(44) as i64,
            sha256: sha,
        })
    }

    /// Expected payload length from the header fields.
    pub fn expected_payload_len(&self) -> Option<usize> {
        let n = self.count as usize;
        let mut len = n.checked_mul(self.scalar.width())?;
        if self.per_sample_validity {
            len = len.checked_add(n)?;
        }
        if self.explicit_timestamps {
            len = len.checked_add(n.checked_mul(8)?)?;
        }
        Some(len)
    }
}

/// Decoded payload of one chunk.
#[derive(Debug)]
pub struct ChunkPayload {
    pub values: RawValues,
    pub validity: Option<Vec<SampleValidity>>,
    pub timestamps: Option<Vec<i64>>,
}

pub fn split_payload(h: &ChunkHeader, p: &[u8]) -> Result<ChunkPayload, String> {
    if Some(p.len()) != h.expected_payload_len() {
        return Err("payload length does not match header".into());
    }
    let n = h.count as usize;
    let vlen = n * h.scalar.width();
    let mut values = RawValues::empty(h.scalar);
    values.extend_from_le(&p[..vlen]).map_err(str::to_string)?;
    let mut o = vlen;
    let validity = if h.per_sample_validity {
        let v = p[o..o + n]
            .iter()
            .map(|&b| SampleValidity::from_u8(b).ok_or("invalid validity byte"))
            .collect::<Result<Vec<_>, _>>()?;
        o += n;
        Some(v)
    } else {
        None
    };
    let timestamps = if h.explicit_timestamps {
        Some(
            p[o..o + n * 8]
                .chunks_exact(8)
                .map(|c| i64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                .collect(),
        )
    } else {
        None
    };
    Ok(ChunkPayload {
        values,
        validity,
        timestamps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        let h = ChunkHeader {
            channel: 7,
            seq: 3,
            scalar: ScalarType::F16,
            codec: CODEC_ZSTD,
            per_sample_validity: true,
            explicit_timestamps: false,
            first_sample: 1 << 40,
            count: 1000,
            payload_len: 3000,
            compressed_len: 99,
            t_first: -5,
            t_last: i64::MAX,
            sha256: [9u8; 32],
        };
        let b = h.encode(false);
        assert_eq!(ChunkHeader::decode(&b).unwrap(), h);
        assert_eq!(h.expected_payload_len(), Some(3000));
        let mut bad = b;
        bad[0] = b'X';
        assert!(ChunkHeader::decode(&bad).is_err());
        let mut bad = b;
        bad[12] = 99;
        assert!(ChunkHeader::decode(&bad).is_err());
        assert!(ChunkHeader::decode(&b[..10]).is_err());
    }
}
