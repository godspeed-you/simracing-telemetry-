//! Deterministic telemetry replay (SPEC-001 requirement 5).
//!
//! * Samples of all channels are merged in `(t_ns, channel, sample index)`
//!   order, so equal timestamps are ordered deterministically.
//! * Pacing uses a [`clock::Clock`]: real time for interactive use, a
//!   virtual clock for tests. Speeds 0.01x..1000x or unpaced.
//! * Pause/resume/seek/speed arrive through a [`ReplayController`] or as
//!   scripted controls at fixed clock times (deterministic tests).
//! * While paused the engine blocks on the control channel (no busy wait).
//! * Output goes through a bounded queue; a slow consumer applies
//!   backpressure to the replay (it never grows memory).
//!
//! # Control semantics (bounded)
//!
//! * The control queue holds at most [`ReplayConfig::control_capacity`]
//!   messages. [`ReplayController::try_send`] returns
//!   [`ControlError::Full`] when it is full: explicit backpressure, nothing
//!   is coalesced or dropped silently. Callers may retry
//!   ([`ReplayController::send_timeout`]) or coalesce themselves (e.g. keep
//!   only their latest seek).
//! * Accepted controls are applied in FIFO order between output events.
//!   While the engine is blocked on a full output queue it does not take
//!   further controls, so the engine's own pending list is bounded by the
//!   capacity plus the scripted controls that are due.
//! * **Cancel bypasses the queue**: [`ReplayController::cancel`] sets a flag
//!   and wakes the engine; it never blocks and never fails, even when the
//!   control and output queues are saturated. It takes priority: controls
//!   still queued are discarded. The stream then ends with
//!   `Ended { Cancelled }`.
//! * [`ReplayHandle::shutdown`] and `Drop` cancel and then drain the output
//!   until the engine thread has exited, so they cannot deadlock.
//! * Determinism: with a virtual clock the event sequence depends only on
//!   the configuration, including scripted controls. A control sent through
//!   the controller takes effect where the engine picks it up, which depends
//!   on thread timing; it is deterministic only while the engine waits for
//!   controls (paused, or blocked on an empty control queue). The order of
//!   accepted controls is always preserved.
//! * Fault injection: synthetic gaps per channel and disconnects, which emit
//!   explicit `Gap`/`Disconnected` events and a fresh `Header` on reconnect.
//!
//! The produced [`ReplayHandle`] implements [`TelemetrySource`], the same
//! contract a live adapter implements.

pub mod clock;
mod trace;

pub use trace::TraceHasher;

use clock::{Clock, WaitResult};
use crossbeam_channel::{Receiver, Select, Sender, TrySendError, bounded};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;
use telemetry_core::session::Session;
use telemetry_core::source::{
    EndReason, GapReason, Sample, SourceError, SourceEvent, SourceMode, StreamHeader,
    TelemetrySource,
};

/// Replay speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speed {
    /// Multiple of real time (0.01..=1000).
    Factor(f64),
    /// As fast as the consumer accepts.
    Unpaced,
}

impl Speed {
    pub fn label(&self) -> String {
        match self {
            Speed::Factor(f) => format!("{f}x"),
            Speed::Unpaced => "unpaced".into(),
        }
    }

    /// Parse `0.1`, `10x`, `unpaced`.
    pub fn parse(s: &str) -> Option<Speed> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("unpaced") || s.eq_ignore_ascii_case("max") {
            return Some(Speed::Unpaced);
        }
        let f: f64 = s.trim_end_matches(['x', 'X']).parse().ok()?;
        (f.is_finite() && (0.01..=1000.0).contains(&f)).then_some(Speed::Factor(f))
    }
}

/// Runtime controls.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Pause,
    Resume,
    /// Seek to stream time (ns). Clamped to the replay range.
    Seek(i64),
    SetSpeed(Speed),
    Cancel,
}

/// A control applied when the replay clock reaches `at_clock_ns`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledControl {
    pub at_clock_ns: u64,
    pub control: Control,
}

/// Synthetic faults injected into the stream.
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// Suppress samples in `[from_ns, to_ns)`; `None` = all channels.
    Gap {
        from_ns: i64,
        to_ns: i64,
        channels: Option<Vec<u32>>,
    },
    /// Source disconnect in `[at_ns, at_ns + duration_ns)`.
    Disconnect { at_ns: i64, duration_ns: i64 },
}

#[derive(Clone, Debug)]
pub struct ReplayConfig {
    pub speed: Speed,
    pub looping: bool,
    /// Maximum loop iterations (None = unbounded while looping).
    pub max_loops: Option<u32>,
    /// Stream time range `[start, end]`; default whole session.
    pub range: Option<(i64, i64)>,
    /// Channel indices to replay; default all available channels.
    pub channels: Option<Vec<u32>>,
    pub faults: Vec<Fault>,
    pub scripted: Vec<ScheduledControl>,
    /// Maximum samples per `Samples` event.
    pub batch_max: usize,
    /// Capacity of the output queue (events).
    pub queue_capacity: usize,
    /// Minimum wait between paced batches (bounds wakeup rate).
    pub min_wait: Duration,
    /// Capacity of the control queue (messages); see module docs.
    pub control_capacity: usize,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        ReplayConfig {
            speed: Speed::Factor(1.0),
            looping: false,
            max_loops: None,
            range: None,
            channels: None,
            faults: Vec::new(),
            scripted: Vec::new(),
            batch_max: 4096,
            queue_capacity: 64,
            min_wait: Duration::from_millis(1),
            control_capacity: 32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    InvalidSpeed,
    InvalidBatch,
    InvalidQueue,
    InvalidControlQueue,
    InvalidRange,
    UnknownChannel(u32),
    NoChannels,
    /// Fault at this index has an empty/inverted interval or bad channel.
    InvalidFault(usize),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::InvalidSpeed => f.write_str("speed must be within 0.01..=1000 or unpaced"),
            ConfigError::InvalidBatch => f.write_str("batch size must be >= 1"),
            ConfigError::InvalidQueue => f.write_str("queue capacity must be >= 1"),
            ConfigError::InvalidControlQueue => {
                f.write_str("control queue capacity must be within 1..=65536")
            }
            ConfigError::InvalidRange => f.write_str("range start must be <= end"),
            ConfigError::UnknownChannel(c) => {
                write!(f, "channel {c} does not exist or has no samples")
            }
            ConfigError::NoChannels => f.write_str("no channel with samples selected"),
            ConfigError::InvalidFault(i) => write!(
                f,
                "fault #{i}: interval must be non-empty (from < to, duration > 0) and channels must exist"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Counters for observability and resource checks.
#[derive(Debug, Default)]
pub struct ReplayStats {
    pub events_sent: AtomicU64,
    pub samples_sent: AtomicU64,
    pub loop_iterations: AtomicU64,
    /// Engine loop iterations while paused (busy-wait detector).
    pub paused_wakeups: AtomicU64,
    /// Maximum lateness of a paced sample vs. its due clock time (ns).
    pub max_lag_ns: AtomicU64,
    pub clock_ns_at_end: AtomicU64,
    /// Control messages applied by the engine.
    pub controls_applied: AtomicU64,
    /// `try_send`/`send_timeout` calls rejected because the queue was full.
    pub controls_rejected_full: AtomicU64,
    /// Peak length of the engine's internal pending-control list.
    pub pending_controls_peak: AtomicU64,
}

impl ReplayStats {
    fn bump(c: &AtomicU64, n: u64) {
        c.fetch_add(n, Ordering::Relaxed);
    }
}

/// Why a control message was not accepted. The message is returned.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlError {
    /// The control queue is full (backpressure); retry later or coalesce.
    Full(Control),
    /// The replay has ended.
    Closed(Control),
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlError::Full(c) => write!(f, "control queue full, {c:?} not accepted"),
            ControlError::Closed(c) => write!(f, "replay ended, {c:?} not accepted"),
        }
    }
}

impl std::error::Error for ControlError {}

/// Sends controls to a running replay (cloneable). See module docs for the
/// bounded semantics.
#[derive(Clone, Debug)]
pub struct ReplayController {
    tx: Sender<Control>,
    wake: Sender<()>,
    cancel: Arc<AtomicBool>,
    stats: Arc<ReplayStats>,
    capacity: usize,
}

impl ReplayController {
    /// Non-blocking. `Control::Cancel` is routed to [`Self::cancel`] and
    /// always succeeds.
    pub fn try_send(&self, c: Control) -> Result<(), ControlError> {
        if c == Control::Cancel {
            self.cancel();
            return Ok(());
        }
        match self.tx.try_send(c) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(c)) => {
                ReplayStats::bump(&self.stats.controls_rejected_full, 1);
                Err(ControlError::Full(c))
            }
            Err(TrySendError::Disconnected(c)) => Err(ControlError::Closed(c)),
        }
    }

    /// Waits up to `timeout` for queue space. Do not call this from the
    /// thread that consumes the replay output while it is not consuming
    /// (the engine may be waiting for that consumer); prefer `try_send`.
    pub fn send_timeout(&self, c: Control, timeout: Duration) -> Result<(), ControlError> {
        if c == Control::Cancel {
            self.cancel();
            return Ok(());
        }
        match self.tx.send_timeout(c, timeout) {
            Ok(()) => Ok(()),
            Err(crossbeam_channel::SendTimeoutError::Timeout(c)) => {
                ReplayStats::bump(&self.stats.controls_rejected_full, 1);
                Err(ControlError::Full(c))
            }
            Err(crossbeam_channel::SendTimeoutError::Disconnected(c)) => {
                Err(ControlError::Closed(c))
            }
        }
    }

    /// Cancel the replay. Never blocks, never fails, idempotent.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        // Wake an engine blocked on a full output queue ...
        let _ = self.wake.try_send(());
        // ... or waiting on the control queue (if it is full, the engine is
        // not blocked on it anyway).
        let _ = self.tx.try_send(Control::Cancel);
    }

    /// Messages currently queued (not yet taken by the engine).
    pub fn queued(&self) -> usize {
        self.tx.len()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PseudoKind {
    DisconnectStart,
    GapStart,
    Reconnect,
}

#[derive(Clone, Debug)]
struct Pseudo {
    t: i64,
    kind: PseudoKind,
    fault: usize,
}

/// Deterministic merged timeline over selected channels.
struct Timeline<'a> {
    session: &'a Session,
    channels: Vec<u32>,
    pos: Vec<usize>,
    heap: BinaryHeap<Reverse<(i64, u32, usize)>>,
    end: i64,
}

impl<'a> Timeline<'a> {
    fn new(session: &'a Session, channels: Vec<u32>, end: i64) -> Self {
        let n = channels.len();
        Timeline {
            session,
            channels,
            pos: vec![0; n],
            heap: BinaryHeap::with_capacity(n),
            end,
        }
    }

    fn seek(&mut self, t: i64) {
        self.heap.clear();
        for (k, &c) in self.channels.iter().enumerate() {
            let ch = &self.session.channels[c as usize];
            let i = ch.timestamps.first_at_or_after(t, ch.len());
            self.pos[k] = i;
            if let Some(ts) = ch.timestamps.at(i).filter(|_| i < ch.len())
                && ts <= self.end
            {
                self.heap.push(Reverse((ts, c, k)));
            }
        }
    }

    fn peek_t(&self) -> Option<i64> {
        self.heap.peek().map(|r| r.0.0)
    }

    /// Pop `(t, channel, sample index)`.
    fn pop(&mut self) -> Option<(i64, u32, usize)> {
        let Reverse((t, c, k)) = self.heap.pop()?;
        let i = self.pos[k];
        self.pos[k] = i + 1;
        let ch = &self.session.channels[c as usize];
        if i + 1 < ch.len()
            && let Some(nt) = ch.timestamps.at(i + 1)
            && nt <= self.end
        {
            self.heap.push(Reverse((nt, c, k)));
        }
        Some((t, c, i))
    }
}

struct Engine<'a, C: Clock> {
    session: Arc<Session>,
    cfg: ReplayConfig,
    clock: C,
    out: Sender<SourceEvent>,
    ctrl: Receiver<Control>,
    wake: Receiver<()>,
    cancel_flag: Arc<AtomicBool>,
    stats: Arc<ReplayStats>,
    timeline: Timeline<'a>,
    pseudo: Vec<Pseudo>,
    next_pseudo: usize,
    start: i64,
    end: i64,
    speed: Speed,
    paused: bool,
    anchor_clock: u64,
    anchor_stream: i64,
    /// Stream time up to which events have been emitted.
    position: i64,
    seq: u64,
    epoch: u32,
    iteration: u32,
    batch: Vec<Sample>,
    pending_controls: VecDeque<Control>,
    scripted: VecDeque<ScheduledControl>,
    cancelled: bool,
}

enum Flow {
    Continue,
    Stop,
}

impl<C: Clock> Engine<'_, C> {
    fn cancel_requested(&mut self) -> bool {
        if self.cancel_flag.load(Ordering::SeqCst) {
            self.cancelled = true;
        }
        self.cancelled
    }

    /// Blocking send on the bounded output queue. While blocked, only a
    /// cancel request can interrupt it (other controls stay in their bounded
    /// queue and are applied afterwards, in order).
    fn send(&mut self, ev: SourceEvent) -> Flow {
        loop {
            if self.cancel_requested() {
                return Flow::Stop;
            }
            let mut sel = Select::new();
            let oi = sel.send(&self.out);
            let _wi = sel.recv(&self.wake);
            let op = sel.select();
            if op.index() == oi {
                return match op.send(&self.out, ev) {
                    Ok(()) => {
                        ReplayStats::bump(&self.stats.events_sent, 1);
                        Flow::Continue
                    }
                    Err(_) => Flow::Stop, // consumer gone
                };
            }
            if op.recv(&self.wake).is_err() {
                // Every controller and the handle are gone: nobody can
                // consume or control this replay any more.
                self.cancelled = true;
                return Flow::Stop;
            }
        }
    }

    /// Final event after the run: waits for the consumer (who drains until
    /// disconnect on shutdown/drop) or fails if it is gone. Not interrupted
    /// by cancel, so `Ended { Cancelled }` is delivered.
    fn send_final(&mut self, ev: SourceEvent) {
        // Samples batched but not yet sent are discarded on cancel.
        self.batch.clear();
        if self.out.send(ev).is_ok() {
            ReplayStats::bump(&self.stats.events_sent, 1);
        }
    }

    fn flush(&mut self) -> Flow {
        if self.batch.is_empty() {
            return Flow::Continue;
        }
        let b = std::mem::take(&mut self.batch);
        let n = b.len() as u64;
        let f = self.send(SourceEvent::Samples(b));
        if matches!(f, Flow::Continue) {
            ReplayStats::bump(&self.stats.samples_sent, n);
        }
        f
    }

    fn emit(&mut self, ev: SourceEvent) -> Flow {
        if let Flow::Stop = self.flush() {
            return Flow::Stop;
        }
        self.send(ev)
    }

    fn header(&self) -> SourceEvent {
        SourceEvent::Header(StreamHeader::new(
            SourceMode::Replay,
            self.epoch,
            Arc::new(self.session.meta.clone()),
        ))
    }

    fn reanchor(&mut self, stream_t: i64) {
        self.anchor_clock = self.clock.now_ns();
        self.anchor_stream = stream_t;
    }

    fn stream_now(&self) -> i64 {
        match self.speed {
            Speed::Unpaced => self.position,
            Speed::Factor(f) => {
                let el = self.clock.now_ns().saturating_sub(self.anchor_clock) as f64 * f;
                self.anchor_stream.saturating_add(el as i64)
            }
        }
    }

    fn seek_to(&mut self, t: i64) {
        let t = t.clamp(self.start, self.end);
        self.timeline.seek(t);
        self.next_pseudo = self.pseudo.partition_point(|p| p.t < t);
        self.position = t;
        self.reanchor(t);
    }

    fn in_gap(&self, t: i64, ch: u32) -> Option<GapReason> {
        for f in &self.cfg.faults {
            match f {
                Fault::Gap {
                    from_ns,
                    to_ns,
                    channels,
                } if t >= *from_ns
                    && t < *to_ns
                    && channels.as_ref().is_none_or(|c| c.contains(&ch)) =>
                {
                    return Some(GapReason::Injected);
                }
                Fault::Disconnect { at_ns, duration_ns }
                    if t >= *at_ns && t < at_ns.saturating_add(*duration_ns) =>
                {
                    return Some(GapReason::Disconnect);
                }
                _ => {}
            }
        }
        None
    }

    fn apply(&mut self, c: Control) -> Flow {
        ReplayStats::bump(&self.stats.controls_applied, 1);
        match c {
            Control::Cancel => {
                self.cancelled = true;
                Flow::Continue
            }
            Control::Pause => {
                if self.paused {
                    return Flow::Continue;
                }
                let at = self.stream_now().clamp(self.position, self.end);
                self.position = at;
                self.paused = true;
                self.emit(SourceEvent::Paused { at_ns: at })
            }
            Control::Resume => {
                if !self.paused {
                    return Flow::Continue;
                }
                self.paused = false;
                let p = self.position;
                self.reanchor(p);
                self.emit(SourceEvent::Resumed { at_ns: p })
            }
            Control::Seek(t) => {
                let from = if self.paused {
                    self.position
                } else {
                    self.stream_now().clamp(self.position, self.end)
                };
                self.seek_to(t);
                let to = self.position;
                if let Flow::Stop = self.emit(SourceEvent::Seeked {
                    from_ns: from,
                    to_ns: to,
                }) {
                    return Flow::Stop;
                }
                // Seeking into an active gap/disconnect is announced.
                for f in self.cfg.faults.clone() {
                    let ev = match f {
                        Fault::Gap {
                            from_ns,
                            to_ns,
                            channels,
                        } if to > from_ns && to < to_ns => Some(SourceEvent::Gap {
                            channels,
                            from_ns: to,
                            to_ns,
                            reason: GapReason::Injected,
                        }),
                        Fault::Disconnect { at_ns, duration_ns }
                            if to > at_ns && to < at_ns.saturating_add(duration_ns) =>
                        {
                            Some(SourceEvent::Disconnected { at_ns: to })
                        }
                        _ => None,
                    };
                    if let Some(ev) = ev
                        && let Flow::Stop = self.emit(ev)
                    {
                        return Flow::Stop;
                    }
                }
                Flow::Continue
            }
            Control::SetSpeed(s) => {
                let at = if self.paused {
                    self.position
                } else {
                    self.stream_now().clamp(self.position, self.end)
                };
                self.position = at;
                self.speed = s;
                self.reanchor(at);
                self.emit(SourceEvent::SpeedChanged { speed: s.label() })
            }
        }
    }

    fn process_controls(&mut self) -> Flow {
        if self.cancel_requested() {
            return Flow::Stop;
        }
        let now = self.clock.now_ns();
        while self.scripted.front().is_some_and(|s| s.at_clock_ns <= now) {
            if let Some(s) = self.scripted.pop_front() {
                self.pending_controls.push_back(s.control);
            }
        }
        // Take at most what the bounded queue held at this moment.
        for _ in 0..self.ctrl.len() {
            match self.ctrl.try_recv() {
                Ok(c) => self.pending_controls.push_back(c),
                Err(_) => break,
            }
        }
        self.stats
            .pending_controls_peak
            .fetch_max(self.pending_controls.len() as u64, Ordering::Relaxed);
        while let Some(c) = self.pending_controls.pop_front() {
            if let Flow::Stop = self.apply(c) {
                return Flow::Stop;
            }
            if self.cancel_requested() {
                return Flow::Stop;
            }
        }
        Flow::Continue
    }

    fn emit_pseudo(&mut self, p: Pseudo) -> Flow {
        let ev = match (&self.cfg.faults[p.fault], p.kind) {
            (
                Fault::Gap {
                    from_ns,
                    to_ns,
                    channels,
                },
                PseudoKind::GapStart,
            ) => SourceEvent::Gap {
                channels: channels.clone(),
                from_ns: *from_ns,
                to_ns: *to_ns,
                reason: GapReason::Injected,
            },
            (Fault::Disconnect { at_ns, .. }, PseudoKind::DisconnectStart) => {
                SourceEvent::Disconnected { at_ns: *at_ns }
            }
            (Fault::Disconnect { at_ns, duration_ns }, PseudoKind::Reconnect) => {
                let to = at_ns.saturating_add(*duration_ns);
                if let Flow::Stop = self.emit(SourceEvent::Gap {
                    channels: None,
                    from_ns: *at_ns,
                    to_ns: to,
                    reason: GapReason::Disconnect,
                }) {
                    return Flow::Stop;
                }
                self.epoch += 1;
                self.header()
            }
            _ => return Flow::Continue,
        };
        self.emit(ev)
    }

    /// Emit events with stream time <= `target`, at most one batch.
    /// Returns (flow, emitted_any, batch_full).
    fn emit_until(&mut self, target: i64) -> (Flow, bool) {
        let mut full = false;
        loop {
            let st = self.timeline.peek_t();
            let pt = self.pseudo.get(self.next_pseudo).map(|p| p.t);
            let next = match (st, pt) {
                (None, None) => break,
                (Some(s), Some(p)) => s.min(p),
                (Some(s), None) => s,
                (None, Some(p)) => p,
            };
            if next > target {
                break;
            }
            if pt == Some(next) {
                let p = self.pseudo[self.next_pseudo].clone();
                self.next_pseudo += 1;
                self.position = self.position.max(p.t);
                if let Flow::Stop = self.emit_pseudo(p) {
                    return (Flow::Stop, full);
                }
                continue;
            }
            let Some((t, c, i)) = self.timeline.pop() else {
                break;
            };
            self.position = self.position.max(t);
            if self.in_gap(t, c).is_some() {
                continue;
            }
            if let Speed::Factor(f) = self.speed {
                let due = self.anchor_clock + ((t - self.anchor_stream).max(0) as f64 / f) as u64;
                let lag = self.clock.now_ns().saturating_sub(due);
                self.stats.max_lag_ns.fetch_max(lag, Ordering::Relaxed);
            }
            let (value, validity) = self.session.channels[c as usize]
                .value(i)
                .unwrap_or((f64::NAN, telemetry_core::sample::SampleValidity::Invalid));
            self.batch.push(Sample {
                seq: self.seq,
                epoch: self.epoch,
                channel: c,
                t_ns: t,
                source_t_ns: Some(t),
                value,
                validity,
            });
            self.seq += 1;
            if self.batch.len() >= self.cfg.batch_max {
                full = true;
                break;
            }
        }
        (self.flush(), full)
    }

    fn exhausted(&self) -> bool {
        self.timeline.peek_t().is_none() && self.next_pseudo >= self.pseudo.len()
    }

    fn next_due_t(&self) -> Option<i64> {
        let s = self.timeline.peek_t();
        let p = self.pseudo.get(self.next_pseudo).map(|p| p.t);
        match (s, p) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn run(mut self) {
        let end_reason = self.run_inner();
        if let Some(r) = end_reason {
            if r == EndReason::Cancelled {
                self.send_final(SourceEvent::Ended { reason: r });
            } else {
                let _ = self.emit(SourceEvent::Ended { reason: r });
            }
        }
        self.stats
            .clock_ns_at_end
            .store(self.clock.now_ns(), Ordering::Relaxed);
    }

    fn run_inner(&mut self) -> Option<EndReason> {
        let h = self.header();
        if let Flow::Stop = self.emit(h) {
            return None;
        }
        let s = self.start;
        self.seek_to(s);
        loop {
            if let Flow::Stop = self.process_controls() {
                return self.cancelled.then_some(EndReason::Cancelled);
            }
            if self.cancel_requested() {
                return Some(EndReason::Cancelled);
            }
            if self.paused {
                ReplayStats::bump(&self.stats.paused_wakeups, 1);
                let dl = self.scripted.front().map(|s| s.at_clock_ns);
                match self.clock.wait(&self.ctrl, dl) {
                    WaitResult::Control(c) => self.pending_controls.push_back(c),
                    WaitResult::Timeout => {}
                    WaitResult::ControlClosed => {
                        if dl.is_none() {
                            return Some(EndReason::Cancelled);
                        }
                    }
                }
                continue;
            }
            let target = match self.speed {
                Speed::Unpaced => i64::MAX,
                Speed::Factor(_) => self.stream_now(),
            };
            let (flow, full) = self.emit_until(target);
            if let Flow::Stop = flow {
                return self.cancelled.then_some(EndReason::Cancelled);
            }
            if full {
                continue;
            }
            if self.exhausted() {
                let more =
                    self.cfg.looping && self.cfg.max_loops.is_none_or(|m| self.iteration + 1 < m);
                if !more {
                    return Some(EndReason::Completed);
                }
                self.iteration += 1;
                ReplayStats::bump(&self.stats.loop_iterations, 1);
                let it = self.iteration;
                if let Flow::Stop = self.emit(SourceEvent::Looped { iteration: it }) {
                    return None;
                }
                let s = self.start;
                self.seek_to(s);
                continue;
            }
            if let Speed::Factor(f) = self.speed {
                let Some(next) = self.next_due_t() else {
                    continue;
                };
                let now = self.clock.now_ns();
                let due =
                    self.anchor_clock + ((next - self.anchor_stream).max(0) as f64 / f) as u64;
                let min = now + self.cfg.min_wait.as_nanos() as u64;
                let mut dl = due.max(min);
                if let Some(s) = self.scripted.front() {
                    dl = dl.min(s.at_clock_ns.max(now));
                }
                match self.clock.wait(&self.ctrl, Some(dl)) {
                    WaitResult::Control(c) => self.pending_controls.push_back(c),
                    WaitResult::Timeout | WaitResult::ControlClosed => {}
                }
            }
        }
    }
}

/// Handle to a running replay. Implements [`TelemetrySource`].
#[derive(Debug)]
pub struct ReplayHandle {
    rx: Receiver<SourceEvent>,
    ctrl: ReplayController,
    join: Option<JoinHandle<()>>,
    stats: Arc<ReplayStats>,
    ended: bool,
}

impl ReplayHandle {
    pub fn controller(&self) -> ReplayController {
        self.ctrl.clone()
    }

    pub fn stats(&self) -> Arc<ReplayStats> {
        self.stats.clone()
    }

    /// Blocking receive of the next event (`None` once the stream is closed).
    pub fn recv(&mut self) -> Option<SourceEvent> {
        if self.ended {
            return None;
        }
        let ev = self.rx.recv().ok();
        if matches!(ev, Some(SourceEvent::Ended { .. }) | None) {
            self.ended = true;
        }
        ev
    }

    /// Cancel and wait for the engine thread.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.ctrl.cancel();
        // Drain until the engine thread drops its sender: any send it is
        // blocked in completes, so it cannot deadlock.
        for _ in self.rx.iter() {}
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for ReplayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl TelemetrySource for ReplayHandle {
    fn mode(&self) -> SourceMode {
        SourceMode::Replay
    }

    fn next_event(&mut self, timeout: Duration) -> Result<Option<SourceEvent>, SourceError> {
        if self.ended {
            return Err(SourceError::Disconnected);
        }
        match self.rx.recv_timeout(timeout) {
            Ok(ev) => {
                if matches!(ev, SourceEvent::Ended { .. }) {
                    self.ended = true;
                }
                Ok(Some(ev))
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => Ok(None),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                self.ended = true;
                Err(SourceError::Disconnected)
            }
        }
    }
}

fn validate(session: &Session, cfg: &ReplayConfig) -> Result<(Vec<u32>, i64, i64), ConfigError> {
    if let Speed::Factor(f) = cfg.speed
        && !(f.is_finite() && (0.01..=1000.0).contains(&f))
    {
        return Err(ConfigError::InvalidSpeed);
    }
    for s in &cfg.scripted {
        if let Control::SetSpeed(Speed::Factor(f)) = s.control
            && !(f.is_finite() && (0.01..=1000.0).contains(&f))
        {
            return Err(ConfigError::InvalidSpeed);
        }
    }
    if cfg.batch_max == 0 {
        return Err(ConfigError::InvalidBatch);
    }
    if cfg.queue_capacity == 0 {
        return Err(ConfigError::InvalidQueue);
    }
    if !(1..=65_536).contains(&cfg.control_capacity) {
        return Err(ConfigError::InvalidControlQueue);
    }
    let usable = |c: u32| {
        session
            .channels
            .get(c as usize)
            .is_some_and(|ch| !ch.is_empty() && ch.timestamps.at(0).is_some())
    };
    let channels: Vec<u32> = match &cfg.channels {
        Some(list) => {
            let mut v = Vec::new();
            for &c in list {
                if !usable(c) {
                    return Err(ConfigError::UnknownChannel(c));
                }
                if !v.contains(&c) {
                    v.push(c);
                }
            }
            v.sort_unstable();
            v
        }
        None => (0..session.channels.len() as u32)
            .filter(|&c| usable(c))
            .collect(),
    };
    if channels.is_empty() {
        return Err(ConfigError::NoChannels);
    }
    for (i, f) in cfg.faults.iter().enumerate() {
        let ok = match f {
            Fault::Gap {
                from_ns,
                to_ns,
                channels,
            } => {
                from_ns < to_ns
                    && channels.as_ref().is_none_or(|cs| {
                        !cs.is_empty() && cs.iter().all(|&c| (c as usize) < session.channels.len())
                    })
            }
            Fault::Disconnect { duration_ns, .. } => *duration_ns > 0,
        };
        if !ok {
            return Err(ConfigError::InvalidFault(i));
        }
    }
    let (start, end) = match cfg.range {
        Some((a, b)) if a <= b => (a, b),
        Some(_) => return Err(ConfigError::InvalidRange),
        None => (0, session.meta.duration_ns),
    };
    Ok((channels, start, end))
}

/// Start a replay on a background thread.
pub fn spawn<C: Clock + 'static>(
    session: Arc<Session>,
    cfg: ReplayConfig,
    clock: C,
) -> Result<ReplayHandle, ConfigError> {
    let (channels, start, end) = validate(&session, &cfg)?;
    let (out_tx, out_rx) = bounded(cfg.queue_capacity);
    let (ctrl_tx, ctrl_rx) = bounded(cfg.control_capacity);
    let (wake_tx, wake_rx) = bounded(1);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(ReplayStats::default());
    let st = stats.clone();
    let controller = ReplayController {
        tx: ctrl_tx,
        wake: wake_tx,
        cancel: cancel_flag.clone(),
        stats: stats.clone(),
        capacity: cfg.control_capacity,
    };
    let join = std::thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            let sess = session.clone();
            let mut pseudo = Vec::new();
            for (i, f) in cfg.faults.iter().enumerate() {
                match f {
                    Fault::Gap { from_ns, .. } => pseudo.push(Pseudo {
                        t: *from_ns,
                        kind: PseudoKind::GapStart,
                        fault: i,
                    }),
                    Fault::Disconnect { at_ns, duration_ns } => {
                        pseudo.push(Pseudo {
                            t: *at_ns,
                            kind: PseudoKind::DisconnectStart,
                            fault: i,
                        });
                        pseudo.push(Pseudo {
                            t: at_ns.saturating_add(*duration_ns),
                            kind: PseudoKind::Reconnect,
                            fault: i,
                        });
                    }
                }
            }
            pseudo.retain(|p| p.t >= start && p.t <= end);
            pseudo.sort_by_key(|p| (p.t, p.kind, p.fault));
            let mut scripted: Vec<ScheduledControl> = cfg.scripted.clone();
            scripted.sort_by_key(|s| s.at_clock_ns);
            let speed = cfg.speed;
            let engine = Engine {
                session: sess.clone(),
                timeline: Timeline::new(&sess, channels, end),
                cfg,
                clock,
                out: out_tx,
                ctrl: ctrl_rx,
                wake: wake_rx,
                cancel_flag,
                stats: st,
                pseudo,
                next_pseudo: 0,
                start,
                end,
                speed,
                paused: false,
                anchor_clock: 0,
                anchor_stream: start,
                position: start,
                seq: 0,
                epoch: 0,
                iteration: 0,
                batch: Vec::new(),
                pending_controls: VecDeque::new(),
                scripted: scripted.into(),
                cancelled: false,
            };
            engine.run();
        })
        .expect("spawn replay thread");
    Ok(ReplayHandle {
        rx: out_rx,
        ctrl: controller,
        join: Some(join),
        stats,
        ended: false,
    })
}
