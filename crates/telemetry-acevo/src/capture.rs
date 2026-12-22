//! Concurrent raw recorder (ADR-0013, ADR-0014 §9): an acquisition sink
//! that hands frames to a writer thread through a bounded queue. A slow or
//! failing disk never blocks acquisition; observations that could not be
//! stored are counted and written as `RecorderGap` frames.

use crate::acquire::{ObsKind, ObsSink, Observation, RegionCfg};
use crate::raw::{Frame, FrameKind, RawHeader, RawWriter, RegionInfo};
use crate::region::Consistency;
use serde::Serialize;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// What is stored per observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    /// Every observation as a full snapshot (discovery).
    Unchecked,
    /// Observations identical to the previous one of the region as
    /// `Unchanged` frames (exact byte comparison; lossless).
    Dedup,
}

impl CaptureMode {
    pub fn as_str(self) -> &'static str {
        match self {
            CaptureMode::Unchecked => "unchecked",
            CaptureMode::Dedup => "dedup",
        }
    }
}

/// Longest [`Recorder::close`] waits for a writer that makes no progress.
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
/// Longest [`Recorder::close`] waits in total for a writer that is still
/// draining its queue.
pub const CLOSE_HARD_LIMIT: Duration = Duration::from_secs(30);

/// Free bytes of the target file system, if known.
pub type FreeSpace = Box<dyn Fn() -> Option<u64> + Send>;

pub struct RecordOptions {
    pub mode: CaptureMode,
    /// Stop recording at this file size.
    pub max_bytes: u64,
    /// Stop recording when the file system has less free space than this.
    pub min_free_bytes: u64,
    pub free_space: Option<FreeSpace>,
    /// Frames buffered between acquisition and the writer.
    pub queue_frames: usize,
    pub zstd_level: i32,
}

impl std::fmt::Debug for RecordOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordOptions")
            .field("mode", &self.mode)
            .field("max_bytes", &self.max_bytes)
            .field("min_free_bytes", &self.min_free_bytes)
            .field("queue_frames", &self.queue_frames)
            .finish_non_exhaustive()
    }
}

impl Default for RecordOptions {
    fn default() -> Self {
        RecordOptions {
            mode: CaptureMode::Dedup,
            max_bytes: 4 << 30,
            min_free_bytes: 2 << 30,
            free_space: None,
            queue_frames: 2048,
            zstd_level: 1,
        }
    }
}

/// State shared between the sink, the writer and diagnostics.
#[derive(Debug, Default)]
pub struct RecordShared {
    pub frames: AtomicU64,
    pub bytes: AtomicU64,
    /// Observations acquired but not stored.
    pub lost: AtomicU64,
    pub gaps: AtomicU64,
    pub queue_depth: AtomicUsize,
    pub queue_high_water: AtomicUsize,
    stopped: AtomicBool,
    reason: Mutex<String>,
}

impl RecordShared {
    fn stop(&self, why: &str) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            *self.reason.lock().unwrap_or_else(|e| e.into_inner()) = why.to_string();
        }
    }

    /// `on` or `stopped: <reason>`.
    pub fn status(&self) -> String {
        if self.stopped.load(Ordering::SeqCst) {
            format!(
                "stopped: {}",
                self.reason.lock().unwrap_or_else(|e| e.into_inner())
            )
        } else {
            "on".into()
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "status": self.status(),
            "frames": self.frames.load(Ordering::Relaxed),
            "bytes": self.bytes.load(Ordering::Relaxed),
            "lost_observations": self.lost.load(Ordering::Relaxed),
            "recorder_gaps": self.gaps.load(Ordering::Relaxed),
            "queue_depth": self.queue_depth.load(Ordering::Relaxed),
            "queue_high_water": self.queue_high_water.load(Ordering::Relaxed),
        })
    }
}

enum Msg {
    Frame(Frame),
    End(String, u64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RecordSummary {
    pub frames: u64,
    pub bytes: u64,
    pub lost_observations: u64,
    pub recorder_gaps: u64,
    pub queue_high_water: usize,
    pub status: String,
}

/// The recorder: an [`ObsSink`] plus its writer thread.
pub struct Recorder {
    tx: Option<SyncSender<Msg>>,
    shared: Arc<RecordShared>,
    mode: CaptureMode,
    /// Lost since the last stored frame: count, first and last capture time.
    pending: Option<(u64, u64, u64)>,
    join: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("status", &self.shared.status())
            .finish_non_exhaustive()
    }
}

/// Header of a version-2 recording for the given regions (sizes are
/// reported by `RegionOpened` frames).
pub fn header_for(
    regions: &[RegionCfg],
    rate_hz: u32,
    mode: CaptureMode,
    schema_label: &str,
    abi: Option<&str>,
) -> RawHeader {
    RawHeader {
        format: "simtel-raw-2".into(),
        producer: format!("telemetry-acevo {}", env!("CARGO_PKG_VERSION")),
        schema_label: schema_label.to_string(),
        game_build: None,
        host_os: std::env::consts::OS.into(),
        sample_rate_hz: rate_hz,
        regions: regions
            .iter()
            .enumerate()
            .map(|(i, r)| RegionInfo {
                index: i as u16,
                id: r.id.clone(),
                mapping_name: r.mapping_name.clone(),
                observed_size: 0,
                captured_size: 0,
                counter: r.counter,
            })
            .collect(),
        notes: vec![
            "raw bytes of polled observations; producer updates between polls are not contained"
                .into(),
            "regions are observed independently, not simultaneously".into(),
            "a stable counter is not proof of an atomic producer write".into(),
        ],
        capture_mode: Some(mode.as_str().into()),
        compat: None,
        abi: abi.map(str::to_string),
    }
}

impl Recorder {
    /// Write the header and start the writer thread.
    pub fn start<W: Write + Send + 'static>(
        out: W,
        header: &RawHeader,
        opts: RecordOptions,
    ) -> io::Result<Recorder> {
        if opts.queue_frames == 0 || opts.queue_frames > 1 << 16 {
            return Err(io::Error::other("queue_frames out of range"));
        }
        let w = RawWriter::new(out, header, opts.zstd_level)?;
        let (tx, rx) = sync_channel::<Msg>(opts.queue_frames);
        let shared = Arc::new(RecordShared::default());
        let sh = shared.clone();
        let mode = opts.mode;
        let join = std::thread::Builder::new()
            .name("simtel-rawrec".into())
            .spawn(move || writer(w, rx, &sh, opts))?;
        Ok(Recorder {
            tx: Some(tx),
            shared,
            mode,
            pending: None,
            join: Some(join),
        })
    }

    pub fn shared(&self) -> Arc<RecordShared> {
        self.shared.clone()
    }

    fn send(&mut self, m: Msg) -> bool {
        let Some(tx) = &self.tx else { return false };
        // Count before sending: the writer may take the frame at once.
        let d = self.shared.queue_depth.fetch_add(1, Ordering::SeqCst) + 1;
        match tx.try_send(m) {
            Ok(()) => {
                self.shared.queue_high_water.fetch_max(d, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Full(_)) => {
                self.shared.queue_depth.fetch_sub(1, Ordering::SeqCst);
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                self.shared.queue_depth.fetch_sub(1, Ordering::SeqCst);
                // the writer stopped (limit or error); its reason is set
                self.shared.stop("writer ended");
                self.tx = None;
                false
            }
        }
    }

    fn push(&mut self, f: Frame) {
        if self.shared.is_stopped() {
            return;
        }
        let t = f.mono_ns;
        if let Some((n, first, last)) = self.pending {
            let mut p = Vec::with_capacity(24);
            p.extend_from_slice(&n.to_le_bytes());
            p.extend_from_slice(&first.to_le_bytes());
            p.extend_from_slice(&last.to_le_bytes());
            let gap = Frame {
                kind: FrameKind::RecorderGap,
                region: u16::MAX,
                consistency: Consistency::Unchecked,
                seq: 0,
                mono_ns: t,
                counter: None,
                payload: p,
            };
            if self.send(Msg::Frame(gap)) {
                self.shared.gaps.fetch_add(1, Ordering::Relaxed);
                self.pending = None;
            }
        }
        if self.pending.is_none() && self.send(Msg::Frame(f)) {
            return;
        }
        self.shared.lost.fetch_add(1, Ordering::Relaxed);
        self.pending = Some(match self.pending {
            Some((n, first, _)) => (n + 1, first, t),
            None => (1, t, t),
        });
    }

    /// Stop the writer and wait for it while it makes progress
    /// ([`CLOSE_TIMEOUT`] without progress, [`CLOSE_HARD_LIMIT`] in total).
    pub fn close(mut self) -> RecordSummary {
        self.shutdown("stopped", 0);
        self.summary()
    }

    /// End the recording. Bounded by progress: a writer that is still
    /// writing is waited for (at most [`CLOSE_HARD_LIMIT`]); a writer that
    /// made no progress for [`CLOSE_TIMEOUT`] is stuck in a stalled disk
    /// call and is left behind (its thread ends when the call returns).
    /// The status says which.
    fn shutdown(&mut self, reason: &str, mono_ns: u64) {
        let start = std::time::Instant::now();
        let mut seen = self.shared.frames.load(Ordering::Relaxed);
        let mut last_progress = start;
        // `true` while waiting may go on
        let mut alive = |shared: &RecordShared| {
            let now = std::time::Instant::now();
            let f = shared.frames.load(Ordering::Relaxed);
            if f != seen {
                seen = f;
                last_progress = now;
            }
            now.duration_since(last_progress) < CLOSE_TIMEOUT
                && now.duration_since(start) < CLOSE_HARD_LIMIT
        };
        if let Some(tx) = self.tx.take() {
            let mut msg = Msg::End(reason.to_string(), mono_ns);
            loop {
                match tx.try_send(msg) {
                    Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                    Err(TrySendError::Full(m)) => {
                        if !alive(&self.shared) {
                            break;
                        }
                        msg = m;
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            // Dropping the sender ends a writer that drains the queue later.
        }
        if let Some(j) = self.join.take() {
            while !self.shared.is_stopped() && alive(&self.shared) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if self.shared.is_stopped() {
                let _ = j.join();
            } else {
                self.shared.stop(
                    "the writer did not finish in time (stalled disk); the file has no End frame",
                );
            }
        }
    }

    pub fn summary(&self) -> RecordSummary {
        RecordSummary {
            frames: self.shared.frames.load(Ordering::Relaxed),
            bytes: self.shared.bytes.load(Ordering::Relaxed),
            lost_observations: self.shared.lost.load(Ordering::Relaxed),
            recorder_gaps: self.shared.gaps.load(Ordering::Relaxed),
            queue_high_water: self.shared.queue_high_water.load(Ordering::Relaxed),
            status: self.shared.status(),
        }
    }
}

impl ObsSink for Recorder {
    fn observe(&mut self, o: &Observation<'_>) {
        let region = o.region.map_or(u16::MAX, |r| r as u16);
        let base = |kind, consistency, counter, payload| Frame {
            kind,
            region,
            consistency,
            seq: 0,
            mono_ns: o.mono_ns,
            counter,
            payload,
        };
        let f = match o.kind {
            ObsKind::Opened { observed, captured } => {
                let mut p = Vec::with_capacity(16);
                p.extend_from_slice(&(observed as u64).to_le_bytes());
                p.extend_from_slice(&(captured as u64).to_le_bytes());
                base(FrameKind::RegionOpened, Consistency::Unchecked, None, p)
            }
            ObsKind::Data {
                bytes,
                changed,
                consistency,
                counter,
            } => {
                if changed || self.mode == CaptureMode::Unchecked {
                    base(FrameKind::Snapshot, consistency, counter, bytes.to_vec())
                } else {
                    base(FrameKind::Unchanged, consistency, counter, Vec::new())
                }
            }
            ObsKind::Unavailable { reason } => base(
                FrameKind::Unavailable,
                Consistency::Unchecked,
                None,
                reason.as_bytes().to_vec(),
            ),
            ObsKind::Overrun { late_ns } => base(
                FrameKind::Overrun,
                Consistency::Unchecked,
                None,
                late_ns.to_le_bytes().to_vec(),
            ),
        };
        self.push(f);
    }

    fn finish(&mut self, reason: &str, mono_ns: u64) {
        self.shutdown(reason, mono_ns);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown("dropped", 0);
    }
}

fn writer<W: Write>(
    mut w: RawWriter<W>,
    rx: Receiver<Msg>,
    sh: &RecordShared,
    opts: RecordOptions,
) {
    let mut seq = 0u64;
    let mut last_ns = 0u64;
    let mut since_check = 0u32;
    let mut flushed = std::time::Instant::now();
    let end = |w: &mut RawWriter<W>, seq: u64, t: u64, why: &str| {
        let f = Frame {
            kind: FrameKind::End,
            region: u16::MAX,
            consistency: Consistency::Unchecked,
            seq,
            mono_ns: t,
            counter: None,
            payload: why.as_bytes().to_vec(),
        };
        let r = w.write_frame(&f).and_then(|()| w.flush());
        sh.frames.store(w.frames_written(), Ordering::Relaxed);
        sh.bytes.store(w.bytes_written(), Ordering::Relaxed);
        r
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Msg::Frame(mut f)) => {
                sh.queue_depth.fetch_sub(1, Ordering::SeqCst);
                f.seq = seq;
                seq += 1;
                last_ns = f.mono_ns;
                if let Err(e) = w.write_frame(&f) {
                    sh.stop(&format!("write error ({:?})", e.kind()));
                    return;
                }
                sh.frames.store(w.frames_written(), Ordering::Relaxed);
                sh.bytes.store(w.bytes_written(), Ordering::Relaxed);
                if w.bytes_written() >= opts.max_bytes {
                    let _ = end(&mut w, seq, last_ns, "byte limit");
                    sh.stop("size limit reached");
                    return;
                }
                // bound what a crash can lose to about one second
                if flushed.elapsed() >= Duration::from_secs(1) {
                    flushed = std::time::Instant::now();
                    if let Err(e) = w.flush() {
                        sh.stop(&format!("write error ({:?})", e.kind()));
                        return;
                    }
                }
                since_check += 1;
                if since_check >= 512 {
                    since_check = 0;
                    if let Some(free) = opts.free_space.as_ref().and_then(|f| f())
                        && free < opts.min_free_bytes
                    {
                        let _ = end(&mut w, seq, last_ns, "free space floor");
                        sh.stop("free disk space below the floor");
                        return;
                    }
                }
            }
            Ok(Msg::End(why, t)) => {
                let t = if t == 0 { last_ns } else { t };
                match end(&mut w, seq, t, &why) {
                    Ok(()) => sh.stop(&format!("ended ({why})")),
                    Err(e) => sh.stop(&format!("write error ({:?})", e.kind())),
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                // bound what a crash can lose
                if let Err(e) = w.flush() {
                    sh.stop(&format!("write error ({:?})", e.kind()));
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = end(&mut w, seq, last_ns, "recorder dropped");
                sh.stop("ended (recorder dropped)");
                return;
            }
        }
    }
}
