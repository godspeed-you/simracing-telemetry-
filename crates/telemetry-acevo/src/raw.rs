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
//!
//! Two versions share this container (ADR-0013). Version 1 (v0.0.1 to
//! v0.0.3) has the frame kinds 1..=6. Version 2 adds `RegionOpened` and
//! `RecorderGap` and defines `Unchanged` as "bytes identical to the
//! previous snapshot of the region". Both are readable; version 2 is
//! written.

use crate::region::Consistency;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 8] = b"STRAW001";
/// Version written by this build.
pub const VERSION: u16 = 2;
/// Oldest version still read.
pub const VERSION_1: u16 = 1;
/// Largest stored (possibly compressed) frame accepted by a reader.
pub const MAX_FRAME_STORED: usize = MAX_FRAME_RAW + (MAX_FRAME_RAW >> 7) + 1024;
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
    /// No payload. Version 1: counter equal to the previous snapshot.
    /// Version 2: captured bytes identical to the previous `Snapshot` of
    /// this region in the file (exact comparison).
    Unchanged = 5,
    /// Recording ended normally; payload is a UTF-8 reason.
    End = 6,
    /// Version 2: a region became readable (first open or reopen).
    /// Payload: observed size, captured size (two u64 LE).
    RegionOpened = 7,
    /// Version 2: acquired observations that were not stored. `region` is
    /// the region index or `u16::MAX` for all. Payload: lost count, capture
    /// time of the first and of the last lost observation (three u64 LE).
    RecorderGap = 8,
}

impl FrameKind {
    /// Kinds 7 and 8 exist in version 2 only.
    fn from_u8(v: u8, version: u16) -> Option<Self> {
        Some(match v {
            1 => FrameKind::Snapshot,
            2 => FrameKind::CounterGap,
            3 => FrameKind::Unavailable,
            4 => FrameKind::Overrun,
            5 => FrameKind::Unchanged,
            6 => FrameKind::End,
            7 if version >= 2 => FrameKind::RegionOpened,
            8 if version >= 2 => FrameKind::RecorderGap,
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
    /// Version 2: `unchecked` (every observation stored) or `dedup`
    /// (identical observations stored as `Unchanged`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_mode: Option<String>,
    /// Version 2: compatibility result at start (ADR-0012), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat: Option<String>,
    /// Version 2: ledger id the recorder was built with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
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
    version: u16,
}

impl<W: Write> RawWriter<W> {
    /// A version-2 writer.
    pub fn new(w: W, header: &RawHeader, zstd_level: i32) -> io::Result<Self> {
        Self::with_version(w, header, zstd_level, VERSION)
    }

    /// Write an explicit format version. Version 1 is kept for the
    /// discovery recorder of v0.0.3 (`recorder::record`) and for
    /// backward-reading tests; kinds 7 and 8 are refused in it.
    pub fn with_version(
        mut w: W,
        header: &RawHeader,
        zstd_level: i32,
        version: u16,
    ) -> io::Result<Self> {
        if version != VERSION && version != VERSION_1 {
            return Err(io::Error::other("unsupported raw format version"));
        }
        let json = serde_json::to_vec(header).map_err(io::Error::other)?;
        if json.len() > MAX_HEADER_JSON {
            return Err(io::Error::other("header too large"));
        }
        w.write_all(MAGIC)?;
        w.write_all(&version.to_le_bytes())?;
        w.write_all(&(json.len() as u32).to_le_bytes())?;
        w.write_all(&json)?;
        Ok(RawWriter {
            w,
            bytes: (8 + 2 + 4 + json.len()) as u64,
            frames: 0,
            level: zstd_level,
            version,
        })
    }

    pub fn write_frame(&mut self, f: &Frame) -> io::Result<()> {
        if f.payload.len() > MAX_FRAME_RAW {
            return Err(io::Error::other("frame payload too large"));
        }
        if self.version < 2 && matches!(f.kind, FrameKind::RegionOpened | FrameKind::RecorderGap) {
            return Err(io::Error::other("frame kind needs format version 2"));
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

    pub fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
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
    /// Format version of the file (1 or 2).
    pub version: u16,
    pub header: RawHeader,
    pub frames: Vec<Frame>,
    pub issue: Option<ReadIssue>,
}

impl RawRecording {
    /// Whether the recording ends with an `End` frame and has no issue.
    pub fn is_complete(&self) -> bool {
        self.issue.is_none() && self.frames.last().is_some_and(|f| f.kind == FrameKind::End)
    }
}

/// Fill `buf`; `Ok(n < buf.len())` means the input ended after `n` bytes.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Streaming, verifying reader: one frame in memory at a time. Allocation
/// is bounded by the header and frame limits whatever the input says.
#[derive(Debug)]
pub struct RawReader<R: Read> {
    r: R,
    version: u16,
    header: RawHeader,
    offset: u64,
    done: bool,
    stored: Vec<u8>,
}

impl<R: Read> RawReader<R> {
    /// Read and check the file prefix and header.
    pub fn new(mut r: R) -> io::Result<Self> {
        let mut pre = [0u8; 14];
        if read_full(&mut r, &mut pre)? < 14 || &pre[..8] != MAGIC {
            return Err(io::Error::other("not a raw recording (bad magic)"));
        }
        let version = u16::from_le_bytes([pre[8], pre[9]]);
        if version != VERSION && version != VERSION_1 {
            return Err(io::Error::other(format!(
                "unsupported raw format version {version}"
            )));
        }
        let hl = u32::from_le_bytes([pre[10], pre[11], pre[12], pre[13]]) as usize;
        if hl > MAX_HEADER_JSON {
            return Err(io::Error::other("invalid header length"));
        }
        let mut json = vec![0u8; hl];
        if read_full(&mut r, &mut json)? < hl {
            return Err(io::Error::other("invalid header length"));
        }
        let header: RawHeader = serde_json::from_slice(&json).map_err(io::Error::other)?;
        if header.regions.len() > 16 {
            return Err(io::Error::other("too many regions in header"));
        }
        Ok(RawReader {
            r,
            version,
            header,
            offset: (14 + hl) as u64,
            done: false,
            stored: Vec::new(),
        })
    }

    pub fn version(&self) -> u16 {
        self.version
    }

    pub fn header(&self) -> &RawHeader {
        &self.header
    }

    /// Byte offset of the next frame.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// The next verified frame; `Ok(None)` at a clean end of input. After
    /// an issue (or an I/O error) the reader yields nothing further.
    pub fn next_frame(&mut self) -> io::Result<Result<Option<Frame>, ReadIssue>> {
        if self.done {
            return Ok(Ok(None));
        }
        let off = self.offset;
        let corrupt = |d: &str| ReadIssue::Corrupt {
            offset: off,
            detail: d.into(),
        };
        let mut h = [0u8; FRAME_HEADER_LEN];
        let n = read_full(&mut self.r, &mut h).inspect_err(|_| self.done = true)?;
        if n == 0 {
            self.done = true;
            return Ok(Ok(None));
        }
        self.done = true; // cleared again on success
        if n < FRAME_HEADER_LEN {
            return Ok(Err(ReadIssue::TruncatedTail { offset: off }));
        }
        if &h[..4] != FRAME_MAGIC {
            return Ok(Err(corrupt("bad frame magic")));
        }
        let u64_ = |o: usize| {
            let mut a = [0u8; 8];
            a.copy_from_slice(&h[o..o + 8]);
            u64::from_le_bytes(a)
        };
        let u32_ = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
        let (Some(kind), Some(consistency)) = (
            FrameKind::from_u8(h[4], self.version),
            Consistency::from_u8(h[7]),
        ) else {
            return Ok(Err(corrupt("invalid kind or consistency")));
        };
        let region = u16::from_le_bytes([h[5], h[6]]);
        let seq = u64_(8);
        let mono_ns = u64_(16);
        let counter = u64_(24) as i64;
        let raw_len = u32_(32) as usize;
        let stored_len = u32_(36) as usize;
        let codec = h[40];
        let mut sum = [0u8; 8];
        sum.copy_from_slice(&h[41..49]);
        if raw_len > MAX_FRAME_RAW || stored_len > MAX_FRAME_STORED {
            return Ok(Err(corrupt("frame too large")));
        }
        self.stored.clear();
        self.stored.resize(stored_len, 0);
        if read_full(&mut self.r, &mut self.stored)? < stored_len {
            return Ok(Err(ReadIssue::TruncatedTail { offset: off }));
        }
        let payload = match codec {
            CODEC_NONE => self.stored.clone(),
            CODEC_ZSTD => match zstd::bulk::decompress(&self.stored, raw_len) {
                Ok(p) => p,
                Err(_) => return Ok(Err(corrupt("decompression failed"))),
            },
            _ => return Ok(Err(corrupt("unknown codec"))),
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
        if f.payload.len() != raw_len
            || checksum(&f, raw_len as u32, stored_len as u32, codec) != sum
        {
            return Ok(Err(corrupt("checksum mismatch")));
        }
        self.offset = off + (FRAME_HEADER_LEN + stored_len) as u64;
        self.done = false;
        Ok(Ok(Some(f)))
    }
}

/// Read and verify a whole recording into memory (small files and tests;
/// tools use [`RawReader`]). Frames before the first problem are returned;
/// the problem is reported, never skipped silently. Input beyond
/// `max_bytes` is refused.
pub fn read_all(r: impl Read, max_bytes: u64) -> io::Result<RawRecording> {
    /// Fails once more than the limit was consumed.
    struct Limited<R> {
        r: R,
        left: u64,
    }
    impl<R: Read> Read for Limited<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.r.read(buf)?;
            if n as u64 > self.left {
                return Err(io::Error::other("recording exceeds size limit"));
            }
            self.left -= n as u64;
            Ok(n)
        }
    }
    let mut rd = RawReader::new(Limited { r, left: max_bytes })?;
    let mut frames = Vec::new();
    let mut issue = None;
    loop {
        match rd.next_frame()? {
            Ok(Some(f)) => frames.push(f),
            Ok(None) => break,
            Err(i) => {
                issue = Some(i);
                break;
            }
        }
    }
    Ok(RawRecording {
        version: rd.version(),
        header: rd.header().clone(),
        frames,
        issue,
    })
}
