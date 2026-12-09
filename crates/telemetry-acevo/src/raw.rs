//! Raw snapshot recording format (`.straw`).
//!
//! ```text
//! file  := MAGIC(8) version(u16) header_len(u32) header_json frame*
//! frame := "FRM1" kind(u8) region(u16) consistency(u8) seq(u64) mono_ns(u64)
//!          counter(i64, i64::MIN = none) raw_len(u32) stored_len(u32)
//!          codec(u8) checksum[8] payload(stored_len)
//! ```
//!
//! `checksum` = first 8 bytes of SHA-256 over the frame header (with the
//! checksum zeroed) and the uncompressed payload. Frames are appended
//! sequentially; a reader reports a truncated tail explicitly.

use crate::region::Consistency;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 8] = b"STRAW001";
pub const VERSION: u16 = 1;
pub const FRAME_MAGIC: &[u8; 4] = b"FRM1";
pub const FRAME_HEADER_LEN: usize = 4 + 1 + 2 + 1 + 8 + 8 + 8 + 4 + 4 + 1 + 8;
pub const MAX_HEADER_JSON: usize = 1 << 20;
pub const MAX_FRAME_RAW: usize = 64 << 20;
pub const CODEC_NONE: u8 = 0;
pub const CODEC_ZSTD: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameKind {
    Snapshot = 1,
    /// Counter jumped by more than one between successive snapshots.
    /// `counter` holds the new value; payload is the previous counter (i64 LE).
    CounterGap = 2,
    /// Region could not be read; payload is a UTF-8 reason.
    Unavailable = 3,
    /// Sampling tick was late by more than one period; payload: lateness ns (u64 LE).
    Overrun = 4,
    /// Region unchanged since the previous snapshot (counter equal); no payload.
    Unchanged = 5,
    /// Recording ended normally; payload is a UTF-8 reason.
    End = 6,
}

impl FrameKind {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => FrameKind::Snapshot,
            2 => FrameKind::CounterGap,
            3 => FrameKind::Unavailable,
            4 => FrameKind::Overrun,
            5 => FrameKind::Unchanged,
            6 => FrameKind::End,
            _ => return None,
        })
    }
}

/// Region entry in the file header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionInfo {
    pub index: u16,
    pub id: String,
    pub mapping_name: String,
    /// Observed region size (bytes) at recorder start.
    pub observed_size: usize,
    /// Bytes captured per snapshot (min(observed, max_bytes)).
    pub captured_size: usize,
    pub counter: Option<crate::region::CounterSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawHeader {
    pub format: String,
    pub producer: String,
    pub schema_label: String,
    pub game_build: Option<String>,
    pub host_os: String,
    pub sample_rate_hz: u32,
    pub regions: Vec<RegionInfo>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub region: u16,
    pub consistency: Consistency,
    pub seq: u64,
    pub mono_ns: u64,
    pub counter: Option<i64>,
    pub payload: Vec<u8>,
}

fn frame_header(
    f: &Frame,
    raw_len: u32,
    stored_len: u32,
    codec: u8,
    sum: [u8; 8],
) -> [u8; FRAME_HEADER_LEN] {
    let mut b = [0u8; FRAME_HEADER_LEN];
    let mut o = 0;
    let mut put = |x: &[u8]| {
        b[o..o + x.len()].copy_from_slice(x);
        o += x.len();
    };
    put(FRAME_MAGIC);
    put(&[f.kind as u8]);
    put(&f.region.to_le_bytes());
    put(&[f.consistency as u8]);
    put(&f.seq.to_le_bytes());
    put(&f.mono_ns.to_le_bytes());
    put(&f.counter.unwrap_or(i64::MIN).to_le_bytes());
    put(&raw_len.to_le_bytes());
    put(&stored_len.to_le_bytes());
    put(&[codec]);
    put(&sum);
    b
}

fn checksum(f: &Frame, raw_len: u32, stored_len: u32, codec: u8) -> [u8; 8] {
    let mut h = Sha256::new();
    h.update(frame_header(f, raw_len, stored_len, codec, [0; 8]));
    h.update(&f.payload);
    let d = h.finalize();
    let mut s = [0u8; 8];
    s.copy_from_slice(&d[..8]);
    s
}

/// Streaming writer.
#[derive(Debug)]
pub struct RawWriter<W: Write> {
    w: W,
    bytes: u64,
    frames: u64,
    level: i32,
}

impl<W: Write> RawWriter<W> {
    pub fn new(mut w: W, header: &RawHeader, zstd_level: i32) -> io::Result<Self> {
        let json = serde_json::to_vec(header).map_err(io::Error::other)?;
        if json.len() > MAX_HEADER_JSON {
            return Err(io::Error::other("header too large"));
        }
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(json.len() as u32).to_le_bytes())?;
        w.write_all(&json)?;
        Ok(RawWriter {
            w,
            bytes: (8 + 2 + 4 + json.len()) as u64,
            frames: 0,
            level: zstd_level,
        })
    }

    pub fn write_frame(&mut self, f: &Frame) -> io::Result<()> {
        if f.payload.len() > MAX_FRAME_RAW {
            return Err(io::Error::other("frame payload too large"));
        }
        let (codec, stored) = if f.payload.len() >= 64 {
            (CODEC_ZSTD, zstd::bulk::compress(&f.payload, self.level)?)
        } else {
            (CODEC_NONE, f.payload.clone())
        };
        let raw_len = f.payload.len() as u32;
        let stored_len = stored.len() as u32;
        let sum = checksum(f, raw_len, stored_len, codec);
        self.w
            .write_all(&frame_header(f, raw_len, stored_len, codec, sum))?;
        self.w.write_all(&stored)?;
        self.bytes += (FRAME_HEADER_LEN + stored.len()) as u64;
        self.frames += 1;
        Ok(())
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes
    }

    pub fn frames_written(&self) -> u64 {
        self.frames
    }

    pub fn into_inner(mut self) -> io::Result<W> {
        self.w.flush()?;
        Ok(self.w)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadIssue {
    /// File ends inside a frame at this byte offset.
    TruncatedTail { offset: u64 },
    /// Checksum or structure invalid at this offset; reading stopped.
    Corrupt { offset: u64, detail: String },
}

#[derive(Debug)]
pub struct RawRecording {
    pub header: RawHeader,
    pub frames: Vec<Frame>,
    pub issue: Option<ReadIssue>,
}

/// Read and verify a raw recording held in memory. Frames before the first
/// problem are returned; the problem is reported, never skipped silently.
pub fn read_all(mut r: impl Read, max_bytes: u64) -> io::Result<RawRecording> {
    let mut data = Vec::new();
    r.by_ref().take(max_bytes + 1).read_to_end(&mut data)?;
    if data.len() as u64 > max_bytes {
        return Err(io::Error::other("recording exceeds size limit"));
    }
    if data.len() < 14 || &data[..8] != MAGIC {
        return Err(io::Error::other("not a raw recording (bad magic)"));
    }
    let ver = u16::from_le_bytes([data[8], data[9]]);
    if ver != VERSION {
        return Err(io::Error::other(format!(
            "unsupported raw format version {ver}"
        )));
    }
    let hl = u32::from_le_bytes([data[10], data[11], data[12], data[13]]) as usize;
    if hl > MAX_HEADER_JSON || 14 + hl > data.len() {
        return Err(io::Error::other("invalid header length"));
    }
    let header: RawHeader = serde_json::from_slice(&data[14..14 + hl]).map_err(io::Error::other)?;
    let mut off = 14 + hl;
    let mut frames = Vec::new();
    let mut issue = None;
    while off < data.len() {
        let corrupt = |d: &str| ReadIssue::Corrupt {
            offset: off as u64,
            detail: d.into(),
        };
        if data.len() - off < FRAME_HEADER_LEN {
            issue = Some(ReadIssue::TruncatedTail { offset: off as u64 });
            break;
        }
        let h = &data[off..off + FRAME_HEADER_LEN];
        if &h[..4] != FRAME_MAGIC {
            issue = Some(corrupt("bad frame magic"));
            break;
        }
        let u64_ = |o: usize| {
            let mut a = [0u8; 8];
            a.copy_from_slice(&h[o..o + 8]);
            u64::from_le_bytes(a)
        };
        let u32_ = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
        let (Some(kind), Some(consistency)) =
            (FrameKind::from_u8(h[4]), Consistency::from_u8(h[7]))
        else {
            issue = Some(corrupt("invalid kind or consistency"));
            break;
        };
        let region = u16::from_le_bytes([h[5], h[6]]);
        let seq = u64_(8);
        let mono_ns = u64_(16);
        let counter = u64_(24) as i64;
        let raw_len = u32_(32);
        let stored_len = u32_(36);
        let codec = h[40];
        let mut sum = [0u8; 8];
        sum.copy_from_slice(&h[41..49]);
        if raw_len as usize > MAX_FRAME_RAW {
            issue = Some(corrupt("frame too large"));
            break;
        }
        let start = off + FRAME_HEADER_LEN;
        if data.len() - start < stored_len as usize {
            issue = Some(ReadIssue::TruncatedTail { offset: off as u64 });
            break;
        }
        let stored = &data[start..start + stored_len as usize];
        let payload = match codec {
            CODEC_NONE => stored.to_vec(),
            CODEC_ZSTD => match zstd::bulk::decompress(stored, raw_len as usize) {
                Ok(p) => p,
                Err(_) => {
                    issue = Some(corrupt("decompression failed"));
                    break;
                }
            },
            _ => {
                issue = Some(corrupt("unknown codec"));
                break;
            }
        };
        let f = Frame {
            kind,
            region,
            consistency,
            seq,
            mono_ns,
            counter: (counter != i64::MIN).then_some(counter),
            payload,
        };
        if f.payload.len() != raw_len as usize || checksum(&f, raw_len, stored_len, codec) != sum {
            issue = Some(corrupt("checksum mismatch"));
            break;
        }
        frames.push(f);
        off = start + stored_len as usize;
    }
    Ok(RawRecording {
        header,
        frames,
        issue,
    })
}
