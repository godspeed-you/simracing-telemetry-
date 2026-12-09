//! Sample buffers, timestamps and per-sample validity.

use crate::channel::{ChannelDescriptor, ScalarType};
use crate::f16::f16_bits_to_f32;
use serde::{Deserialize, Serialize};

/// Validity of a single sample. Missing, stale, invalid and unsupported are
/// distinct states (`TELEMETRY.md`). "Unsupported" is a channel-level state
/// (see [`crate::channel::ChannelStatus`]); "missing" is expressed by the
/// absence of a sample plus an explicit gap event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum SampleValidity {
    Valid = 0,
    /// Value present but not usable (NaN/Inf, unevaluable conversion,
    /// source-declared invalid).
    Invalid = 1,
    /// Value repeated from an earlier sample by the source (live sources).
    Stale = 2,
}

impl SampleValidity {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => SampleValidity::Valid,
            1 => SampleValidity::Invalid,
            2 => SampleValidity::Stale,
            _ => return None,
        })
    }
}

/// Raw values in their source representation (lossless).
#[derive(Clone, Debug, PartialEq)]
pub enum RawValues {
    I16(Vec<i16>),
    I32(Vec<i32>),
    /// binary16 bit patterns.
    F16(Vec<u16>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl RawValues {
    pub fn empty(t: ScalarType) -> Self {
        match t {
            ScalarType::I16 => RawValues::I16(Vec::new()),
            ScalarType::I32 => RawValues::I32(Vec::new()),
            ScalarType::F16 => RawValues::F16(Vec::new()),
            ScalarType::F32 => RawValues::F32(Vec::new()),
            ScalarType::F64 => RawValues::F64(Vec::new()),
        }
    }

    pub fn scalar_type(&self) -> ScalarType {
        match self {
            RawValues::I16(_) => ScalarType::I16,
            RawValues::I32(_) => ScalarType::I32,
            RawValues::F16(_) => ScalarType::F16,
            RawValues::F32(_) => ScalarType::F32,
            RawValues::F64(_) => ScalarType::F64,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            RawValues::I16(v) => v.len(),
            RawValues::I32(v) => v.len(),
            RawValues::F16(v) => v.len(),
            RawValues::F32(v) => v.len(),
            RawValues::F64(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Raw value `i` widened to f64 (no engineering conversion).
    #[inline]
    pub fn get_f64(&self, i: usize) -> Option<f64> {
        Some(match self {
            RawValues::I16(v) => f64::from(*v.get(i)?),
            RawValues::I32(v) => f64::from(*v.get(i)?),
            RawValues::F16(v) => f64::from(f16_bits_to_f32(*v.get(i)?)),
            RawValues::F32(v) => f64::from(*v.get(i)?),
            RawValues::F64(v) => *v.get(i)?,
        })
    }

    /// Little-endian byte encoding of values `[start, end)`.
    pub fn encode_le(&self, start: usize, end: usize, out: &mut Vec<u8>) {
        match self {
            RawValues::I16(v) => v[start..end]
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            RawValues::I32(v) => v[start..end]
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            RawValues::F16(v) => v[start..end]
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            RawValues::F32(v) => v[start..end]
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            RawValues::F64(v) => v[start..end]
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
        }
    }

    /// Append little-endian encoded values. `bytes.len()` must be a
    /// multiple of the scalar width.
    pub fn extend_from_le(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let w = self.scalar_type().width();
        if !bytes.len().is_multiple_of(w) {
            return Err("byte length not a multiple of scalar width");
        }
        match self {
            RawValues::I16(v) => v.extend(
                bytes
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]])),
            ),
            RawValues::I32(v) => v.extend(
                bytes
                    .chunks_exact(4)
                    .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])),
            ),
            RawValues::F16(v) => v.extend(
                bytes
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]])),
            ),
            RawValues::F32(v) => v.extend(
                bytes
                    .chunks_exact(4)
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])),
            ),
            RawValues::F64(v) => v.extend(
                bytes
                    .chunks_exact(8)
                    .map(|c| f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]])),
            ),
        }
        Ok(())
    }

    /// Bitwise equality (distinguishes NaN payloads and signed zero).
    pub fn bit_eq(&self, other: &RawValues) -> bool {
        match (self, other) {
            (RawValues::I16(a), RawValues::I16(b)) => a == b,
            (RawValues::I32(a), RawValues::I32(b)) => a == b,
            (RawValues::F16(a), RawValues::F16(b)) => a == b,
            (RawValues::F32(a), RawValues::F32(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
            }
            (RawValues::F64(a), RawValues::F64(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
            }
            _ => false,
        }
    }
}

/// Sample timestamps, nanoseconds relative to the session time origin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Timestamps {
    /// `t_i = start_ns + floor(i * 1e9 / hz)` (exact integer arithmetic).
    Uniform { start_ns: i64, hz: u32 },
    /// Native per-sample timestamps (non-decreasing).
    Explicit(Vec<i64>),
}

impl Timestamps {
    /// Timestamp of sample `i`. `None` if out of range for explicit
    /// timestamps or `hz == 0`.
    #[inline]
    pub fn at(&self, i: usize) -> Option<i64> {
        match self {
            Timestamps::Uniform { start_ns, hz } => {
                if *hz == 0 {
                    return None;
                }
                let off = (i as u128 * 1_000_000_000u128) / u128::from(*hz);
                i64::try_from(off)
                    .ok()
                    .and_then(|o| start_ns.checked_add(o))
            }
            Timestamps::Explicit(v) => v.get(i).copied(),
        }
    }

    /// First sample index with timestamp `>= t_ns` (given `len` samples).
    pub fn first_at_or_after(&self, t_ns: i64, len: usize) -> usize {
        match self {
            Timestamps::Uniform { start_ns, hz } => {
                if *hz == 0 {
                    return len;
                }
                if t_ns <= *start_ns {
                    return 0;
                }
                let rel = (t_ns - start_ns) as u128;
                // Smallest i with floor(i*1e9/hz) >= rel  <=>  i*1e9 >= rel*hz  (rel integer)
                let i = (rel * u128::from(*hz)).div_ceil(1_000_000_000u128);
                usize::try_from(i).unwrap_or(usize::MAX).min(len)
            }
            Timestamps::Explicit(v) => v[..len.min(v.len())].partition_point(|&t| t < t_ns),
        }
    }
}

/// Per-sample validity storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Validity {
    /// Every sample is valid at source level (value-level checks such as
    /// NaN still apply on decode).
    AllValid,
    PerSample(Vec<SampleValidity>),
}

/// Decoded samples of one channel.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelData {
    pub descriptor: ChannelDescriptor,
    pub timestamps: Timestamps,
    pub raw: RawValues,
    pub validity: Validity,
}

impl ChannelData {
    pub fn len(&self) -> usize {
        self.raw.len()
    }

    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }

    /// Engineering value (source unit) and validity of sample `i`.
    /// Non-finite values and unevaluable conversions are `Invalid`; their
    /// numeric value is reported as NaN and must not be used.
    #[inline]
    pub fn value(&self, i: usize) -> Option<(f64, SampleValidity)> {
        let raw = self.raw.get_f64(i)?;
        let declared = match &self.validity {
            Validity::AllValid => SampleValidity::Valid,
            Validity::PerSample(v) => *v.get(i)?,
        };
        match self.descriptor.conversion.apply(raw) {
            Some(v) if v.is_finite() => Some((v, declared)),
            _ => Some((f64::NAN, SampleValidity::Invalid)),
        }
    }

    /// Value converted to the SI unit, when the source unit is known.
    pub fn si_value(&self, i: usize) -> Option<(f64, SampleValidity)> {
        let (v, val) = self.value(i)?;
        let res = self.descriptor.unit.as_ref()?;
        Some((res.to_si.apply(v), val))
    }

    /// Time span `(first, last)` of the samples.
    pub fn time_bounds(&self) -> Option<(i64, i64)> {
        if self.is_empty() {
            return None;
        }
        Some((self.timestamps.at(0)?, self.timestamps.at(self.len() - 1)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_timestamps_are_exact_integers() {
        let ts = Timestamps::Uniform { start_ns: 0, hz: 3 };
        assert_eq!(ts.at(0), Some(0));
        assert_eq!(ts.at(1), Some(333_333_333));
        assert_eq!(ts.at(3), Some(1_000_000_000));
        assert_eq!(Timestamps::Uniform { start_ns: 0, hz: 0 }.at(1), None);
    }

    #[test]
    fn seek_index_matches_linear_scan() {
        for hz in [1u32, 3, 7, 50, 60, 333, 1000] {
            let ts = Timestamps::Uniform { start_ns: 5, hz };
            let len = 500;
            for t in [
                -10i64,
                0,
                5,
                6,
                333_333_338,
                1_000_000_005,
                2_345_678_901,
                i64::MAX / 2,
            ] {
                let expect = (0..len).find(|&i| ts.at(i).unwrap() >= t).unwrap_or(len);
                assert_eq!(ts.first_at_or_after(t, len), expect, "hz={hz} t={t}");
            }
        }
        let ex = Timestamps::Explicit(vec![0, 10, 10, 20]);
        assert_eq!(ex.first_at_or_after(10, 4), 1);
        assert_eq!(ex.first_at_or_after(11, 4), 3);
        assert_eq!(ex.first_at_or_after(21, 4), 4);
    }

    #[test]
    fn le_roundtrip_all_types() {
        let vals = [
            RawValues::I16(vec![i16::MIN, -1, 0, 1, i16::MAX]),
            RawValues::I32(vec![i32::MIN, 0, i32::MAX]),
            RawValues::F16(vec![0x3c00, 0x7e00, 0xfc00]),
            RawValues::F32(vec![f32::NAN, -0.0, 1.5, f32::INFINITY]),
            RawValues::F64(vec![f64::MIN_POSITIVE, -0.0, f64::NAN]),
        ];
        for v in vals {
            let mut b = Vec::new();
            v.encode_le(0, v.len(), &mut b);
            let mut back = RawValues::empty(v.scalar_type());
            back.extend_from_le(&b).unwrap();
            assert!(v.bit_eq(&back));
            assert!(back.extend_from_le(&[0u8; 1]).is_err() || v.scalar_type().width() == 1);
        }
    }
}
