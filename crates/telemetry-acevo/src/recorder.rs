//! Bounded raw snapshot recorder.
//!
//! Samples every configured region at a fixed rate. Each region gets one
//! frame per tick: `Snapshot`, `Unchanged` (counter equal to the previous
//! snapshot), `CounterGap` (counter advanced by more than one; emitted in
//! addition to the snapshot), or `Unavailable`. Late ticks produce an
//! `Overrun` frame. Recording stops at the configured frame/byte/tick limits
//! or when `stop` is set, and always ends with an `End` frame. Nothing is
//! dropped silently: every missed or uncertain observation is a frame.

use crate::raw::{Frame, FrameKind, RawHeader, RawWriter, RegionInfo};
use crate::region::{Consistency, RecorderConfig, RegionSource, snapshot};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct RecordLimits {
    pub rate_hz: u32,
    pub max_ticks: Option<u64>,
    pub max_bytes: u64,
    pub max_frames: u64,
    pub retries: u32,
    pub zstd_level: i32,
}

impl Default for RecordLimits {
    fn default() -> Self {
        RecordLimits {
            rate_hz: 100,
            max_ticks: None,
            max_bytes: 1 << 30,
            max_frames: 50_000_000,
            retries: 3,
            zstd_level: 1,
        }
    }
}

/// Time source and sleep for the recorder loop (mockable).
pub trait Ticker {
    fn now_ns(&self) -> u64;
    fn sleep_until(&mut self, t_ns: u64);
}

#[derive(Debug)]
pub struct RealTicker(Instant);

impl RealTicker {
    pub fn new() -> Self {
        RealTicker(Instant::now())
    }
}

impl Default for RealTicker {
    fn default() -> Self {
        Self::new()
    }
}

impl Ticker for RealTicker {
    fn now_ns(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
    fn sleep_until(&mut self, t: u64) {
        let now = self.now_ns();
        if t > now {
            std::thread::sleep(Duration::from_nanos(t - now));
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct RecordSummary {
    pub ticks: u64,
    pub snapshots: u64,
    pub unchanged: u64,
    pub counter_gaps: u64,
    pub inconsistent: u64,
    pub unavailable: u64,
    pub overruns: u64,
    pub frames: u64,
    pub bytes: u64,
    pub end_reason: String,
}

/// A region to record: its spec index and source.
pub struct Region<'a> {
    pub source: &'a dyn RegionSource,
}

impl std::fmt::Debug for Region<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Region")
            .field("size", &self.source.size())
            .finish()
    }
}

/// Record until a limit is hit or `stop` is set.
pub fn record<W: Write>(
    out: W,
    cfg: &RecorderConfig,
    sources: &[Region<'_>],
    limits: &RecordLimits,
    ticker: &mut dyn Ticker,
    stop: &AtomicBool,
) -> io::Result<(W, RecordSummary)> {
    cfg.validate().map_err(io::Error::other)?;
    if sources.len() != cfg.regions.len() {
        return Err(io::Error::other(
            "one source per configured region required",
        ));
    }
    if limits.rate_hz == 0 || limits.rate_hz > 10_000 {
        return Err(io::Error::other("rate must be 1..=10000 Hz"));
    }
    let infos: Vec<RegionInfo> = cfg
        .regions
        .iter()
        .zip(sources)
        .enumerate()
        .map(|(i, (spec, src))| {
            let observed = src.source.size();
            RegionInfo {
                index: i as u16,
                id: spec.id.clone(),
                mapping_name: spec.mapping_name.clone(),
                observed_size: observed,
                captured_size: observed.min(spec.max_bytes),
                counter: spec.counter,
            }
        })
        .collect();
    let header = RawHeader {
        format: "simtel-raw-1".into(),
        producer: format!("telemetry-acevo {}", env!("CARGO_PKG_VERSION")),
        schema_label: cfg.schema_label.clone(),
        game_build: cfg.game_build.clone(),
        host_os: std::env::consts::OS.into(),
        sample_rate_hz: limits.rate_hz,
        regions: infos.clone(),
        notes: vec![
            "raw bytes only; no decoding; ABI unverified (docs/ACEVO-ABI.md)".into(),
            "consistency is judged from a caller-configured counter only".into(),
        ],
        capture_mode: None,
        compat: None,
        abi: None,
    };
    // The discovery recorder of v0.0.3: format version 1, unchanged.
    let mut w = RawWriter::with_version(out, &header, limits.zstd_level, crate::raw::VERSION_1)?;
    let mut sum = RecordSummary::default();
    let period = 1_000_000_000u64 / u64::from(limits.rate_hz);
    let mut bufs: Vec<Vec<u8>> = infos.iter().map(|i| vec![0u8; i.captured_size]).collect();
    let mut last_counter: Vec<Option<i64>> = vec![None; infos.len()];
    let mut seq = 0u64;
    let start = ticker.now_ns();
    let mut next = start;
    let push = |w: &mut RawWriter<W>, sum: &mut RecordSummary, f: Frame| -> io::Result<()> {
        w.write_frame(&f)?;
        sum.frames = w.frames_written();
        sum.bytes = w.bytes_written();
        Ok(())
    };
    let end_reason = loop {
        if stop.load(Ordering::Relaxed) {
            break "stopped";
        }
        if limits.max_ticks.is_some_and(|m| sum.ticks >= m) {
            break "tick limit";
        }
        if sum.bytes >= limits.max_bytes {
            break "byte limit";
        }
        if sum.frames >= limits.max_frames {
            break "frame limit";
        }
        ticker.sleep_until(next);
        let now = ticker.now_ns();
        if now > next + period {
            sum.overruns += 1;
            let f = Frame {
                kind: FrameKind::Overrun,
                region: u16::MAX,
                consistency: Consistency::Unchecked,
                seq,
                mono_ns: now,
                counter: None,
                payload: (now - next).to_le_bytes().to_vec(),
            };
            seq += 1;
            push(&mut w, &mut sum, f)?;
            // Resynchronize instead of bursting to catch up.
            next = now;
        }
        sum.ticks += 1;
        for (i, (spec, src)) in cfg.regions.iter().zip(sources).enumerate() {
            let t = ticker.now_ns();
            let buf = &mut bufs[i];
            let frame = match snapshot(src.source, spec.counter.as_ref(), buf, limits.retries) {
                Err(e) => {
                    sum.unavailable += 1;
                    Frame {
                        kind: FrameKind::Unavailable,
                        region: i as u16,
                        consistency: Consistency::Unchecked,
                        seq,
                        mono_ns: t,
                        counter: None,
                        payload: e.to_string().into_bytes(),
                    }
                }
                Ok((cons, counter, _attempts)) => {
                    if cons == Consistency::Inconsistent {
                        sum.inconsistent += 1;
                    }
                    let prev = last_counter[i];
                    if let (Some(p), Some(c)) = (prev, counter)
                        && c == p
                        && cons == Consistency::CounterStable
                    {
                        sum.unchanged += 1;
                        Frame {
                            kind: FrameKind::Unchanged,
                            region: i as u16,
                            consistency: cons,
                            seq,
                            mono_ns: t,
                            counter,
                            payload: Vec::new(),
                        }
                    } else {
                        if let (Some(p), Some(c)) = (prev, counter)
                            && c.wrapping_sub(p) > 1
                        {
                            sum.counter_gaps += 1;
                            let g = Frame {
                                kind: FrameKind::CounterGap,
                                region: i as u16,
                                consistency: cons,
                                seq,
                                mono_ns: t,
                                counter,
                                payload: p.to_le_bytes().to_vec(),
                            };
                            seq += 1;
                            push(&mut w, &mut sum, g)?;
                        }
                        if cons != Consistency::Inconsistent {
                            last_counter[i] = counter;
                        }
                        sum.snapshots += 1;
                        Frame {
                            kind: FrameKind::Snapshot,
                            region: i as u16,
                            consistency: cons,
                            seq,
                            mono_ns: t,
                            counter,
                            payload: buf.clone(),
                        }
                    }
                }
            };
            seq += 1;
            push(&mut w, &mut sum, frame)?;
        }
        next += period;
    };
    sum.end_reason = end_reason.into();
    let f = Frame {
        kind: FrameKind::End,
        region: u16::MAX,
        consistency: Consistency::Unchecked,
        seq,
        mono_ns: ticker.now_ns(),
        counter: None,
        payload: end_reason.as_bytes().to_vec(),
    };
    push(&mut w, &mut sum, f)?;
    let inner = w.into_inner()?;
    Ok((inner, sum))
}
