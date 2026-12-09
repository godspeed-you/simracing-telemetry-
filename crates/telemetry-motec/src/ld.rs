//! Bounded reader for the MoTeC `.ld` binary log format.
//!
//! There is no public official specification of the LD format. The layout
//! used here is the community-documented one; field offsets were
//! cross-referenced between three independent descriptions (gotzl/ldparser
//! struct definitions, i3rs-core constants, motec-i2 reader) and agree for
//! every field read below. See `docs/formats/MOTEC-LD.md` for the
//! field-by-field provenance and the known disagreements, which are
//! surfaced as quality flags instead of being resolved silently.
//!
//! All inputs are untrusted: every pointer and length is bounds-checked,
//! the channel linked list is cycle- and count-limited, and nothing panics
//! on malformed data (see the mutation test in `tests/`).

use std::collections::BTreeSet;
use std::fmt;
use telemetry_core::channel::ScalarType;
use telemetry_core::sample::RawValues;

/// Version tag of this reader's interpretation of the format.
pub const READER_VERSION: &str = "ld-reader-1";

/// Size of the fixed header region.
pub const HEADER_SIZE: usize = 0x6E2;
/// Value of the first header word in all known LD files.
pub const HEADER_MARKER: u32 = 0x40;
/// Bytes of a channel record that this reader interprets.
pub const CHANNEL_RECORD_MIN: usize = 84;

// Header offsets.
const H_META_PTR: usize = 0x08;
const H_DATA_PTR: usize = 0x0C;
const H_EVENT_PTR: usize = 0x24;
const H_DEVICE_SERIAL: usize = 0x46;
const H_DEVICE_TYPE: (usize, usize) = (0x4A, 8);
const H_DEVICE_VERSION: usize = 0x52;
const H_NUM_CHANNELS: usize = 0x56;
const H_DATE: (usize, usize) = (0x5E, 16);
const H_TIME: (usize, usize) = (0x7E, 16);
const H_DRIVER: (usize, usize) = (0x9E, 64);
const H_VEHICLE: (usize, usize) = (0xDE, 64);
const H_VENUE: (usize, usize) = (0x15E, 64);
const H_COMMENT: (usize, usize) = (0x624, 64);

// Event block: name[64] session[64] comment[1024] venue_ptr(u16).
const EVENT_SIZE: usize = 64 + 64 + 1024 + 2;
// Venue block: name[64] <1034 opaque> vehicle_ptr(u16).
const VENUE_SIZE: usize = 64 + 1034 + 2;
// Vehicle block: id[64] <128 opaque> weight(u32) type[32] comment[32].
const VEHICLE_SIZE: usize = 64 + 128 + 4 + 32 + 32;

/// Resource limits for untrusted input.
#[derive(Clone, Copy, Debug)]
pub struct LdLimits {
    pub max_file_bytes: u64,
    pub max_channels: usize,
    pub max_samples_per_channel: u64,
}

impl Default for LdLimits {
    fn default() -> Self {
        LdLimits {
            max_file_bytes: 1 << 30,
            max_channels: 8192,
            max_samples_per_channel: 1 << 28,
        }
    }
}

/// Typed LD parse errors (fatal; the file is rejected).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LdError {
    TooSmall { len: usize },
    TooLarge { len: u64, max: u64 },
    BadMarker { found: u32 },
    ChannelListOutOfBounds { ptr: u32, len: usize },
    TooManyChannels { max: usize },
    NoChannels,
}

impl fmt::Display for LdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LdError::TooSmall { len } => write!(
                f,
                "file too small for an LD header ({len} bytes, need {HEADER_SIZE})"
            ),
            LdError::TooLarge { len, max } => write!(f, "file too large ({len} > {max} bytes)"),
            LdError::BadMarker { found } => {
                write!(
                    f,
                    "unexpected header marker {found:#x} (expected {HEADER_MARKER:#x})"
                )
            }
            LdError::ChannelListOutOfBounds { ptr, len } => write!(
                f,
                "channel metadata pointer {ptr:#x} outside file of {len} bytes"
            ),
            LdError::TooManyChannels { max } => write!(f, "more than {max} channels"),
            LdError::NoChannels => write!(f, "file declares no channels"),
        }
    }
}

impl std::error::Error for LdError {}

/// A decoded fixed-width string field. Bytes up to the first NUL; non-UTF-8
/// bytes are escaped as `\xNN` (lossless, never re-encoded by guessing).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LdString {
    pub text: String,
    pub non_utf8: bool,
}

fn read_str(data: &[u8], off: usize, len: usize) -> LdString {
    let Some(b) = data.get(off..off + len) else {
        return LdString::default();
    };
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let b = &b[..end];
    match std::str::from_utf8(b) {
        Ok(s) => LdString {
            text: s.trim_end().to_string(),
            non_utf8: false,
        },
        Err(_) => {
            let mut s = String::new();
            for chunk in b.utf8_chunks() {
                s.push_str(chunk.valid());
                for x in chunk.invalid() {
                    s.push_str(&format!("\\x{x:02x}"));
                }
            }
            LdString {
                text: s.trim_end().to_string(),
                non_utf8: true,
            }
        }
    }
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn i16_at(d: &[u8], o: usize) -> Option<i16> {
    u16_at(d, o).map(|v| v as i16)
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Fixed header fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdHeader {
    pub marker: u32,
    pub channel_meta_ptr: u32,
    pub channel_data_ptr: u32,
    pub event_ptr: u32,
    pub device_serial: u32,
    pub device_type: LdString,
    pub device_version: u16,
    pub num_channels_declared: u32,
    pub date: LdString,
    pub time: LdString,
    pub driver: LdString,
    pub vehicle_id: LdString,
    pub venue: LdString,
    pub short_comment: LdString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdVehicle {
    pub id: LdString,
    pub weight: u32,
    pub vehicle_type: LdString,
    pub comment: LdString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdVenue {
    pub name: LdString,
    pub vehicle: Option<LdVehicle>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdEvent {
    pub name: LdString,
    pub session: LdString,
    pub comment: LdString,
    pub venue: Option<LdVenue>,
}

/// Interpretation of the `(dtype_a, dtype_size)` code pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LdDatatype {
    /// All reviewed parsers agree.
    Agreed(ScalarType),
    /// Decoded as `ScalarType`, but reviewed parsers disagree on semantics.
    Ambiguous(ScalarType),
    /// Unknown or not agreed; samples are not decoded.
    Unsupported,
}

impl LdDatatype {
    pub fn from_codes(a: u16, size: u16) -> Self {
        match (a, size) {
            (0x03 | 0x05, 2) => LdDatatype::Agreed(ScalarType::I16),
            (0x03 | 0x05, 4) => LdDatatype::Agreed(ScalarType::I32),
            (0x07, 2) => LdDatatype::Agreed(ScalarType::F16),
            (0x07, 4) => LdDatatype::Agreed(ScalarType::F32),
            // gotzl/ldparser and i3rs-core: integer; motec-i2: "beacon".
            (0x00, 2) => LdDatatype::Ambiguous(ScalarType::I16),
            (0x00, 4) => LdDatatype::Ambiguous(ScalarType::I32),
            _ => LdDatatype::Unsupported,
        }
    }

    pub fn scalar(self) -> Option<ScalarType> {
        match self {
            LdDatatype::Agreed(t) | LdDatatype::Ambiguous(t) => Some(t),
            LdDatatype::Unsupported => None,
        }
    }
}

/// One channel metadata record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdChannelMeta {
    /// File offset of this record.
    pub record_ptr: u32,
    pub prev_ptr: u32,
    pub next_ptr: u32,
    pub data_ptr: u32,
    pub sample_count: u32,
    pub counter: u16,
    pub dtype_a: u16,
    pub dtype_size: u16,
    pub rate_hz: u16,
    pub shift: i16,
    pub mul: i16,
    pub scale: i16,
    pub dec_places: i16,
    pub name: LdString,
    pub short_name: LdString,
    pub unit: LdString,
    pub datatype: LdDatatype,
}

/// Non-fatal observations made while parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LdWarning {
    ChannelCountMismatch { declared: u32, found: usize },
    ChannelListCycle { at_ptr: u32 },
    ChannelRecordOutOfBounds { ptr: u32 },
    EventOutOfBounds { what: &'static str, ptr: u32 },
    NonUtf8Text { field: String },
}

impl fmt::Display for LdWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LdWarning::ChannelCountMismatch { declared, found } => write!(
                f,
                "header declares {declared} channels, linked list contains {found}"
            ),
            LdWarning::ChannelListCycle { at_ptr } => {
                write!(f, "channel list cycle at {at_ptr:#x}; traversal stopped")
            }
            LdWarning::ChannelRecordOutOfBounds { ptr } => {
                write!(
                    f,
                    "channel record at {ptr:#x} out of bounds; traversal stopped"
                )
            }
            LdWarning::EventOutOfBounds { what, ptr } => {
                write!(f, "{what} block at {ptr:#x} out of bounds; ignored")
            }
            LdWarning::NonUtf8Text { field } => {
                write!(f, "field {field} is not UTF-8; bytes escaped as \\xNN")
            }
        }
    }
}

/// Parsed LD structure (metadata only; samples are decoded on demand).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdFile {
    pub header: LdHeader,
    pub event: Option<LdEvent>,
    pub channels: Vec<LdChannelMeta>,
    pub warnings: Vec<LdWarning>,
}

/// Result of decoding one channel's samples.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedSamples {
    pub raw: RawValues,
    pub declared: u64,
    /// Complete samples available in the file (== raw.len()).
    pub available: u64,
}

impl LdFile {
    /// Parse header, event chain and channel list from `data`.
    pub fn parse(data: &[u8], limits: &LdLimits) -> Result<LdFile, LdError> {
        if data.len() as u64 > limits.max_file_bytes {
            return Err(LdError::TooLarge {
                len: data.len() as u64,
                max: limits.max_file_bytes,
            });
        }
        if data.len() < HEADER_SIZE {
            return Err(LdError::TooSmall { len: data.len() });
        }
        let u32h = |o| u32_at(data, o).unwrap_or(0);
        let s = |(o, l): (usize, usize)| read_str(data, o, l);
        let header = LdHeader {
            marker: u32h(0),
            channel_meta_ptr: u32h(H_META_PTR),
            channel_data_ptr: u32h(H_DATA_PTR),
            event_ptr: u32h(H_EVENT_PTR),
            device_serial: u32h(H_DEVICE_SERIAL),
            device_type: s(H_DEVICE_TYPE),
            device_version: u16_at(data, H_DEVICE_VERSION).unwrap_or(0),
            num_channels_declared: u32h(H_NUM_CHANNELS),
            date: s(H_DATE),
            time: s(H_TIME),
            driver: s(H_DRIVER),
            vehicle_id: s(H_VEHICLE),
            venue: s(H_VENUE),
            short_comment: s(H_COMMENT),
        };
        if header.marker != HEADER_MARKER {
            return Err(LdError::BadMarker {
                found: header.marker,
            });
        }
        let mut warnings = Vec::new();
        for (name, v) in [
            ("header.device_type", &header.device_type),
            ("header.date", &header.date),
            ("header.time", &header.time),
            ("header.driver", &header.driver),
            ("header.vehicle_id", &header.vehicle_id),
            ("header.venue", &header.venue),
            ("header.short_comment", &header.short_comment),
        ] {
            if v.non_utf8 {
                warnings.push(LdWarning::NonUtf8Text { field: name.into() });
            }
        }

        let event = parse_event(data, header.event_ptr, &mut warnings);

        let first = header.channel_meta_ptr;
        if first == 0 {
            return Err(LdError::NoChannels);
        }
        if (first as usize).saturating_add(CHANNEL_RECORD_MIN) > data.len() {
            return Err(LdError::ChannelListOutOfBounds {
                ptr: first,
                len: data.len(),
            });
        }
        let mut channels = Vec::new();
        let mut visited = BTreeSet::new();
        let mut ptr = first;
        while ptr != 0 {
            if !visited.insert(ptr) {
                warnings.push(LdWarning::ChannelListCycle { at_ptr: ptr });
                break;
            }
            if channels.len() >= limits.max_channels {
                return Err(LdError::TooManyChannels {
                    max: limits.max_channels,
                });
            }
            let o = ptr as usize;
            if o.saturating_add(CHANNEL_RECORD_MIN) > data.len() {
                warnings.push(LdWarning::ChannelRecordOutOfBounds { ptr });
                break;
            }
            // In bounds: all reads below succeed.
            let r16 = |k: usize| u16_at(data, o + k).unwrap_or(0);
            let ri16 = |k: usize| i16_at(data, o + k).unwrap_or(0);
            let r32 = |k: usize| u32_at(data, o + k).unwrap_or(0);
            let dtype_a = r16(18);
            let dtype_size = r16(20);
            let meta = LdChannelMeta {
                record_ptr: ptr,
                prev_ptr: r32(0),
                next_ptr: r32(4),
                data_ptr: r32(8),
                sample_count: r32(12),
                counter: r16(16),
                dtype_a,
                dtype_size,
                rate_hz: r16(22),
                shift: ri16(24),
                mul: ri16(26),
                scale: ri16(28),
                dec_places: ri16(30),
                name: read_str(data, o + 32, 32),
                short_name: read_str(data, o + 64, 8),
                unit: read_str(data, o + 72, 12),
                datatype: LdDatatype::from_codes(dtype_a, dtype_size),
            };
            for (f, v) in [
                ("name", &meta.name),
                ("short_name", &meta.short_name),
                ("unit", &meta.unit),
            ] {
                if v.non_utf8 {
                    warnings.push(LdWarning::NonUtf8Text {
                        field: format!("channel[{}].{f}", channels.len()),
                    });
                }
            }
            ptr = meta.next_ptr;
            channels.push(meta);
        }
        if channels.len() as u64 != u64::from(header.num_channels_declared) {
            warnings.push(LdWarning::ChannelCountMismatch {
                declared: header.num_channels_declared,
                found: channels.len(),
            });
        }
        Ok(LdFile {
            header,
            event,
            channels,
            warnings,
        })
    }

    /// Decode the raw samples of `meta`. Returns `None` for unsupported
    /// datatypes. Samples beyond the end of the file are not fabricated:
    /// only complete samples are returned and `available < declared`
    /// reports the truncation.
    pub fn decode(data: &[u8], meta: &LdChannelMeta, limits: &LdLimits) -> Option<DecodedSamples> {
        let t = meta.datatype.scalar()?;
        let w = t.width();
        let declared = u64::from(meta.sample_count).min(limits.max_samples_per_channel);
        let start = meta.data_ptr as usize;
        let bytes_avail = data.len().saturating_sub(start);
        let n = (bytes_avail / w).min(usize::try_from(declared).unwrap_or(usize::MAX));
        let mut raw = RawValues::empty(t);
        if n > 0 {
            // Bounds: start + n*w <= data.len() by construction.
            raw.extend_from_le(&data[start..start + n * w]).ok()?;
        }
        Some(DecodedSamples {
            raw,
            declared: u64::from(meta.sample_count),
            available: n as u64,
        })
    }
}

fn parse_event(data: &[u8], ptr: u32, warnings: &mut Vec<LdWarning>) -> Option<LdEvent> {
    if ptr == 0 {
        return None;
    }
    let o = ptr as usize;
    if o.saturating_add(EVENT_SIZE) > data.len() {
        warnings.push(LdWarning::EventOutOfBounds { what: "event", ptr });
        return None;
    }
    let venue_ptr = u16_at(data, o + 1152).unwrap_or(0);
    let venue = if venue_ptr == 0 {
        None
    } else {
        let v = usize::from(venue_ptr);
        if v + VENUE_SIZE > data.len() {
            warnings.push(LdWarning::EventOutOfBounds {
                what: "venue",
                ptr: u32::from(venue_ptr),
            });
            None
        } else {
            let vehicle_ptr = u16_at(data, v + 1098).unwrap_or(0);
            let vehicle = if vehicle_ptr == 0 {
                None
            } else {
                let w = usize::from(vehicle_ptr);
                if w + VEHICLE_SIZE > data.len() {
                    warnings.push(LdWarning::EventOutOfBounds {
                        what: "vehicle",
                        ptr: u32::from(vehicle_ptr),
                    });
                    None
                } else {
                    Some(LdVehicle {
                        id: read_str(data, w, 64),
                        weight: u32_at(data, w + 192).unwrap_or(0),
                        vehicle_type: read_str(data, w + 196, 32),
                        comment: read_str(data, w + 228, 32),
                    })
                }
            };
            Some(LdVenue {
                name: read_str(data, v, 64),
                vehicle,
            })
        }
    };
    Some(LdEvent {
        name: read_str(data, o, 64),
        session: read_str(data, o + 64, 64),
        comment: read_str(data, o + 128, 1024),
        venue,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datatype_table() {
        assert_eq!(
            LdDatatype::from_codes(7, 4),
            LdDatatype::Agreed(ScalarType::F32)
        );
        assert_eq!(
            LdDatatype::from_codes(7, 2),
            LdDatatype::Agreed(ScalarType::F16)
        );
        assert_eq!(
            LdDatatype::from_codes(3, 2),
            LdDatatype::Agreed(ScalarType::I16)
        );
        assert_eq!(
            LdDatatype::from_codes(5, 4),
            LdDatatype::Agreed(ScalarType::I32)
        );
        assert_eq!(
            LdDatatype::from_codes(0, 4),
            LdDatatype::Ambiguous(ScalarType::I32)
        );
        for (a, s) in [(7, 8), (8, 8), (6, 2), (3, 1), (0, 5), (0xffff, 4)] {
            assert_eq!(
                LdDatatype::from_codes(a, s),
                LdDatatype::Unsupported,
                "{a} {s}"
            );
        }
    }

    #[test]
    fn strings_are_lossless() {
        let d = b"AB\xffC\0junk";
        let s = read_str(d, 0, d.len());
        assert_eq!(s.text, "AB\\xffC");
        assert!(s.non_utf8);
        let s = read_str(b"Name  \0", 0, 7);
        assert_eq!(s.text, "Name");
        assert!(!s.non_utf8);
        assert_eq!(read_str(b"abc", 2, 10), LdString::default());
    }

    #[test]
    fn rejects_small_and_bad_marker() {
        let l = LdLimits::default();
        assert_eq!(
            LdFile::parse(&[0u8; 10], &l),
            Err(LdError::TooSmall { len: 10 })
        );
        let d = vec![0u8; HEADER_SIZE];
        assert_eq!(LdFile::parse(&d, &l), Err(LdError::BadMarker { found: 0 }));
        let mut d = vec![0u8; HEADER_SIZE];
        d[0] = 0x40;
        assert_eq!(LdFile::parse(&d, &l), Err(LdError::NoChannels));
        let small = LdLimits {
            max_file_bytes: 100,
            ..l
        };
        assert!(matches!(
            LdFile::parse(&d, &small),
            Err(LdError::TooLarge { .. })
        ));
    }
}
