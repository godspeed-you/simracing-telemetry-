//! Source hub: one shared replay, bounded accumulators, per-client
//! replaceable frame slots and reliable queues (ADR-0004 §2,
//! `docs/PROTOCOL-002.md`).
//!
//! Lock discipline: `inner` (std mutex) is held only for short, non-blocking
//! sections and never across `.await`. Client slot mutexes are taken only
//! while `inner` is held, or alone. Commands are serialized by `control`
//! (try-lock: a concurrent command is rejected as `busy`, never queued).

use crate::auth::{Auth, Role, TokenHash};
use crate::catalog::{Catalog, CatalogError, CatalogItem, ChannelInfo, channel_info};
use crate::cmpworker::{CmpWorker, Publisher};
use crate::comparison::{CmpFrame, CmpState, Prepared, ticket};
use crate::config::SPEEDS;
use crate::protocol::{
    FrameBlock, HubFrame, K_PER_FRAME, Text, V_INVALID, V_STALE, V_VALID, WireSample, decimate,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use telemetry_core::sample::SampleValidity;
use telemetry_core::session::{Session, SessionId};
use telemetry_core::source::{
    EndReason, LiveProbe, LiveSource, LiveState, LiveStatus, SourceEvent, TelemetrySource,
};
use telemetry_replay::{
    Control, ControlError, ReplayConfig, ReplayController, ScheduledControl, Speed,
};
use tokio::sync::{Notify, mpsc};

/// Per-channel accumulator bound before in-place decimation.
const ACC_CAP: usize = 64;
/// Replaceable frame slot capacity per client.
pub const FRAME_SLOT: usize = 2;
/// Reliable queue capacity per client.
pub const RELIABLE_QUEUE: usize = 32;
/// Bounded wait for stopping a replay (engine + pump thread).
pub const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const RATE_WINDOW_NS: i64 = 5_000_000_000;

pub const CLOSE_SLOW: u16 = 4408;
pub const CLOSE_AUTH: u16 = 4401;
pub const CLOSE_SHUTDOWN: u16 = 1001;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    Idle,
    Loading,
    Ready,
    Playing,
    Paused,
    Seeking,
    Ended,
    Error,
}

#[derive(Default, Debug)]
struct ChanAcc {
    samples: Vec<WireSample>,
    represented: u32,
    oldest_ingest_us: u64,
}

impl ChanAcc {
    fn push(&mut self, s: WireSample, now_us: u64) {
        if self.samples.is_empty() {
            self.oldest_ingest_us = now_us;
        }
        if self.samples.len() >= ACC_CAP {
            self.samples = decimate(&self.samples, K_PER_FRAME);
        }
        // Keep time order without altering timestamps: the replay delivers
        // each channel in time order, but a marker may carry an older time
        // (e.g. a gap's start); insert it in place.
        if self.samples.last().is_none_or(|l| l.t_ns <= s.t_ns) {
            self.samples.push(s);
        } else {
            let at = self.samples.partition_point(|x| x.t_ns <= s.t_ns);
            self.samples.insert(at, s);
        }
        self.represented = self.represented.saturating_add(1);
    }
}

/// Reliable + replaceable per-client queues.
#[derive(Debug)]
pub struct ClientSlot {
    frames: Mutex<VecDeque<Arc<HubFrame>>>,
    cmp_frames: Mutex<VecDeque<Arc<CmpFrame>>>,
    /// Newest position frame (encoded); replaced, never queued (ADR-0010).
    pos: Mutex<Option<Arc<Vec<u8>>>>,
    pub notify: Notify,
    pub replaced: AtomicU64,
    pub sent_frames: AtomicU64,
    pub reliable_high_water: AtomicU64,
    /// Nonzero: close the socket with this code.
    pub close: AtomicU16,
}

impl ClientSlot {
    fn new() -> Self {
        ClientSlot {
            frames: Mutex::new(VecDeque::with_capacity(FRAME_SLOT)),
            cmp_frames: Mutex::new(VecDeque::with_capacity(FRAME_SLOT)),
            pos: Mutex::new(None),
            notify: Notify::new(),
            replaced: AtomicU64::new(0),
            sent_frames: AtomicU64::new(0),
            reliable_high_water: AtomicU64::new(0),
            close: AtomicU16::new(0),
        }
    }

    pub fn pop_frame(&self) -> Option<Arc<HubFrame>> {
        self.frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    fn push_frame(&self, f: Arc<HubFrame>) {
        {
            let mut q = self.frames.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() >= FRAME_SLOT {
                q.pop_front();
                self.replaced.fetch_add(1, Ordering::Relaxed);
            }
            q.push_back(f);
        }
        self.notify.notify_one();
    }

    fn clear(&self) {
        self.frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.clear_cmp();
        self.clear_pos();
    }

    fn clear_cmp(&self) {
        self.cmp_frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn pop_cmp_frame(&self) -> Option<Arc<CmpFrame>> {
        self.cmp_frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    /// Comparison frames have their own replaceable slot, so they never
    /// displace telemetry frames.
    fn push_cmp_frame(&self, f: Arc<CmpFrame>) {
        {
            let mut q = self.cmp_frames.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() >= FRAME_SLOT {
                q.pop_front();
                self.replaced.fetch_add(1, Ordering::Relaxed);
            }
            q.push_back(f);
        }
        self.notify.notify_one();
    }

    pub fn pop_pos(&self) -> Option<Arc<Vec<u8>>> {
        self.pos.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// One position frame per client: a newer one replaces an unsent one.
    fn push_pos(&self, f: Arc<Vec<u8>>) {
        if self
            .pos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(f)
            .is_some()
        {
            self.replaced.fetch_add(1, Ordering::Relaxed);
        }
        self.notify.notify_one();
    }

    fn clear_pos(&self) {
        self.pos.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    pub fn kill(&self, code: u16) {
        let _ = self
            .close
            .compare_exchange(0, code, Ordering::SeqCst, Ordering::SeqCst);
        self.notify.notify_one();
    }
}

struct ClientEntry {
    rate_idx: usize,
    role: Role,
    /// Negotiated protocol (1 or 2).
    protocol: u8,
    /// v2 clients that opted in to the comparison stream.
    comparison: bool,
    /// v2 clients that opted in to positions: rate index into
    /// `track::POS_RATES_HZ`.
    positions: Option<usize>,
    session: Option<TokenHash>,
    requested: Option<Vec<String>>,
    subscribed: Arc<Vec<bool>>,
    tx: mpsc::Sender<Text>,
    slot: Arc<ClientSlot>,
    dead: bool,
    connected: Instant,
}

/// What a WebSocket task owns.
#[derive(Debug)]
pub struct ClientHandle {
    pub id: u64,
    pub rate_hz: u16,
    pub protocol: u8,
    pub slot: Arc<ClientSlot>,
    pub rx: mpsc::Receiver<Text>,
}

struct LoadedSession {
    id: SessionId,
    session: Arc<Session>,
    item: CatalogItem,
    infos: Vec<ChannelInfo>,
    channels_json: String,
    by_id: HashMap<String, u32>,
    /// Canonical id -> channel index (first available channel wins).
    by_canonical: HashMap<String, u32>,
    /// The session of the live source: no stored samples.
    live: bool,
}

impl LoadedSession {
    fn new(id: SessionId, session: Session, item: CatalogItem, live: bool) -> LoadedSession {
        let mut infos: Vec<ChannelInfo> = session.meta.channels.iter().map(channel_info).collect();
        crate::catalog::enrich(&mut infos, &session);
        let channels_json = serde_json::to_string(&infos).unwrap_or_else(|_| "[]".into());
        let by_id = infos.iter().map(|c| (c.id.clone(), c.index)).collect();
        let mut by_canonical = HashMap::new();
        for c in infos.iter().filter(|c| c.status == "available") {
            if let Some(k) = &c.canonical_id {
                by_canonical.entry(k.clone()).or_insert(c.index);
            }
        }
        LoadedSession {
            id,
            session: Arc::new(session),
            item,
            infos,
            channels_json,
            by_id,
            by_canonical,
            live,
        }
    }

    /// Channel index of a requested id: the channel with that id, else a
    /// channel carrying the canonical id the request stands for
    /// (`roles::canonical_for`, ADR-0014 §8).
    fn resolve(&self, requested: &str) -> Option<(u32, bool)> {
        if let Some(&ix) = self.by_id.get(requested) {
            return Some((ix, false));
        }
        let c = crate::roles::canonical_for(requested)?;
        self.by_canonical.get(c).map(|&ix| (ix, true))
    }
}

/// The attached live source (ADR-0014).
struct LiveRt {
    probe: Arc<dyn LiveProbe>,
    status: LiveStatus,
    /// Newest sample per channel of the current epoch: time, value, validity.
    latest: Vec<Option<(i64, f64, u8)>>,
    /// Stream position at the last source event, and when it arrived.
    anchor: (i64, Instant),
    stop: Arc<AtomicBool>,
    pump: Option<JoinHandle<()>>,
}

struct ActiveReplay {
    controller: ReplayController,
    pump: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LastCommand {
    pub id: String,
    pub op: String,
    pub result: String,
}

struct Inner {
    lifecycle: Lifecycle,
    /// Lifecycle to return to after a seek is applied.
    paused: bool,
    generation: u64,
    epoch: u32,
    position_ns: i64,
    speed: f64,
    source_connected: bool,
    headers_seen: u32,
    session: Option<LoadedSession>,
    replay: Option<ActiveReplay>,
    acc: [Vec<ChanAcc>; 2],
    seq: [u64; 2],
    clients: HashMap<u64, ClientEntry>,
    next_client: u64,
    last_command: Option<LastCommand>,
    error: Option<String>,
    last_frame: Option<Instant>,
    rate_window: Vec<(u64, i64, i64)>,
    observed_hz: Vec<f32>,
    /// Shared comparison (ADR-0007); rebuilt on every epoch change.
    /// Incremented whenever a session is loaded or unloaded: a
    /// preparation is valid only for the load it was made for.
    /// Track map inputs of the loaded session (ADR-0010).
    track: Arc<crate::track::TrackPrepared>,
    track_cont: [telemetry_track::source::Continuity; 2],
    track_seq: [u64; 2],
    /// The next frame of each rate starts a new stream (epoch, session or
    /// geometry change).
    track_reset: [bool; 2],
    load_seq: u64,
    cmp: CmpState,
    live: Option<LiveRt>,
}

/// Counters for `/api/v1/diagnostics` (all bounded).
#[derive(Debug, Default)]
pub struct HubStats {
    pub samples_in: AtomicU64,
    /// Position frames produced (all rates).
    pub position_frames: AtomicU64,
    pub frames: [AtomicU64; 2],
    pub decimated_blocks: AtomicU64,
    pub slow_disconnects: AtomicU64,
    /// Clients dropped because a socket write blocked for the write timeout.
    pub write_timeouts: AtomicU64,
    /// Times a connection's incoming-message budget ran out and reading
    /// was paused (`ws::Budget`).
    pub incoming_throttled: AtomicU64,
    pub clients_rejected: AtomicU64,
    pub reconnects: AtomicU64,
    pub rejects_busy: AtomicU64,
    pub rejects_stale_epoch: AtomicU64,
    pub rejects_other: AtomicU64,
    pub stop_timeouts: AtomicU64,
}

#[derive(Debug)]
pub struct HubLimits {
    pub max_clients: usize,
    pub max_channels: usize,
    pub max_session_samples: u64,
    /// Longest a single WebSocket write may block (see `ws::send`).
    pub write_timeout: std::time::Duration,
    /// Total synthetic vehicles on synthetic sessions (`--synthetic-field`).
    pub synthetic_field: usize,
}

pub struct Hub {
    inner: Mutex<Inner>,
    control: tokio::sync::Mutex<()>,
    /// Comparison rebuilds off the lock (ADR-0007 amendment 1).
    pub cmpw: Arc<CmpWorker>,
    /// Number of the newest comparison preparation request.
    reload_seq: AtomicU64,
    /// One preparation at a time.
    reload_gate: tokio::sync::Mutex<()>,
    pub stats: HubStats,
    pub limits: HubLimits,
    start: Instant,
    catalog: Arc<Catalog>,
    auth: Arc<Auth>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub").finish_non_exhaustive()
    }
}

pub const RATE_HZ: [u16; 2] = [60, 30];

/// Position stream opt-in of a `subscribe` message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PosOptin {
    pub on: bool,
    pub hz: u16,
}

/// Index into `track::POS_RATES_HZ`.
pub fn pos_rate_index(hz: u16) -> Option<usize> {
    crate::track::POS_RATES_HZ.iter().position(|&r| r == hz)
}

pub fn rate_index(hz: u16) -> Option<usize> {
    RATE_HZ.iter().position(|&r| r == hz)
}

/// Replay command (`POST /api/v1/replay/commands`).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub id: String,
    pub op: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub epoch: Option<u32>,
    #[serde(default)]
    pub position_ns: Option<f64>,
    #[serde(default)]
    pub speed: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandResponse {
    pub id: String,
    pub result: &'static str,
    pub reason: Option<&'static str>,
    pub state: serde_json::Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct ControlInfo {
    pub enabled: bool,
    pub operators: usize,
    pub viewers: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct StateMsg {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub lifecycle: Lifecycle,
    pub generation: u64,
    pub epoch: u32,
    pub session_id: Option<String>,
    pub position_ns: i64,
    pub duration_ns: i64,
    pub speed: f64,
    pub mode: &'static str,
    pub synthetic: bool,
    pub source_connected: bool,
    pub control: ControlInfo,
    pub last_command: Option<LastCommand>,
    pub error: Option<String>,
    /// Live source only (ADR-0014 §7); absent for replay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<LiveStatus>,
}

fn json(v: &impl Serialize) -> Text {
    Arc::from(
        serde_json::to_string(v)
            .unwrap_or_else(|_| "{}".into())
            .as_str(),
    )
}

fn wire(s: &telemetry_core::source::Sample) -> WireSample {
    let validity = match s.validity {
        SampleValidity::Valid => V_VALID,
        SampleValidity::Invalid => V_INVALID,
        SampleValidity::Stale => V_STALE,
    };
    if (validity == V_VALID || validity == V_STALE) && !s.value.is_finite() {
        return WireSample {
            t_ns: s.t_ns,
            value: f64::NAN,
            validity: V_INVALID,
        };
    }
    WireSample {
        t_ns: s.t_ns,
        value: s.value,
        validity,
    }
}

/// Latest sample at or before `pos` (for snapshots): `(t, value, validity)`.
fn latest_at(session: &Session, ch: usize, pos: i64) -> Option<(i64, Option<f64>, &'static str)> {
    let c = session.channels.get(ch)?;
    let n = c.len();
    if n == 0 {
        return None;
    }
    let i = c.timestamps.first_at_or_after(pos.saturating_add(1), n);
    if i == 0 {
        return None;
    }
    let t = c.timestamps.at(i - 1)?;
    let (v, val) = c.value(i - 1)?;
    let (v, label) = match val {
        SampleValidity::Valid if v.is_finite() => (Some(v), "valid"),
        SampleValidity::Stale if v.is_finite() => (Some(v), "stale"),
        _ => (None, "invalid"),
    };
    Some((t, v, label))
}

enum Reject {
    Busy,
    StaleEpoch,
    WrongSession,
    Invalid,
    NotReady,
    SourceEnded,
    TooLarge,
    LiveSource,
}

impl Reject {
    fn code(&self) -> &'static str {
        match self {
            Reject::Busy => "busy",
            Reject::StaleEpoch => "stale_epoch",
            Reject::WrongSession => "wrong_session",
            Reject::Invalid => "invalid",
            Reject::NotReady => "not_ready",
            Reject::SourceEnded => "source_ended",
            Reject::TooLarge => "too_large",
            Reject::LiveSource => "live_source",
        }
    }
}

fn valid_command_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Publisher for Hub {
    fn publish(&self, t: u64, built: CmpState) -> (bool, u64) {
        let mut i = self.lock();
        let held = Instant::now();
        if ticket(i.cmp.generation, i.cmp.epoch) != t || !i.cmp.complete(built) {
            return (false, held.elapsed().as_micros() as u64);
        }
        let texts = self.cmp_resync_texts(&i);
        self.broadcast_cmp(&mut i, texts);
        (true, held.elapsed().as_micros() as u64)
    }
}

impl Hub {
    pub fn new(catalog: Arc<Catalog>, auth: Arc<Auth>, limits: HubLimits) -> Arc<Hub> {
        let hub = Arc::new(Hub {
            inner: Mutex::new(Inner {
                lifecycle: Lifecycle::Idle,
                paused: false,
                generation: 0,
                epoch: 0,
                position_ns: 0,
                speed: 1.0,
                source_connected: true,
                headers_seen: 0,
                session: None,
                replay: None,
                acc: [Vec::new(), Vec::new()],
                seq: [0, 0],
                clients: HashMap::new(),
                next_client: 1,
                last_command: None,
                error: None,
                last_frame: None,
                rate_window: Vec::new(),
                observed_hz: Vec::new(),
                cmp: CmpState::default(),
                track: Arc::new(crate::track::TrackPrepared::inactive()),
                track_cont: Default::default(),
                track_seq: [0, 0],
                track_reset: [true, true],
                load_seq: 0,
                live: None,
            }),
            control: tokio::sync::Mutex::new(()),
            cmpw: Arc::new(CmpWorker::default()),
            reload_seq: AtomicU64::new(0),
            reload_gate: tokio::sync::Mutex::new(()),
            stats: HubStats::default(),
            limits,
            start: Instant::now(),
            catalog,
            auth,
        });
        hub.cmpw.start(Arc::downgrade(&hub));
        hub
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn now_us(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    pub fn set_initial_speed(&self, s: f64) {
        self.lock().speed = s;
    }

    // ---------------------------------------------------------------- state

    fn state_msg(&self, i: &Inner) -> StateMsg {
        let operators = i
            .clients
            .values()
            .filter(|c| !c.dead && c.role == Role::Operator)
            .count();
        StateMsg {
            kind: "state",
            lifecycle: i.lifecycle,
            generation: i.generation,
            epoch: i.epoch,
            session_id: i.session.as_ref().map(|s| s.id.as_str().to_string()),
            position_ns: i.position_ns,
            // a live stream has no end: its duration is its position
            duration_ns: match &i.live {
                Some(_) => i.position_ns,
                None => i.session.as_ref().map_or(0, |s| s.item.duration_ns),
            },
            speed: i.speed,
            mode: if i.live.is_some() { "live" } else { "replay" },
            synthetic: i.session.as_ref().is_some_and(|s| s.item.synthetic)
                || i.live.as_ref().is_some_and(|l| l.status.synthetic),
            source_connected: i.source_connected,
            control: ControlInfo {
                enabled: self.auth.control_enabled,
                operators,
                viewers: i.clients.values().filter(|c| !c.dead).count() - operators,
            },
            last_command: i.last_command.clone(),
            error: i.error.clone(),
            source: i.live.as_ref().map(|l| l.status.clone()),
        }
    }

    pub fn state_value(&self) -> serde_json::Value {
        let i = self.lock();
        serde_json::to_value(self.state_msg(&i)).unwrap_or_default()
    }

    fn schema_text(&self, i: &Inner, c: &ClientEntry) -> Option<Text> {
        let s = i.session.as_ref()?;
        let subscribed: Vec<u32> = c
            .subscribed
            .iter()
            .enumerate()
            .filter(|(_, b)| **b)
            .map(|(k, _)| k as u32)
            .collect();
        let mut unavailable: Vec<&String> = Vec::new();
        // requested id -> channel index, for ids resolved by canonical role
        let mut aliases = std::collections::BTreeMap::new();
        for id in c.requested.iter().flatten() {
            match s.resolve(id) {
                Some((ix, true)) => {
                    aliases.insert(id.as_str(), ix);
                }
                Some(_) => {}
                None => unavailable.push(id),
            }
        }
        let aliases = if aliases.is_empty() {
            String::new()
        } else {
            format!(",\"aliases\":{}", serde_json::to_string(&aliases).ok()?)
        };
        let text = format!(
            "{{\"type\":\"schema\",\"epoch\":{},\"generation\":{},\"session\":{},\"channels\":{},\"subscribed\":{},\"unavailable\":{}{aliases}}}",
            i.epoch,
            i.generation,
            serde_json::to_string(&s.item).ok()?,
            s.channels_json,
            serde_json::to_string(&subscribed).ok()?,
            serde_json::to_string(&unavailable).ok()?,
        );
        Some(Arc::from(text.as_str()))
    }

    fn snapshot_text(&self, i: &Inner, c: &ClientEntry) -> Option<Text> {
        let s = i.session.as_ref()?;
        let mut latest = Vec::new();
        for (ch, on) in c.subscribed.iter().enumerate() {
            if !on {
                continue;
            }
            let at = match &i.live {
                Some(l) => l
                    .latest
                    .get(ch)
                    .copied()
                    .flatten()
                    .map(|(t, v, q)| match q {
                        V_VALID if v.is_finite() => (t, Some(v), "valid"),
                        V_STALE if v.is_finite() => (t, Some(v), "stale"),
                        _ => (t, None, "invalid"),
                    }),
                None => latest_at(&s.session, ch, i.position_ns),
            };
            if let Some((t, v, val)) = at {
                latest.push(serde_json::json!({"ch": ch, "t_ns": t, "v": v, "validity": val}));
            }
        }
        Some(json(&serde_json::json!({
            "type": "snapshot",
            "epoch": i.epoch,
            "position_ns": i.position_ns,
            "latest": latest,
        })))
    }

    fn subscription(
        &self,
        s: Option<&LoadedSession>,
        requested: &Option<Vec<String>>,
    ) -> Arc<Vec<bool>> {
        let Some(s) = s else {
            return Arc::new(Vec::new());
        };
        let mut v = vec![false; s.infos.len()];
        let mut n = 0;
        match requested {
            Some(ids) => {
                for id in ids {
                    if n >= self.limits.max_channels {
                        break;
                    }
                    if let Some((ix, _)) = s.resolve(id)
                        && !v[ix as usize]
                    {
                        v[ix as usize] = true;
                        n += 1;
                    }
                }
            }
            None => {
                for (k, info) in s.infos.iter().enumerate() {
                    if n >= self.limits.max_channels {
                        break;
                    }
                    if info.status == "available" && (s.live || info.sample_count > 0) {
                        v[k] = true;
                        n += 1;
                    }
                }
            }
        }
        Arc::new(v)
    }

    /// Push to one client's reliable queue; a full queue disconnects it.
    fn send(&self, c: &mut ClientEntry, t: Text) {
        if c.dead {
            return;
        }
        match c.tx.try_send(t) {
            Ok(()) => {
                let depth = (RELIABLE_QUEUE - c.tx.capacity()) as u64;
                c.slot
                    .reliable_high_water
                    .fetch_max(depth, Ordering::Relaxed);
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                c.dead = true;
                self.stats.slow_disconnects.fetch_add(1, Ordering::Relaxed);
                c.slot.kill(CLOSE_SLOW);
            }
            // The writer task already ended (socket closed) and unregisters
            // the client next; not a slow client, so not counted as one.
            Err(mpsc::error::TrySendError::Closed(_)) => c.dead = true,
        }
    }

    fn broadcast_state(&self, i: &mut Inner) {
        let t = json(&self.state_msg(i));
        let ids: Vec<u64> = i.clients.keys().copied().collect();
        for id in ids {
            if let Some(mut c) = i.clients.remove(&id) {
                self.send(&mut c, t.clone());
                i.clients.insert(id, c);
            }
        }
    }

    /// Comparison messages to every opted-in v2 client, in order.
    fn broadcast_cmp(&self, i: &mut Inner, texts: Vec<Text>) {
        if texts.is_empty() {
            return;
        }
        let ids: Vec<u64> = i.clients.keys().copied().collect();
        for id in ids {
            if let Some(mut c) = i.clients.remove(&id) {
                if c.comparison {
                    for t in &texts {
                        self.send(&mut c, t.clone());
                    }
                }
                i.clients.insert(id, c);
            }
        }
    }

    fn cmp_resync_texts(&self, i: &Inner) -> Vec<Text> {
        let sid = i.session.as_ref().map(|s| s.id.as_str().to_string());
        let mut v = vec![i.cmp.state_text(sid.as_deref())];
        v.extend(i.cmp.snapshot_texts());
        v
    }

    /// The comparison follows a new epoch: the prefix rebuild runs on the
    /// comparison worker; clients get the `preparing` state now and state
    /// plus snapshots when the rebuild is published (before any frame of
    /// the new epoch).
    fn cmp_resync(&self, i: &mut Inner) {
        if i.cmp.epoch != i.epoch {
            let (e, p) = (i.epoch, i.position_ns);
            let job = i.cmp.begin(e, p);
            self.cmpw.set_latest(ticket(i.cmp.generation, i.cmp.epoch));
            if let Some(j) = job {
                self.cmpw.submit(j);
            }
        }
        let t = self.cmp_resync_texts(i);
        self.broadcast_cmp(i, t);
    }

    /// Install a freshly prepared comparison (selection or session change)
    /// if `request` is still the newest preparation request and the
    /// session load it was prepared for is still current. Returns whether
    /// it was installed.
    pub fn install_comparison(&self, p: Prepared, request: u64, load_seq: u64) -> bool {
        let mut i = self.lock();
        if self.reload_seq.load(Ordering::SeqCst) != request || i.load_seq != load_seq {
            return false; // superseded by a newer request or another load
        }
        let current = i.session.as_ref().map(|s| s.id.as_str().to_string());
        if p.session_id.is_some() && p.session_id != current {
            return false;
        }
        for c in i.clients.values() {
            c.slot.clear_cmp();
        }
        let (e, pos) = (i.epoch, i.position_ns);
        let job = i.cmp.install(Arc::new(p), e, pos);
        self.cmpw.set_latest(ticket(i.cmp.generation, i.cmp.epoch));
        if let Some(j) = job {
            self.cmpw.submit(j);
        }
        let t = self.cmp_resync_texts(&i);
        self.broadcast_cmp(&mut i, t);
        true
    }

    /// Start a preparation request: its number and the current load.
    #[doc(hidden)]
    pub fn begin_reload(&self) -> (u64, u64, Option<Arc<Session>>) {
        let request = self.reload_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let i = self.lock();
        (
            request,
            i.load_seq,
            i.session.as_ref().map(|s| s.session.clone()),
        )
    }

    /// Prepare (blocking worker, one at a time) and install the comparison
    /// for the loaded session and the stored selection. A request
    /// superseded while it waits is skipped; a result superseded while it
    /// was prepared is dropped (ADR-0007 amendment 1).
    pub async fn reload_comparison(self: &Arc<Self>) {
        if self.is_live() {
            // No comparison against a live stream in this version: native
            // position and timing are not validated (ADR-0014 §10).
            return;
        }
        let request = self.reload_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let _gate = self.reload_gate.lock().await;
        if self.reload_seq.load(Ordering::SeqCst) != request {
            return; // a newer request follows and will prepare
        }
        let (load_seq, session) = {
            let i = self.lock();
            (i.load_seq, i.session.as_ref().map(|s| s.session.clone()))
        };
        let root = self.catalog.root().to_path_buf();
        let hub = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || {
            let p = crate::comparison::prepare(&root, session.as_deref());
            hub.install_comparison(p, request, load_seq);
        })
        .await;
    }

    pub fn comparison_state(&self) -> serde_json::Value {
        let i = self.lock();
        let sid = i.session.as_ref().map(|s| s.id.as_str().to_string());
        serde_json::from_str(&i.cmp.state_text(sid.as_deref())).unwrap_or_default()
    }

    /// Recompute subscriptions and send schema + snapshot to every client.
    fn broadcast_schema(&self, i: &mut Inner, with_schema: bool) {
        let ids: Vec<u64> = i.clients.keys().copied().collect();
        for id in ids {
            let Some(mut c) = i.clients.remove(&id) else {
                continue;
            };
            if with_schema {
                c.subscribed = self.subscription(i.session.as_ref(), &c.requested);
                if let Some(t) = self.schema_text(i, &c) {
                    self.send(&mut c, t);
                }
            }
            if let Some(t) = self.snapshot_text(i, &c) {
                self.send(&mut c, t);
            }
            if let Some(r) = c.positions {
                let t = i.track.state_text(i.epoch, crate::track::POS_RATES_HZ[r]);
                self.send(&mut c, t);
            }
            i.clients.insert(id, c);
        }
        i.track_reset = [true, true];
        self.cmp_resync(i);
    }

    /// Discontinuity: new epoch, no old samples may leak.
    fn bump_epoch(&self, i: &mut Inner) {
        i.epoch = i.epoch.wrapping_add(1);
        i.track_reset = [true, true];
        for acc in i.acc.iter_mut() {
            for a in acc.iter_mut() {
                *a = ChanAcc::default();
            }
        }
        for c in i.clients.values() {
            c.slot.clear();
        }
        for w in i.rate_window.iter_mut() {
            *w = (0, i64::MIN, i64::MIN);
        }
    }

    // -------------------------------------------------------------- clients

    /// Register a WebSocket client. `welcome` is queued first, then state,
    /// schema and snapshot, atomically with respect to hub broadcasts.
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        rate_hz: u16,
        role: Role,
        session: Option<TokenHash>,
        requested: Option<Vec<String>>,
        welcome: Text,
        protocol: u8,
        comparison: bool,
        positions: Option<u16>,
    ) -> Result<ClientHandle, &'static str> {
        let rate_idx = rate_index(rate_hz).ok_or("bad_rate")?;
        let pos_idx = match positions {
            Some(hz) if protocol >= 2 => Some(pos_rate_index(hz).ok_or("bad_positions_rate")?),
            _ => None,
        };
        let mut i = self.lock();
        let live = i.clients.values().filter(|c| !c.dead).count();
        if live >= self.limits.max_clients {
            self.stats.clients_rejected.fetch_add(1, Ordering::Relaxed);
            return Err("too_many_clients");
        }
        let (tx, rx) = mpsc::channel(RELIABLE_QUEUE);
        let slot = Arc::new(ClientSlot::new());
        let id = i.next_client;
        i.next_client += 1;
        let subscribed = self.subscription(i.session.as_ref(), &requested);
        let mut c = ClientEntry {
            rate_idx,
            role,
            protocol,
            comparison: comparison && protocol >= 2,
            positions: pos_idx,
            session,
            requested,
            subscribed,
            tx,
            slot: slot.clone(),
            dead: false,
            connected: Instant::now(),
        };
        self.send(&mut c, welcome);
        i.clients.insert(id, c);
        // Everyone sees the new viewer/operator count.
        self.broadcast_state(&mut i);
        if let Some(mut c) = i.clients.remove(&id) {
            if let Some(t) = self.schema_text(&i, &c) {
                self.send(&mut c, t);
            }
            if let Some(t) = self.snapshot_text(&i, &c) {
                self.send(&mut c, t);
            }
            if c.comparison {
                for t in self.cmp_resync_texts(&i) {
                    self.send(&mut c, t);
                }
            }
            if let Some(r) = c.positions {
                let t = i.track.state_text(i.epoch, crate::track::POS_RATES_HZ[r]);
                self.send(&mut c, t);
            }
            i.clients.insert(id, c);
            // the new client's first position frame starts its stream
            if let Some(r) = pos_idx {
                i.track_reset[r] = true;
            }
        }
        Ok(ClientHandle {
            id,
            rate_hz,
            protocol,
            slot,
            rx,
        })
    }

    pub fn subscribe(
        &self,
        id: u64,
        requested: Option<Vec<String>>,
        rate_hz: Option<u16>,
        comparison: Option<bool>,
        positions: Option<PosOptin>,
    ) -> Result<(), &'static str> {
        let pos_idx = match positions {
            Some(PosOptin { on: true, hz }) => {
                Some(Some(pos_rate_index(hz).ok_or("bad_positions_rate")?))
            }
            Some(PosOptin { on: false, .. }) => Some(None),
            None => None,
        };
        let rate_idx = match rate_hz {
            Some(r) => Some(rate_index(r).ok_or("bad_rate")?),
            None => None,
        };
        let mut i = self.lock();
        let Some(mut c) = i.clients.remove(&id) else {
            return Err("gone");
        };
        if let Some(r) = rate_idx {
            c.rate_idx = r;
            c.slot.clear();
        }
        c.requested = requested;
        c.subscribed = self.subscription(i.session.as_ref(), &c.requested);
        if let Some(t) = self.schema_text(&i, &c) {
            self.send(&mut c, t);
        }
        if let Some(t) = self.snapshot_text(&i, &c) {
            self.send(&mut c, t);
        }
        if let Some(on) = comparison {
            let on = on && c.protocol >= 2;
            if on && !c.comparison {
                for t in self.cmp_resync_texts(&i) {
                    self.send(&mut c, t);
                }
            }
            if !on {
                c.slot.clear_cmp();
            }
            c.comparison = on;
        }
        if let Some(p) = pos_idx {
            let p = p.filter(|_| c.protocol >= 2);
            if let Some(r) = p
                && c.positions != Some(r)
            {
                let t = i.track.state_text(i.epoch, crate::track::POS_RATES_HZ[r]);
                self.send(&mut c, t);
                i.track_reset[r] = true;
            }
            if p.is_none() {
                c.slot.clear_pos();
            }
            c.positions = p;
        }
        i.clients.insert(id, c);
        Ok(())
    }

    /// Subscription bitmap for encoding (by channel index).
    pub fn subscribed(&self, id: u64) -> Arc<Vec<bool>> {
        self.lock()
            .clients
            .get(&id)
            .map(|c| c.subscribed.clone())
            .unwrap_or_default()
    }

    /// Current epoch (writer tasks drop frames of other epochs).
    pub fn epoch(&self) -> u32 {
        self.lock().epoch
    }

    /// Queue a reliable message for one client.
    pub fn send_to(&self, id: u64, t: Text) {
        let mut i = self.lock();
        if let Some(mut c) = i.clients.remove(&id) {
            self.send(&mut c, t);
            i.clients.insert(id, c);
        }
    }

    pub fn unregister(&self, id: u64) {
        let mut i = self.lock();
        if i.clients.remove(&id).is_some() {
            self.broadcast_state(&mut i);
        }
    }

    /// Close WebSockets of a logged-out session (`target`), or of every
    /// session except `keep` (`target = None`, revoke-all).
    pub fn revoke_session(&self, target: Option<&TokenHash>, keep: Option<&TokenHash>) {
        let i = self.lock();
        for c in i.clients.values() {
            let Some(s) = &c.session else { continue };
            let hit = match target {
                Some(t) => t == s,
                None => keep != Some(s),
            };
            if hit {
                c.slot.kill(CLOSE_AUTH);
            }
        }
    }

    // ---------------------------------------------------------------- ticks

    /// Called at 60 Hz wall time; flushes the 30 Hz stream every 2nd tick.
    pub fn tick(&self, n: u64) {
        let now_us = self.now_us();
        let mut i = self.lock();
        self.live_tick(&mut i, n);
        for (r, &rate_hz) in RATE_HZ.iter().enumerate() {
            if r == 1 && !n.is_multiple_of(2) {
                continue;
            }
            let has_data = i.acc[r].iter().any(|a| !a.samples.is_empty());
            if i.lifecycle != Lifecycle::Playing && !has_data {
                continue;
            }
            let mut blocks = Vec::new();
            let mut oldest = u64::MAX;
            for (ch, a) in i.acc[r].iter_mut().enumerate() {
                if a.samples.is_empty() {
                    continue;
                }
                let acc = std::mem::take(a);
                oldest = oldest.min(acc.oldest_ingest_us);
                let samples = decimate(&acc.samples, K_PER_FRAME);
                let decimated = acc.represented as usize > samples.len();
                if decimated {
                    self.stats.decimated_blocks.fetch_add(1, Ordering::Relaxed);
                }
                blocks.push(FrameBlock {
                    channel: ch as u32,
                    decimated,
                    represented: acc.represented,
                    samples,
                });
            }
            i.seq[r] += 1;
            let frame = Arc::new(HubFrame {
                epoch: i.epoch,
                rate_hz,
                seq: i.seq[r],
                position_ns: i.position_ns,
                flush_us: now_us,
                oldest_ingest_us: if oldest == u64::MAX { 0 } else { oldest },
                blocks,
            });
            self.stats.frames[r].fetch_add(1, Ordering::Relaxed);
            for c in i.clients.values() {
                if !c.dead && c.rate_idx == r {
                    c.slot.push_frame(frame.clone());
                }
            }
            let pos = i.position_ns;
            if let Some(cf) = i.cmp.flush(r, pos) {
                let cf = Arc::new(cf);
                for c in i.clients.values() {
                    if !c.dead && c.comparison && c.rate_idx == r {
                        c.slot.push_cmp_frame(cf.clone());
                    }
                }
            }
            i.last_frame = Some(Instant::now());
        }
        self.tick_positions(&mut i, n);
        if n.is_multiple_of(60) {
            self.heartbeat(&mut i, now_us);
        }
    }

    /// Position frames (ADR-0010): 20 Hz on every 3rd and 10 Hz on every
    /// 6th 60 Hz tick, computed once per rate from the replay position and
    /// pushed into each opted-in client's one-frame slot.
    fn tick_positions(&self, i: &mut Inner, n: u64) {
        if !i.track.available()
            || matches!(
                i.lifecycle,
                Lifecycle::Idle | Lifecycle::Loading | Lifecycle::Error
            )
        {
            return;
        }
        for (r, every) in [(0usize, 3u64), (1, 6)] {
            if !n.is_multiple_of(every)
                || !i
                    .clients
                    .values()
                    .any(|c| !c.dead && c.positions == Some(r))
            {
                continue;
            }
            let reset = std::mem::replace(&mut i.track_reset[r], false);
            i.track_seq[r] += 1;
            let (epoch, pos, seq) = (i.epoch, i.position_ns, i.track_seq[r]);
            let track = i.track.clone();
            let Some(f) = track.frame(epoch, pos, seq, &mut i.track_cont[r], reset) else {
                continue;
            };
            let mut b = Vec::with_capacity(telemetry_track::position::MAX_POS_FRAME);
            telemetry_track::position::encode(&f, &mut b);
            let b = Arc::new(b);
            self.stats.position_frames.fetch_add(1, Ordering::Relaxed);
            for c in i.clients.values() {
                if !c.dead && c.positions == Some(r) {
                    c.slot.push_pos(b.clone());
                }
            }
        }
    }

    /// Prepare the track map for the loaded session (blocking worker) and
    /// tell opted-in clients. Dropped if another session was loaded
    /// meanwhile.
    pub async fn reload_track(self: &Arc<Self>) {
        if self.is_live() {
            return; // the live map is unavailable (ADR-0014 §10)
        }
        let (load_seq, session) = {
            let i = self.lock();
            (i.load_seq, i.session.as_ref().map(|s| s.session.clone()))
        };
        let root = self.catalog.root().to_path_buf();
        let field = self.limits.synthetic_field;
        let Ok(p) = tokio::task::spawn_blocking(move || {
            crate::track::prepare(&root, session.as_ref(), field)
        })
        .await
        else {
            return;
        };
        let mut i = self.lock();
        if i.load_seq != load_seq {
            return;
        }
        i.track = Arc::new(p);
        i.track_reset = [true, true];
        i.track_cont = Default::default();
        for c in i.clients.values() {
            c.slot.clear_pos();
        }
        let ids: Vec<u64> = i.clients.keys().copied().collect();
        for id in ids {
            let Some(mut c) = i.clients.remove(&id) else {
                continue;
            };
            if let Some(r) = c.positions {
                let t = i.track.state_text(i.epoch, crate::track::POS_RATES_HZ[r]);
                self.send(&mut c, t);
            }
            i.clients.insert(id, c);
        }
    }

    /// The current geometry, if `id` is it (served to browsers).
    pub fn track_geometry(&self, id: &str) -> Option<Arc<crate::track::GeometryEntry>> {
        let i = self.lock();
        i.track.geometry.as_ref().filter(|g| g.id == id).cloned()
    }

    fn heartbeat(&self, i: &mut Inner, now_us: u64) {
        let ids: Vec<u64> = i.clients.keys().copied().collect();
        for id in ids {
            let Some(mut c) = i.clients.remove(&id) else {
                continue;
            };
            if let Some(h) = &c.session
                && self.auth.lookup_hash(h, false).is_none()
            {
                c.dead = true;
                c.slot.kill(CLOSE_AUTH);
            }
            let t = json(&serde_json::json!({
                "type": "heartbeat",
                "epoch": i.epoch,
                "position_ns": i.position_ns,
                "frame_seq": i.seq[c.rate_idx],
                "server_us": now_us,
                "lifecycle": i.lifecycle,
            }));
            self.send(&mut c, t);
            i.clients.insert(id, c);
        }
    }

    // ----------------------------------------------------------------- pump

    fn on_event(&self, generation: u64, ev: SourceEvent) {
        let now_us = self.now_us();
        let mut i = self.lock();
        if i.generation != generation {
            return; // stale pump of a replaced source
        }
        match ev {
            SourceEvent::Header(_) => {
                i.headers_seen += 1;
                if i.headers_seen > 1 {
                    // Reconnect: fresh epoch, schema and snapshot.
                    self.stats.reconnects.fetch_add(1, Ordering::Relaxed);
                    self.bump_epoch(&mut i);
                    i.source_connected = true;
                    self.broadcast_state(&mut i);
                    self.broadcast_schema(&mut i, true);
                }
            }
            SourceEvent::Samples(v) => {
                let t_max = self.ingest_samples(&mut i, &v, now_us);
                if let Some(t) = t_max
                    && i.cmp.epoch == i.epoch
                {
                    let texts = i.cmp.advance(t);
                    self.broadcast_cmp(&mut i, texts);
                }
            }
            SourceEvent::Gap {
                channels, from_ns, ..
            } => Self::ingest_gap(&mut i, channels, from_ns, now_us),
            SourceEvent::Disconnected { at_ns } => {
                for r in 0..2 {
                    for a in i.acc[r].iter_mut() {
                        a.push(WireSample::gap(at_ns), now_us);
                    }
                }
                i.source_connected = false;
                self.broadcast_state(&mut i);
            }
            SourceEvent::Paused { at_ns } => {
                i.paused = true;
                i.position_ns = at_ns.max(0);
                if i.lifecycle != Lifecycle::Seeking {
                    i.lifecycle = Lifecycle::Paused;
                }
                self.broadcast_state(&mut i);
            }
            SourceEvent::Resumed { .. } => {
                i.paused = false;
                if i.lifecycle != Lifecycle::Seeking {
                    i.lifecycle = Lifecycle::Playing;
                }
                self.broadcast_state(&mut i);
            }
            SourceEvent::Seeked { to_ns, .. } => {
                self.bump_epoch(&mut i);
                i.position_ns = to_ns;
                i.lifecycle = if i.paused {
                    Lifecycle::Paused
                } else {
                    Lifecycle::Playing
                };
                self.broadcast_state(&mut i);
                self.broadcast_schema(&mut i, false);
            }
            SourceEvent::SpeedChanged { speed } => {
                if let Some(Speed::Factor(f)) = Speed::parse(&speed) {
                    i.speed = f;
                }
                self.broadcast_state(&mut i);
            }
            SourceEvent::Looped { .. } => {
                self.bump_epoch(&mut i);
                i.position_ns = 0;
                self.broadcast_state(&mut i);
                self.broadcast_schema(&mut i, false);
            }
            SourceEvent::Ended { reason } => {
                match reason {
                    EndReason::Completed => {
                        i.lifecycle = Lifecycle::Ended;
                        let texts = i.cmp.finish();
                        self.broadcast_cmp(&mut i, texts);
                    }
                    EndReason::Cancelled => {
                        i.lifecycle = Lifecycle::Ready;
                    }
                    EndReason::Error(m) => {
                        i.lifecycle = Lifecycle::Error;
                        i.error = Some(format!("replay error: {m}"));
                    }
                }
                i.paused = false;
                self.broadcast_state(&mut i);
            }
        }
    }

    /// Append samples to the accumulators; returns the newest sample time.
    fn ingest_samples(
        &self,
        i: &mut Inner,
        v: &[telemetry_core::source::Sample],
        now_us: u64,
    ) -> Option<i64> {
        self.stats
            .samples_in
            .fetch_add(v.len() as u64, Ordering::Relaxed);
        let nch = i.acc[0].len();
        let t_max = v.iter().map(|s| s.t_ns).max();
        for s in v {
            let ch = s.channel as usize;
            if ch >= nch {
                continue;
            }
            let w = wire(s);
            i.acc[0][ch].push(w, now_us);
            i.acc[1][ch].push(w, now_us);
            if s.t_ns > i.position_ns {
                i.position_ns = s.t_ns;
            }
            if let Some(l) = i.live.as_mut()
                && let Some(slot) = l.latest.get_mut(ch)
            {
                *slot = Some((w.t_ns, w.value, w.validity));
            }
            let win = &mut i.rate_window[ch];
            if win.1 == i64::MIN {
                *win = (0, s.t_ns, s.t_ns);
            }
            win.0 += 1;
            win.2 = s.t_ns;
            if win.2 - win.1 >= RATE_WINDOW_NS {
                let hz = (win.0.saturating_sub(1)) as f64 * 1e9 / (win.2 - win.1) as f64;
                *win = (0, i64::MIN, i64::MIN);
                i.observed_hz[ch] = hz as f32;
            }
        }
        t_max
    }

    fn ingest_gap(i: &mut Inner, channels: Option<Vec<u32>>, from_ns: i64, now_us: u64) {
        let all: Vec<u32> = (0..i.acc[0].len() as u32).collect();
        for ch in channels.unwrap_or(all) {
            for r in 0..2 {
                if let Some(a) = i.acc[r].get_mut(ch as usize) {
                    a.push(WireSample::gap(from_ns), now_us);
                }
            }
        }
    }

    // ----------------------------------------------------------------- live

    /// Attach the live source (ADR-0014). The hub then has no replay: the
    /// source's events drive the session, the epochs and the lifecycle.
    /// At most one live source; it stays attached until shutdown.
    pub fn attach_live(self: &Arc<Self>, mut src: Box<dyn LiveSource>) -> std::io::Result<()> {
        let probe = src.probe();
        let stop = Arc::new(AtomicBool::new(false));
        let generation = {
            let mut i = self.lock();
            if i.live.is_some() || i.replay.is_some() || i.session.is_some() {
                return Err(std::io::Error::other("a source is already active"));
            }
            i.generation += 1;
            i.live = Some(LiveRt {
                status: probe.status(),
                probe,
                latest: Vec::new(),
                anchor: (0, Instant::now()),
                stop: stop.clone(),
                pump: None,
            });
            self.live_lifecycle(&mut i);
            self.broadcast_state(&mut i);
            i.generation
        };
        let hub = self.clone();
        let stop2 = stop.clone();
        let pump = std::thread::Builder::new()
            .name("simtel-live-pump".into())
            .spawn(move || {
                loop {
                    if stop2.load(Ordering::SeqCst) {
                        break;
                    }
                    match src.next_event(Duration::from_millis(50)) {
                        Ok(Some(ev)) => {
                            let end = matches!(ev, SourceEvent::Ended { .. });
                            hub.on_live_event(generation, ev);
                            if end {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => {
                            hub.on_live_closed(generation);
                            break;
                        }
                    }
                }
                // Dropping the source stops acquisition and its recorder.
                drop(src);
            })?;
        if let Some(l) = self.lock().live.as_mut() {
            l.pump = Some(pump);
        }
        Ok(())
    }

    /// Whether a live source is attached.
    pub fn is_live(&self) -> bool {
        self.lock().live.is_some()
    }

    /// Kind of the attached live source (`acevo`), if any.
    pub fn live_kind(&self) -> Option<String> {
        self.lock().live.as_ref().map(|l| l.status.kind.clone())
    }

    /// Lifecycle of the live source from its state and whether a session
    /// is open (ADR-0014 §6). Returns whether anything changed.
    fn live_lifecycle(&self, i: &mut Inner) -> bool {
        let Some(l) = i.live.as_ref() else {
            return false;
        };
        let has = i.session.is_some();
        let (life, error) = match l.status.state {
            LiveState::Unsupported => (Lifecycle::Error, Some(l.status.detail.clone())),
            LiveState::Waiting => (Lifecycle::Idle, None),
            LiveState::Disconnected if has => (Lifecycle::Ended, None),
            LiveState::Disconnected => (Lifecycle::Idle, None),
            LiveState::Paused if has => (Lifecycle::Paused, None),
            _ if has && i.source_connected => (Lifecycle::Playing, None),
            _ if has => (Lifecycle::Ended, None),
            _ => (Lifecycle::Idle, None),
        };
        let changed = i.lifecycle != life || i.error != error;
        i.lifecycle = life;
        i.error = error;
        i.paused = life == Lifecycle::Paused;
        changed
    }

    /// Refresh the cached source status (4 Hz from the tick) and advance
    /// the stream position with the monotonic clock between events.
    fn live_tick(&self, i: &mut Inner, n: u64) {
        let Some(l) = i.live.as_mut() else { return };
        if i.lifecycle == Lifecycle::Playing {
            let pos = l
                .anchor
                .0
                .saturating_add(i64::try_from(l.anchor.1.elapsed().as_nanos()).unwrap_or(i64::MAX));
            if pos > i.position_ns {
                i.position_ns = pos;
            }
        }
        if !n.is_multiple_of(15) {
            return;
        }
        let st = l.probe.status();
        if st != l.status {
            l.status = st;
            self.live_lifecycle(i);
            self.broadcast_state(i);
        }
    }

    fn on_live_event(&self, generation: u64, ev: SourceEvent) {
        let now_us = self.now_us();
        let mut i = self.lock();
        if i.generation != generation {
            return;
        }
        // The status is read with the event, so state and data agree.
        if let Some(l) = i.live.as_mut() {
            l.status = l.probe.status();
            l.anchor.1 = Instant::now();
        }
        match ev {
            SourceEvent::Header(h) => {
                // New source epoch: fresh session, schema and snapshot;
                // nothing of the previous epoch survives.
                self.stats.reconnects.fetch_add(1, Ordering::Relaxed);
                let meta = (*h.session).clone();
                let id = meta.id.clone();
                let mut item = crate::catalog::live_item(&meta);
                item.non_empty = true;
                let channels = meta
                    .channels
                    .iter()
                    .map(|d| telemetry_core::sample::ChannelData {
                        descriptor: d.clone(),
                        timestamps: telemetry_core::sample::Timestamps::Explicit(Vec::new()),
                        raw: telemetry_core::sample::RawValues::F64(Vec::new()),
                        validity: telemetry_core::sample::Validity::AllValid,
                    })
                    .collect();
                let loaded = LoadedSession::new(id.clone(), Session { meta, channels }, item, true);
                let n = loaded.infos.len();
                let g = i.cmp.generation;
                i.cmp = CmpState::default();
                i.cmp.generation = g.wrapping_add(1);
                i.load_seq += 1;
                self.cmpw.set_latest(ticket(i.cmp.generation, i.cmp.epoch));
                i.track = Arc::new(crate::track::TrackPrepared::live_unavailable(id.as_str()));
                i.session = Some(loaded);
                i.acc = [
                    (0..n).map(|_| ChanAcc::default()).collect(),
                    (0..n).map(|_| ChanAcc::default()).collect(),
                ];
                i.rate_window = vec![(0, i64::MIN, i64::MIN); n];
                i.observed_hz = vec![0.0; n];
                if let Some(l) = i.live.as_mut() {
                    l.latest = vec![None; n];
                }
                i.source_connected = true;
                self.bump_epoch(&mut i);
                self.live_lifecycle(&mut i);
                self.broadcast_state(&mut i);
                self.broadcast_schema(&mut i, true);
            }
            SourceEvent::Samples(v) => {
                self.ingest_samples(&mut i, &v, now_us);
                let pos = i.position_ns;
                if let Some(l) = i.live.as_mut() {
                    l.anchor.0 = pos;
                }
                if self.live_lifecycle(&mut i) {
                    self.broadcast_state(&mut i);
                }
            }
            SourceEvent::Gap {
                channels, from_ns, ..
            } => Self::ingest_gap(&mut i, channels, from_ns, now_us),
            SourceEvent::Disconnected { at_ns } => {
                Self::ingest_gap(&mut i, None, at_ns, now_us);
                i.source_connected = false;
                self.live_lifecycle(&mut i);
                self.broadcast_state(&mut i);
            }
            SourceEvent::Paused { .. } | SourceEvent::Resumed { .. } => {
                self.live_lifecycle(&mut i);
                self.broadcast_state(&mut i);
            }
            SourceEvent::Ended { .. } => {
                i.source_connected = false;
                self.live_lifecycle(&mut i);
                self.broadcast_state(&mut i);
            }
            SourceEvent::Seeked { .. }
            | SourceEvent::SpeedChanged { .. }
            | SourceEvent::Looped { .. } => {}
        }
    }

    fn on_live_closed(&self, generation: u64) {
        let mut i = self.lock();
        if i.generation == generation {
            i.source_connected = false;
            i.lifecycle = Lifecycle::Error;
            i.error = Some("the live source stopped unexpectedly".into());
            self.broadcast_state(&mut i);
        }
    }

    /// Stop the live pump (and with it acquisition) with a bounded wait.
    async fn stop_live(&self) -> bool {
        let pump = {
            let mut i = self.lock();
            let Some(l) = i.live.as_mut() else {
                return true;
            };
            l.stop.store(true, Ordering::SeqCst);
            // Events still in flight are ignored from now on.
            let p = l.pump.take();
            i.generation += 1;
            p
        };
        let Some(join) = pump else { return true };
        let waited = tokio::time::timeout(
            STOP_TIMEOUT,
            tokio::task::spawn_blocking(move || join.join().is_ok()),
        )
        .await;
        match waited {
            Ok(Ok(true)) => true,
            _ => {
                self.stats.stop_timeouts.fetch_add(1, Ordering::Relaxed);
                eprintln!("simtel serve: the live source did not stop within {STOP_TIMEOUT:?}");
                false
            }
        }
    }

    fn on_closed(&self, generation: u64) {
        let mut i = self.lock();
        if i.generation == generation
            && matches!(
                i.lifecycle,
                Lifecycle::Playing | Lifecycle::Paused | Lifecycle::Seeking
            )
        {
            i.lifecycle = Lifecycle::Error;
            i.error = Some("replay source closed unexpectedly".into());
            self.broadcast_state(&mut i);
        }
    }

    fn spawn_pump(
        self: &Arc<Self>,
        generation: u64,
        mut handle: telemetry_replay::ReplayHandle,
        stop: Arc<AtomicBool>,
    ) -> std::io::Result<JoinHandle<()>> {
        let hub = self.clone();
        std::thread::Builder::new()
            .name("simtel-pump".into())
            .spawn(move || {
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    match handle.next_event(Duration::from_millis(50)) {
                        Ok(Some(ev)) => {
                            let end = matches!(ev, SourceEvent::Ended { .. });
                            hub.on_event(generation, ev);
                            if end {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => {
                            hub.on_closed(generation);
                            break;
                        }
                    }
                }
                // Drop cancels, drains and joins the engine thread.
                drop(handle);
            })
    }

    // ------------------------------------------------------------- commands

    fn reject(&self, cmd: &Command, r: Reject) -> CommandResponse {
        match r {
            Reject::Busy => self.stats.rejects_busy.fetch_add(1, Ordering::Relaxed),
            Reject::StaleEpoch => self
                .stats
                .rejects_stale_epoch
                .fetch_add(1, Ordering::Relaxed),
            _ => self.stats.rejects_other.fetch_add(1, Ordering::Relaxed),
        };
        let mut i = self.lock();
        i.last_command = Some(LastCommand {
            id: cmd.id.clone(),
            op: cmd.op.clone(),
            result: format!("rejected: {}", r.code()),
        });
        let state = serde_json::to_value(self.state_msg(&i)).unwrap_or_default();
        CommandResponse {
            id: cmd.id.clone(),
            result: "rejected",
            reason: Some(r.code()),
            state,
        }
    }

    fn ok(&self, cmd: &Command, result: &'static str) -> CommandResponse {
        let mut i = self.lock();
        i.last_command = Some(LastCommand {
            id: cmd.id.clone(),
            op: cmd.op.clone(),
            result: result.into(),
        });
        self.broadcast_state(&mut i);
        let state = serde_json::to_value(self.state_msg(&i)).unwrap_or_default();
        CommandResponse {
            id: cmd.id.clone(),
            result,
            reason: None,
            state,
        }
    }

    fn try_control(&self, c: Control) -> Result<(), Reject> {
        self.try_control_set(c, None)
    }

    /// Send a control and, if accepted, set the lifecycle under the same
    /// lock, so the pump cannot apply the engine's answer (e.g. `Seeked`)
    /// in between and have it overwritten.
    fn try_control_set(&self, c: Control, then: Option<Lifecycle>) -> Result<(), Reject> {
        let mut i = self.lock();
        let Some(r) = i.replay.as_ref() else {
            return Err(Reject::NotReady);
        };
        match r.controller.try_send(c) {
            Ok(()) => {
                if let Some(l) = then {
                    i.lifecycle = l;
                }
                Ok(())
            }
            Err(ControlError::Full(_)) => Err(Reject::Busy),
            Err(ControlError::Closed(_)) => Err(Reject::SourceEnded),
        }
    }

    /// Validate and apply a replay command (role/CSRF already checked).
    pub async fn command(self: &Arc<Self>, cmd: Command) -> CommandResponse {
        if !valid_command_id(&cmd.id) {
            let mut c = cmd;
            c.id = "invalid".into();
            return self.reject(&c, Reject::Invalid);
        }
        let Ok(_guard) = self.control.try_lock() else {
            return self.reject(&cmd, Reject::Busy);
        };
        if self.is_live() {
            // A live source has no transport: nothing to select, play or seek.
            return self.reject(&cmd, Reject::LiveSource);
        }
        if cmd.op == "select" {
            return self.cmd_select(&cmd).await;
        }
        if cmd.op == "stop" {
            if let Err(r) = self.check_session(&cmd) {
                return self.reject(&cmd, r);
            }
            self.stop_current().await;
            {
                let mut i = self.lock();
                if i.session.is_some() {
                    i.generation += 1;
                    self.bump_epoch(&mut i);
                    i.lifecycle = Lifecycle::Ready;
                    i.paused = false;
                    i.position_ns = 0;
                    self.broadcast_state(&mut i);
                    self.broadcast_schema(&mut i, false);
                }
            }
            return self.ok(&cmd, "applied");
        }
        if let Err(r) = self.check_session(&cmd) {
            return self.reject(&cmd, r);
        }
        let needs_epoch = matches!(cmd.op.as_str(), "pause" | "resume" | "seek" | "restart");
        if needs_epoch {
            match cmd.epoch {
                None => return self.reject(&cmd, Reject::Invalid),
                Some(e) if e != self.epoch() => return self.reject(&cmd, Reject::StaleEpoch),
                _ => {}
            }
        }
        let lifecycle = self.lock().lifecycle;
        let res: Result<&'static str, Reject> = match cmd.op.as_str() {
            "play" => match lifecycle {
                Lifecycle::Ready | Lifecycle::Ended => {
                    let pos = if lifecycle == Lifecycle::Ended {
                        0
                    } else {
                        self.lock().position_ns
                    };
                    self.start_replay(pos).await.map(|_| "applied")
                }
                Lifecycle::Paused => self.try_control(Control::Resume).map(|_| "accepted"),
                Lifecycle::Playing => Ok("applied"),
                Lifecycle::Seeking => self.try_control(Control::Resume).map(|_| "accepted"),
                _ => Err(Reject::NotReady),
            },
            "pause" => match lifecycle {
                Lifecycle::Playing | Lifecycle::Seeking => {
                    self.try_control(Control::Pause).map(|_| "accepted")
                }
                Lifecycle::Paused => Ok("applied"),
                _ => Err(Reject::NotReady),
            },
            "resume" => match lifecycle {
                Lifecycle::Paused | Lifecycle::Seeking => {
                    self.try_control(Control::Resume).map(|_| "accepted")
                }
                Lifecycle::Playing => Ok("applied"),
                _ => Err(Reject::NotReady),
            },
            "seek" => {
                let duration = self
                    .lock()
                    .session
                    .as_ref()
                    .map_or(0, |s| s.item.duration_ns);
                match cmd.position_ns {
                    Some(p) if p.is_finite() && p >= 0.0 && p <= duration as f64 => {
                        let p = p as i64;
                        match lifecycle {
                            Lifecycle::Playing | Lifecycle::Paused | Lifecycle::Seeking => self
                                .try_control_set(Control::Seek(p), Some(Lifecycle::Seeking))
                                .map(|_| "accepted"),
                            Lifecycle::Ready | Lifecycle::Ended => {
                                let mut i = self.lock();
                                if lifecycle == Lifecycle::Ended {
                                    i.generation += 1;
                                }
                                self.bump_epoch(&mut i);
                                i.position_ns = p;
                                i.lifecycle = Lifecycle::Ready;
                                self.broadcast_state(&mut i);
                                self.broadcast_schema(&mut i, false);
                                Ok("applied")
                            }
                            _ => Err(Reject::NotReady),
                        }
                    }
                    _ => Err(Reject::Invalid),
                }
            }
            "speed" => match cmd.speed {
                Some(s) if SPEEDS.contains(&s) => match lifecycle {
                    Lifecycle::Playing | Lifecycle::Paused | Lifecycle::Seeking => self
                        .try_control(Control::SetSpeed(Speed::Factor(s)))
                        .map(|_| "accepted"),
                    Lifecycle::Ready | Lifecycle::Ended => {
                        self.lock().speed = s;
                        Ok("applied")
                    }
                    _ => Err(Reject::NotReady),
                },
                _ => Err(Reject::Invalid),
            },
            "restart" => match lifecycle {
                Lifecycle::Playing | Lifecycle::Paused | Lifecycle::Seeking => {
                    match self.try_control_set(Control::Seek(0), Some(Lifecycle::Seeking)) {
                        Ok(()) => self.try_control(Control::Resume).map(|_| "accepted"),
                        Err(e) => Err(e),
                    }
                }
                Lifecycle::Ready | Lifecycle::Ended => {
                    self.start_replay(0).await.map(|_| "applied")
                }
                _ => Err(Reject::NotReady),
            },
            _ => Err(Reject::Invalid),
        };
        match res {
            Ok(r) => self.ok(&cmd, r),
            Err(r) => self.reject(&cmd, r),
        }
    }

    fn check_session(&self, cmd: &Command) -> Result<(), Reject> {
        let i = self.lock();
        let Some(s) = i.session.as_ref() else {
            return Err(Reject::NotReady);
        };
        match &cmd.session_id {
            Some(id) if id == s.id.as_str() => Ok(()),
            Some(_) => Err(Reject::WrongSession),
            None => Err(Reject::Invalid),
        }
    }

    async fn cmd_select(self: &Arc<Self>, cmd: &Command) -> CommandResponse {
        let Some(id) = cmd.session_id.as_deref().and_then(SessionId::parse) else {
            return self.reject(cmd, Reject::Invalid);
        };
        let r = self.select(id).await;
        if r.is_ok() {
            self.reload_track().await;
            self.reload_comparison().await;
        }
        match r {
            Ok(()) => self.ok(cmd, "applied"),
            Err(r) => self.reject(cmd, r),
        }
    }

    /// Select (load) a session. Used by commands and by `--session`.
    async fn select(self: &Arc<Self>, id: SessionId) -> Result<(), Reject> {
        let cat = self.catalog.clone();
        let id2 = id.clone();
        let items = tokio::task::spawn_blocking(move || cat.list())
            .await
            .map_err(|_| Reject::Busy)?
            .map_err(|_| Reject::Invalid)?;
        let Some(item) = items.iter().find(|i| i.id == id2.as_str()).cloned() else {
            return Err(Reject::Invalid);
        };
        if item.total_samples > self.limits.max_session_samples {
            return Err(Reject::TooLarge);
        }
        self.stop_current().await;
        {
            let mut i = self.lock();
            i.generation += 1;
            i.load_seq += 1;
            i.session = None;
            i.track = Arc::new(crate::track::TrackPrepared::inactive());
            i.lifecycle = Lifecycle::Loading;
            i.error = None;
            i.position_ns = 0;
            self.bump_epoch(&mut i);
            self.broadcast_state(&mut i);
        }
        let cat = self.catalog.clone();
        let loaded = tokio::task::spawn_blocking(move || cat.load(&id2)).await;
        let session = match loaded {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                let mut i = self.lock();
                i.lifecycle = Lifecycle::Error;
                i.error = Some(match e {
                    CatalogError::NotFound => "session not found".into(),
                    CatalogError::Store(_) => "session could not be loaded (see server log)".into(),
                });
                if let CatalogError::Store(e) = &e {
                    // Store errors can contain file paths: log a category only.
                    eprintln!(
                        "simtel serve: load {id} failed: {}",
                        crate::catalog::redact(e)
                    );
                }
                self.broadcast_state(&mut i);
                return Err(Reject::NotReady);
            }
            Err(_) => {
                // The blocking load task failed (panicked): do not leave the
                // source in Loading without a session.
                let mut i = self.lock();
                i.lifecycle = Lifecycle::Error;
                i.error = Some("session could not be loaded (internal error)".into());
                self.broadcast_state(&mut i);
                return Err(Reject::NotReady);
            }
        };
        let loaded = LoadedSession::new(id, session, item, false);
        let n = loaded.infos.len();
        let mut i = self.lock();
        i.generation += 1;
        // The previous session's comparison inputs must not be replayed
        // against the new session; the new ones are prepared after loading.
        let g = i.cmp.generation;
        i.cmp = CmpState::default();
        i.cmp.generation = g.wrapping_add(1);
        i.load_seq += 1;
        // a rebuild for the previous session is obsolete now
        self.cmpw.set_latest(ticket(i.cmp.generation, i.cmp.epoch));
        i.session = Some(loaded);
        i.acc = [
            (0..n).map(|_| ChanAcc::default()).collect(),
            (0..n).map(|_| ChanAcc::default()).collect(),
        ];
        i.rate_window = vec![(0, i64::MIN, i64::MIN); n];
        i.observed_hz = vec![0.0; n];
        self.bump_epoch(&mut i);
        i.lifecycle = Lifecycle::Ready;
        i.paused = false;
        i.position_ns = 0;
        self.broadcast_state(&mut i);
        self.broadcast_schema(&mut i, true);
        Ok(())
    }

    async fn start_replay(self: &Arc<Self>, pos: i64) -> Result<(), Reject> {
        self.stop_current().await;
        let mut i = self.lock();
        let Some(s) = i.session.as_ref() else {
            return Err(Reject::NotReady);
        };
        if !s.item.non_empty {
            return Err(Reject::NotReady);
        }
        let mut cfg = ReplayConfig {
            speed: Speed::Factor(i.speed),
            ..ReplayConfig::default()
        };
        if pos > 0 {
            cfg.scripted.push(ScheduledControl {
                at_clock_ns: 0,
                control: Control::Seek(pos),
            });
        }
        let handle = telemetry_replay::spawn(
            s.session.clone(),
            cfg,
            telemetry_replay::clock::RealClock::new(),
        )
        .map_err(|_| Reject::NotReady)?;
        i.generation += 1;
        let generation = i.generation;
        let controller = handle.controller();
        let stop = Arc::new(AtomicBool::new(false));
        let Ok(pump) = self.spawn_pump(generation, handle, stop.clone()) else {
            // Spawning the pump thread failed; the engine handle was dropped
            // (cancelled). Stay Ready rather than claim Playing.
            return Err(Reject::Busy);
        };
        self.bump_epoch(&mut i);
        i.headers_seen = 0;
        i.source_connected = true;
        i.paused = false;
        i.lifecycle = Lifecycle::Playing;
        i.position_ns = pos;
        i.error = None;
        i.replay = Some(ActiveReplay {
            controller,
            pump: Some(pump),
            stop,
        });
        self.broadcast_state(&mut i);
        self.broadcast_schema(&mut i, false);
        Ok(())
    }

    /// Cancel the active replay (out of band, works with saturated queues)
    /// and join its threads on a blocking worker with a bounded wait.
    async fn stop_current(&self) -> bool {
        let active = {
            let mut i = self.lock();
            let a = i.replay.take();
            if a.is_some() {
                // Stale events of the old pump are ignored from now on.
                i.generation += 1;
            }
            a
        };
        let Some(mut a) = active else {
            return true;
        };
        a.controller.cancel();
        a.stop.store(true, Ordering::SeqCst);
        let Some(join) = a.pump.take() else {
            return true;
        };
        let waited = tokio::time::timeout(
            STOP_TIMEOUT,
            tokio::task::spawn_blocking(move || join.join().is_ok()),
        )
        .await;
        match waited {
            Ok(Ok(true)) => true,
            _ => {
                self.stats.stop_timeouts.fetch_add(1, Ordering::Relaxed);
                eprintln!("simtel serve: replay did not stop within {STOP_TIMEOUT:?}");
                false
            }
        }
    }

    /// In-process owner control at startup (`--session`, `--autoplay`).
    pub async fn startup_select(self: &Arc<Self>, id: &str, autoplay: bool) -> Result<(), String> {
        let sid = SessionId::parse(id).ok_or_else(|| format!("invalid session id {id:?}"))?;
        if self.is_live() {
            return Err("a live source is attached; --session is not available".into());
        }
        let _g = self.control.lock().await;
        self.select(sid)
            .await
            .map_err(|r| format!("cannot select {id}: {}", r.code()))?;
        self.reload_track().await;
        self.reload_comparison().await;
        if autoplay {
            self.start_replay(0)
                .await
                .map_err(|r| format!("cannot start {id}: {}", r.code()))?;
        }
        Ok(())
    }

    /// Stop the source and close every client. Returns whether the replay
    /// stopped within the bound.
    pub async fn shutdown(&self) -> bool {
        // cancel a running rebuild (next 2 s chunk) and stop the worker
        let w = self.cmpw.clone();
        let _ = tokio::task::spawn_blocking(move || w.shutdown()).await;
        let stopped = self.stop_current().await & self.stop_live().await;
        let i = self.lock();
        for c in i.clients.values() {
            c.slot.kill(CLOSE_SHUTDOWN);
        }
        stopped
    }

    pub fn client_count(&self) -> usize {
        self.lock().clients.len()
    }

    /// Bounded diagnostics snapshot.
    pub fn diagnostics(&self) -> serde_json::Value {
        // Read /proc before taking the hub lock so the tick is never delayed
        // by file I/O.
        let process = crate::diag::process();
        let probe = self.lock().live.as_ref().map(|l| l.probe.clone());
        let live = probe.map(|p| p.diagnostics());
        let i = self.lock();
        let channels: Vec<serde_json::Value> = i
            .session
            .as_ref()
            .map(|s| {
                s.infos
                    .iter()
                    .take(256)
                    .zip(i.observed_hz.iter())
                    .map(|(c, hz)| {
                        serde_json::json!({"id": c.id, "nominal_hz": c.nominal_hz, "observed_hz": hz})
                    })
                    .collect()
            })
            .unwrap_or_default();
        let clients: Vec<serde_json::Value> = i
            .clients
            .iter()
            .map(|(id, c)| {
                serde_json::json!({
                    "id": id,
                    "rate_hz": RATE_HZ[c.rate_idx],
                    "role": c.role,
                    "frames_sent": c.slot.sent_frames.load(Ordering::Relaxed),
                    "frames_replaced": c.slot.replaced.load(Ordering::Relaxed),
                    "reliable_high_water": c.slot.reliable_high_water.load(Ordering::Relaxed),
                    "subscribed": c.subscribed.iter().filter(|b| **b).count(),
                    "connected_s": c.connected.elapsed().as_secs(),
                })
            })
            .collect();
        let st = &self.stats;
        serde_json::json!({
            "source": {
                "lifecycle": i.lifecycle,
                "generation": i.generation,
                "epoch": i.epoch,
                "position_ns": i.position_ns,
                "session_id": i.session.as_ref().map(|s| s.id.as_str().to_string()),
            },
            "samples_in": st.samples_in.load(Ordering::Relaxed),
            "frames": {"60": st.frames[0].load(Ordering::Relaxed), "30": st.frames[1].load(Ordering::Relaxed)},
            "decimated_blocks": st.decimated_blocks.load(Ordering::Relaxed),
            "channels": channels,
            "clients": clients,
            "client_limit": self.limits.max_clients,
            "clients_rejected": st.clients_rejected.load(Ordering::Relaxed),
            "slow_disconnects": st.slow_disconnects.load(Ordering::Relaxed),
            "write_timeouts": st.write_timeouts.load(Ordering::Relaxed),
            "incoming_throttled": st.incoming_throttled.load(Ordering::Relaxed),
            "control_rejects": {
                "busy": st.rejects_busy.load(Ordering::Relaxed),
                "stale_epoch": st.rejects_stale_epoch.load(Ordering::Relaxed),
                "other": st.rejects_other.load(Ordering::Relaxed),
            },
            "source_reconnects": st.reconnects.load(Ordering::Relaxed),
            "stop_timeouts": st.stop_timeouts.load(Ordering::Relaxed),
            "pairing_failures": self.auth.pairing_failures.load(Ordering::Relaxed),
            "auth_sessions": self.auth.session_count(),
            "last_frame_age_ms": i.last_frame.map(|t| t.elapsed().as_millis() as u64),
            "comparison": {
                "status": i.cmp.status(),
                "generation": i.cmp.generation,
                "epoch": i.cmp.epoch,
                "stats": i.cmp.stats,
                "worker": self.cmpw.stats(),
            },
            "track": {
                "status": i.track.status,
                "geometry": i.track.geometry.as_ref().map(|g| g.id.clone()),
                "source": i.track.source.as_ref().map(|s| s.map.name),
                "opponents": i.track.opponents,
                "position_frames": st.position_frames.load(Ordering::Relaxed),
                "position_clients": i.clients.values().filter(|c| !c.dead && c.positions.is_some()).count(),
            },
            "allocator": crate::memory::config(),
            "process": process,
            "live": live,
        })
    }
}
