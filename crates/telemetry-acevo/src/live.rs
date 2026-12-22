//! Live native source (ADR-0014): acquisition thread, inline decoding and
//! a bounded event queue behind the [`TelemetrySource`] contract.
//!
//! The source starts before the simulator, waits for it, follows its
//! restarts and never produces a value the regions did not contain.

use crate::abi::RegionId;
use crate::acquire::{
    AcquireConfig, AcquireShared, ObsKind, ObsSink, Observation, RegionProvider, run,
};
use crate::capture::{RecordShared, Recorder};
use crate::decode::{DECODER_VERSION, DecodeOptions, DecodeStats, Decoder, Event, Obs};
use crate::recorder::Ticker;
use crate::region::Consistency;
use crate::session::session_meta;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use telemetry_core::hash::sha256_hex;
use telemetry_core::session::SessionId;
use telemetry_core::source::{
    EndReason, GapReason, LiveProbe, LiveSource, LiveState, LiveStatus, SourceError, SourceEvent,
    SourceMode, StreamHeader, TelemetrySource,
};

pub const SOURCE_KIND: &str = "acevo";
/// Default number of events buffered between acquisition and the consumer.
pub const EVENT_QUEUE: usize = 4096;
/// Control events (headers, state) kept for retry when the queue is full.
const OUTBOX: usize = 64;
/// How long the acquisition thread waits to deliver its last events.
const END_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub struct LiveOptions {
    pub acquire: AcquireConfig,
    pub decode: DecodeOptions,
    /// The regions come from a synthetic producer (tests, development).
    pub synthetic: bool,
    /// Events buffered between acquisition and the consumer.
    pub event_queue: usize,
}

#[derive(Debug)]
struct ProbeInner {
    status: LiveStatus,
    stats: DecodeStats,
}

/// Shared view of the source.
#[derive(Debug)]
pub struct Probe {
    inner: Mutex<ProbeInner>,
    acquire: Arc<AcquireShared>,
    record: Option<Arc<RecordShared>>,
    dropped_events: AtomicU64,
    dropped_samples: AtomicU64,
    overflow_gaps: AtomicU64,
    rate_hz: u32,
    event_queue: usize,
}

impl LiveProbe for Probe {
    fn status(&self) -> LiveStatus {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone();
        s.recording = match &self.record {
            Some(r) => r.status(),
            None => "off".into(),
        };
        s
    }

    fn diagnostics(&self) -> serde_json::Value {
        let (status, stats) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (g.status.clone(), g.stats.clone())
        };
        serde_json::json!({
            "kind": status.kind,
            "state": status.state,
            "detail": status.detail,
            "compat": status.compat,
            "abi": status.abi,
            "decoder": status.decoder,
            "synthetic": status.synthetic,
            "requested_hz": self.rate_hz,
            "acquisition": self.acquire.snapshot(),
            "decode": stats,
            "event_queue": {
                "capacity": self.event_queue,
                "dropped_events": self.dropped_events.load(Ordering::Relaxed),
                "dropped_samples": self.dropped_samples.load(Ordering::Relaxed),
                "overflow_gaps": self.overflow_gaps.load(Ordering::Relaxed),
            },
            "recording": self.record.as_ref().map(|r| r.snapshot()),
        })
    }
}

/// Acquisition-side sink: decode and enqueue.
struct DecodeSink {
    decoder: Decoder,
    regions: Vec<Option<RegionId>>,
    tx: SyncSender<SourceEvent>,
    probe: Arc<Probe>,
    events: Vec<Event>,
    /// Control events that must not be lost.
    outbox: VecDeque<SourceEvent>,
    /// Samples were dropped since this time (queue full).
    overflow_from: Option<i64>,
    nonce: String,
    paused: bool,
    last_stats: u64,
    /// The consumer requested the stop and will not read further.
    abandon: Arc<AtomicBool>,
}

impl DecodeSink {
    /// `true` if the event was queued.
    fn try_send(&mut self, e: SourceEvent) -> Result<(), SourceEvent> {
        match self.tx.try_send(e) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(e)) | Err(TrySendError::Disconnected(e)) => Err(e),
        }
    }

    fn flush_outbox(&mut self) -> bool {
        while let Some(e) = self.outbox.pop_front() {
            if let Err(e) = self.try_send(e) {
                self.outbox.push_front(e);
                return false;
            }
        }
        true
    }

    fn control(&mut self, e: SourceEvent) {
        if self.outbox.len() >= OUTBOX {
            // Keep the newest control events; an older header or state is
            // superseded by a newer one.
            self.outbox.pop_front();
            self.probe.dropped_events.fetch_add(1, Ordering::Relaxed);
        }
        self.outbox.push_back(e);
        self.flush_outbox();
    }

    fn samples(&mut self, v: Vec<telemetry_core::source::Sample>) {
        let (Some(first), n) = (v.first().map(|s| s.t_ns), v.len() as u64) else {
            return;
        };
        if !self.flush_outbox() {
            self.drop_samples(first, n);
            return;
        }
        if let Some(from) = self.overflow_from {
            let gap = SourceEvent::Gap {
                channels: None,
                from_ns: from,
                to_ns: first,
                reason: GapReason::Overflow,
            };
            if self.try_send(gap).is_err() {
                self.drop_samples(first, n);
                return;
            }
            self.probe.overflow_gaps.fetch_add(1, Ordering::Relaxed);
            self.overflow_from = None;
        }
        if self.try_send(SourceEvent::Samples(v)).is_err() {
            self.drop_samples(first, n);
        }
    }

    fn drop_samples(&mut self, t: i64, n: u64) {
        self.overflow_from.get_or_insert(t);
        self.probe.dropped_events.fetch_add(1, Ordering::Relaxed);
        self.probe.dropped_samples.fetch_add(n, Ordering::Relaxed);
    }

    fn publish_status(&mut self, force: bool) {
        let n = self.decoder.stats.observations.iter().sum::<u64>();
        if !force && n.saturating_sub(self.last_stats) < 64 {
            return;
        }
        self.last_stats = n;
        let (state, detail) = self.decoder.state();
        let mut g = self.probe.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.status.state = state;
        g.status.detail = detail.to_string();
        g.status.compat = Some(self.decoder.compat().label().to_string());
        g.status.abi = self.decoder.profile().map(|p| p.id.to_string());
        g.stats = self.decoder.stats.clone();
    }
}

impl ObsSink for DecodeSink {
    fn observe(&mut self, o: &Observation<'_>) {
        let Some(region) = o
            .region
            .and_then(|i| self.regions.get(i).copied().flatten())
        else {
            return;
        };
        let obs = match o.kind {
            ObsKind::Data {
                bytes, consistency, ..
            } => Obs::Bytes {
                bytes,
                consistent: consistency != Consistency::Inconsistent,
            },
            ObsKind::Unavailable { .. } => Obs::Unavailable,
            ObsKind::Opened { .. } | ObsKind::Overrun { .. } => return,
        };
        let mut events = std::mem::take(&mut self.events);
        self.decoder.observe(region, o.mono_ns, obs, &mut events);
        let mut state_changed = false;
        for ev in events.drain(..) {
            match ev {
                Event::Session {
                    epoch,
                    identity,
                    unverified,
                    ..
                } => {
                    let Some(profile) = self.decoder.profile() else {
                        continue;
                    };
                    let id = SessionId::from_source_sha256(&sha256_hex(
                        format!("acevo-live:{}:{epoch}", self.nonce).as_bytes(),
                    ));
                    let meta = session_meta(
                        id,
                        profile,
                        &identity,
                        unverified,
                        self.decoder.descriptors(),
                        Vec::new(),
                        0,
                        vec!["live source: not a stored session".into()],
                        BTreeMap::new(),
                    );
                    {
                        let mut g = self.probe.inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.status.synthetic = g.status.synthetic || identity.synthetic;
                    }
                    self.control(SourceEvent::Header(StreamHeader::new(
                        SourceMode::Live,
                        epoch,
                        Arc::new(meta),
                    )));
                }
                Event::Samples(v) => self.samples(v),
                Event::Gap {
                    from_ns,
                    to_ns,
                    reason,
                } => {
                    // A lost gap marker only costs a joined plot line.
                    let _ = self.try_send(SourceEvent::Gap {
                        channels: None,
                        from_ns,
                        to_ns,
                        reason,
                    });
                }
                Event::Disconnected { at_ns } => self.control(SourceEvent::Disconnected { at_ns }),
                Event::State { state, at_ns, .. } => {
                    state_changed = true;
                    let paused = state == LiveState::Paused;
                    if paused != self.paused {
                        self.paused = paused;
                        self.control(if paused {
                            SourceEvent::Paused { at_ns }
                        } else {
                            SourceEvent::Resumed { at_ns }
                        });
                    }
                }
            }
        }
        self.events = events;
        self.publish_status(state_changed);
    }

    fn finish(&mut self, _reason: &str, _mono_ns: u64) {
        self.publish_status(true);
        self.control(SourceEvent::Ended {
            reason: EndReason::Cancelled,
        });
        // Give a consumer that is still reading a bounded chance to see
        // the end; a consumer that asked for the stop is not waited for.
        let deadline = std::time::Instant::now() + END_GRACE;
        while !self.flush_outbox()
            && !self.abandon.load(Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The live source handle.
pub struct AcevoLive {
    rx: Receiver<SourceEvent>,
    probe: Arc<Probe>,
    stop: Arc<AtomicBool>,
    abandon: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    ended: bool,
}

impl std::fmt::Debug for AcevoLive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcevoLive").finish_non_exhaustive()
    }
}

/// Start acquisition. `recorder`, if given, receives every observation
/// before the decoder does.
pub fn spawn(
    opts: LiveOptions,
    mut provider: Box<dyn RegionProvider>,
    mut ticker: Box<dyn Ticker + Send>,
    recorder: Option<Recorder>,
) -> Result<AcevoLive, String> {
    opts.acquire.validate()?;
    let acquire = Arc::new(AcquireShared::default());
    let probe = Arc::new(Probe {
        inner: Mutex::new(ProbeInner {
            status: LiveStatus {
                kind: SOURCE_KIND.into(),
                state: LiveState::Waiting,
                detail: "waiting for the simulator".into(),
                compat: None,
                abi: None,
                decoder: Some(DECODER_VERSION.into()),
                recording: "off".into(),
                synthetic: opts.synthetic,
            },
            stats: DecodeStats::default(),
        }),
        acquire: acquire.clone(),
        record: recorder.as_ref().map(Recorder::shared),
        dropped_events: AtomicU64::new(0),
        dropped_samples: AtomicU64::new(0),
        overflow_gaps: AtomicU64::new(0),
        rate_hz: opts.acquire.rate_hz,
        event_queue: opts.event_queue,
    });
    if opts.event_queue == 0 || opts.event_queue > 1 << 20 {
        return Err("event_queue out of range".into());
    }
    let (tx, rx) = sync_channel(opts.event_queue);
    let stop = Arc::new(AtomicBool::new(false));
    let abandon = Arc::new(AtomicBool::new(false));
    let nonce = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let mut sink = DecodeSink {
        decoder: Decoder::new(opts.decode),
        regions: opts
            .acquire
            .regions
            .iter()
            .map(|r| RegionId::from_id(&r.id))
            .collect(),
        tx,
        probe: probe.clone(),
        events: Vec::new(),
        outbox: VecDeque::new(),
        overflow_from: None,
        nonce,
        paused: false,
        last_stats: 0,
        abandon: abandon.clone(),
    };
    let (stop2, cfg) = (stop.clone(), opts.acquire);
    let join = std::thread::Builder::new()
        .name("simtel-acevo".into())
        .spawn(move || {
            let mut recorder = recorder;
            let mut sinks: Vec<&mut dyn ObsSink> = Vec::with_capacity(2);
            if let Some(r) = recorder.as_mut() {
                sinks.push(r);
            }
            sinks.push(&mut sink);
            let _ = run(
                &cfg,
                provider.as_mut(),
                ticker.as_mut(),
                &stop2,
                &mut sinks,
                &acquire,
            );
        })
        .map_err(|e| format!("cannot start the acquisition thread: {e}"))?;
    Ok(AcevoLive {
        rx,
        probe,
        stop,
        abandon,
        join: Some(join),
        ended: false,
    })
}

impl AcevoLive {
    /// The concrete probe (tests, diagnostics).
    pub fn acevo_probe(&self) -> Arc<Probe> {
        self.probe.clone()
    }

    /// Stop acquisition and wait for its thread (at most one tick plus the
    /// recorder's queue drain).
    pub fn stop(&mut self) {
        self.abandon.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl TelemetrySource for AcevoLive {
    fn mode(&self) -> SourceMode {
        SourceMode::Live
    }

    fn next_event(&mut self, timeout: Duration) -> Result<Option<SourceEvent>, SourceError> {
        if self.ended {
            return Err(SourceError::Disconnected);
        }
        match self.rx.recv_timeout(timeout) {
            Ok(e) => {
                if matches!(e, SourceEvent::Ended { .. }) {
                    self.ended = true;
                }
                Ok(Some(e))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                self.ended = true;
                Err(SourceError::Disconnected)
            }
        }
    }
}

impl LiveSource for AcevoLive {
    fn probe(&self) -> Arc<dyn LiveProbe> {
        self.probe.clone()
    }
}

impl Drop for AcevoLive {
    fn drop(&mut self) {
        self.stop();
    }
}
