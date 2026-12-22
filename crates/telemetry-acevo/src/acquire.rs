//! Read-only acquisition engine (ADR-0014 §1, §4).
//!
//! One loop polls every configured region at a fixed rate and hands each
//! observation to its sinks (recorder, decoder). Sinks must not block:
//! they push into bounded queues. The loop never waits for the simulator:
//! a region that cannot be opened is retried, a region that disappears is
//! reported and retried, and a region that stops changing is reopened
//! periodically, because an open handle keeps a dead producer's mapping
//! readable forever.

use crate::abi::{AbiProfile, RegionId};
use crate::recorder::Ticker;
use crate::region::{Consistency, CounterSpec, RegionSource, snapshot};
use serde::Serialize;
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// One region to acquire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionCfg {
    /// Identifier in recordings (`physics`, `graphics`, `static`).
    pub id: String,
    pub mapping_name: String,
    /// Used only to classify the consistency of a copy; never to
    /// suppress data.
    pub counter: Option<CounterSpec>,
    /// Upper bound on bytes copied per observation.
    pub max_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct AcquireConfig {
    pub regions: Vec<RegionCfg>,
    pub rate_hz: u32,
    /// Copy attempts while the counter moves.
    pub retries: u32,
    /// Wait between attempts to open a missing region.
    pub open_retry_ns: u64,
    /// A region unchanged for this long is closed and reopened.
    pub reopen_stale_ns: u64,
    /// `Unavailable` is repeated at most this often while a region is gone.
    pub unavailable_repeat_ns: u64,
    pub max_ticks: Option<u64>,
}

/// Highest supported polling rate. The producer updates physics at a few
/// hundred hertz; faster polling only yields duplicates.
pub const MAX_RATE_HZ: u32 = 1000;
/// Defensive bound per region copy.
pub const MAX_REGION_BYTES: usize = 1 << 20;

impl AcquireConfig {
    /// The three regions of a ledger, with its mapping names.
    pub fn for_profile(p: &AbiProfile, rate_hz: u32) -> AcquireConfig {
        AcquireConfig::for_profile_with_prefix(p, p.mapping_prefix, rate_hz)
    }

    /// As [`Self::for_profile`] with another name prefix (synthetic
    /// producers in tests; never another simulator).
    pub fn for_profile_with_prefix(p: &AbiProfile, prefix: &str, rate_hz: u32) -> AcquireConfig {
        AcquireConfig {
            regions: RegionId::ALL
                .iter()
                .map(|&r| {
                    let a = p.region(r);
                    RegionCfg {
                        id: r.as_str().to_string(),
                        mapping_name: format!("{prefix}{}", a.name),
                        counter: a.counter.map(|offset| CounterSpec { offset, width: 4 }),
                        max_bytes: MAX_REGION_BYTES,
                    }
                })
                .collect(),
            rate_hz,
            retries: 3,
            open_retry_ns: 1_000_000_000,
            reopen_stale_ns: 2_000_000_000,
            unavailable_repeat_ns: 1_000_000_000,
            max_ticks: None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.rate_hz == 0 || self.rate_hz > MAX_RATE_HZ {
            return Err(format!("rate must be 1..={MAX_RATE_HZ} Hz"));
        }
        if self.regions.is_empty() || self.regions.len() > 16 {
            return Err("1..=16 regions required".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for r in &self.regions {
            if r.id.is_empty() || !ids.insert(&r.id) {
                return Err(format!("empty or duplicate region id {:?}", r.id));
            }
            if r.mapping_name.is_empty() || r.mapping_name.len() > 256 {
                return Err(format!("region {}: invalid mapping name", r.id));
            }
            if r.max_bytes == 0 || r.max_bytes > MAX_REGION_BYTES {
                return Err(format!("region {}: max_bytes out of range", r.id));
            }
        }
        Ok(())
    }
}

/// Opens regions by name. `Err` means "not there (now)".
pub trait RegionProvider: Send {
    fn open(&mut self, mapping_name: &str) -> io::Result<Box<dyn RegionSource>>;
}

#[derive(Clone, Copy, Debug)]
pub enum ObsKind<'a> {
    /// The region became readable (first open, or reopened with another
    /// size).
    Opened { observed: usize, captured: usize },
    Data {
        bytes: &'a [u8],
        /// Differs from the previous observation of this region.
        changed: bool,
        consistency: Consistency,
        counter: Option<i64>,
    },
    /// The region is not readable.
    Unavailable { reason: &'a str },
    /// The tick was late by more than one period.
    Overrun { late_ns: u64 },
}

#[derive(Clone, Copy, Debug)]
pub struct Observation<'a> {
    /// Index into `AcquireConfig::regions`; `None` for `Overrun`.
    pub region: Option<usize>,
    /// Monotonic capture time.
    pub mono_ns: u64,
    pub kind: ObsKind<'a>,
}

/// Consumer of observations, called on the acquisition thread. Must
/// return quickly and must not block.
pub trait ObsSink {
    fn observe(&mut self, o: &Observation<'_>);
    /// Acquisition ended.
    fn finish(&mut self, _reason: &str, _mono_ns: u64) {}
}

const INTERVALS: usize = 4096;

/// Counters shared with diagnostics. All bounded.
#[derive(Debug, Default)]
pub struct AcquireShared {
    pub ticks: AtomicU64,
    pub overruns: AtomicU64,
    pub max_late_ns: AtomicU64,
    pub observations: AtomicU64,
    pub changed: AtomicU64,
    pub inconsistent: AtomicU64,
    pub unavailable: AtomicU64,
    pub opens: AtomicU64,
    pub reopen_checks: AtomicU64,
    /// Ring of the most recent tick intervals in microseconds.
    intervals: Mutex<(Vec<u32>, usize)>,
}

/// Percentiles of the most recent tick intervals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct IntervalStats {
    pub count: usize,
    pub p50_us: u32,
    pub p95_us: u32,
    pub p99_us: u32,
    pub max_us: u32,
}

impl AcquireShared {
    fn push_interval(&self, us: u32) {
        let mut g = self.intervals.lock().unwrap_or_else(|e| e.into_inner());
        let (v, at) = &mut *g;
        if v.len() < INTERVALS {
            v.push(us);
        } else {
            v[*at] = us;
            *at = (*at + 1) % INTERVALS;
        }
    }

    pub fn intervals(&self) -> IntervalStats {
        let mut v = self
            .intervals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone();
        if v.is_empty() {
            return IntervalStats::default();
        }
        v.sort_unstable();
        let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
        IntervalStats {
            count: v.len(),
            p50_us: q(0.50),
            p95_us: q(0.95),
            p99_us: q(0.99),
            max_us: v[v.len() - 1],
        }
    }

    pub fn snapshot(&self) -> serde_json::Value {
        let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
        serde_json::json!({
            "ticks": l(&self.ticks),
            "overruns": l(&self.overruns),
            "max_late_ns": l(&self.max_late_ns),
            "observations": l(&self.observations),
            "changed": l(&self.changed),
            "inconsistent": l(&self.inconsistent),
            "unavailable": l(&self.unavailable),
            "opens": l(&self.opens),
            "reopen_checks": l(&self.reopen_checks),
            "tick_interval": self.intervals(),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AcquireSummary {
    pub ticks: u64,
    pub overruns: u64,
    pub observations: u64,
    pub changed: u64,
    pub inconsistent: u64,
    pub unavailable: u64,
    pub opens: u64,
    pub end_reason: String,
}

struct RegionState {
    src: Option<Box<dyn RegionSource>>,
    buf: Vec<u8>,
    prev: Vec<u8>,
    sizes: (usize, usize),
    next_open_ns: u64,
    last_change_ns: u64,
    next_reopen_ns: u64,
    last_unavailable_ns: Option<u64>,
}

/// A short, stable reason: the error kind and OS code, never a path.
fn reason(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(c) => format!("{:?} (os error {c})", e.kind()),
        None => format!("{:?}", e.kind()),
    }
}

fn emit(sinks: &mut [&mut dyn ObsSink], o: Observation<'_>) {
    for s in sinks.iter_mut() {
        s.observe(&o);
    }
}

/// Acquire until `stop` is set or the tick limit is reached.
pub fn run(
    cfg: &AcquireConfig,
    provider: &mut dyn RegionProvider,
    ticker: &mut dyn Ticker,
    stop: &AtomicBool,
    sinks: &mut [&mut dyn ObsSink],
    shared: &AcquireShared,
) -> Result<AcquireSummary, String> {
    cfg.validate()?;
    let period = 1_000_000_000u64 / u64::from(cfg.rate_hz);
    let mut st: Vec<RegionState> = cfg
        .regions
        .iter()
        .map(|_| RegionState {
            src: None,
            buf: Vec::new(),
            prev: Vec::new(),
            sizes: (0, 0),
            next_open_ns: 0,
            last_change_ns: 0,
            next_reopen_ns: 0,
            last_unavailable_ns: None,
        })
        .collect();
    let mut sum = AcquireSummary::default();
    let mut next = ticker.now_ns();
    let mut last_tick: Option<u64> = None;
    let end_reason = loop {
        if stop.load(Ordering::Relaxed) {
            break "stopped";
        }
        if cfg.max_ticks.is_some_and(|m| sum.ticks >= m) {
            break "tick limit";
        }
        ticker.sleep_until(next);
        let now = ticker.now_ns();
        if now > next + period {
            let late = now - next;
            sum.overruns += 1;
            shared.overruns.fetch_add(1, Ordering::Relaxed);
            shared.max_late_ns.fetch_max(late, Ordering::Relaxed);
            emit(
                sinks,
                Observation {
                    region: None,
                    mono_ns: now,
                    kind: ObsKind::Overrun { late_ns: late },
                },
            );
            // Resynchronize instead of bursting to catch up.
            next = now;
        }
        sum.ticks += 1;
        shared.ticks.fetch_add(1, Ordering::Relaxed);
        if let Some(l) = last_tick {
            shared.push_interval(u32::try_from((now - l) / 1000).unwrap_or(u32::MAX));
        }
        last_tick = Some(now);
        for (i, rc) in cfg.regions.iter().enumerate() {
            let s = &mut st[i];
            // Capture times never decrease, also within a tick: every
            // observation of this region is stamped at or after this.
            let stamp = ticker.now_ns();
            let unavailable = |s: &mut RegionState,
                               sinks: &mut [&mut dyn ObsSink],
                               sum: &mut AcquireSummary,
                               why: &str,
                               force: bool| {
                if force
                    || s.last_unavailable_ns
                        .is_none_or(|t| now.saturating_sub(t) >= cfg.unavailable_repeat_ns)
                {
                    s.last_unavailable_ns = Some(now);
                    sum.unavailable += 1;
                    shared.unavailable.fetch_add(1, Ordering::Relaxed);
                    emit(
                        sinks,
                        Observation {
                            region: Some(i),
                            mono_ns: stamp,
                            kind: ObsKind::Unavailable { reason: why },
                        },
                    );
                }
            };
            // A stale region is closed first, then reopened: while our
            // handle is open the name always resolves.
            let was_open = s.src.is_some();
            if was_open
                && now.saturating_sub(s.last_change_ns) >= cfg.reopen_stale_ns
                && now >= s.next_reopen_ns
            {
                shared.reopen_checks.fetch_add(1, Ordering::Relaxed);
                s.next_reopen_ns = now + cfg.reopen_stale_ns;
                s.src = None;
                s.next_open_ns = 0;
            }
            if s.src.is_none() {
                if now < s.next_open_ns {
                    unavailable(s, sinks, &mut sum, "not present", false);
                    continue;
                }
                match provider.open(&rc.mapping_name) {
                    Ok(src) => {
                        let observed = src.size();
                        let captured = observed.min(rc.max_bytes);
                        if captured == 0 {
                            s.next_open_ns = now + cfg.open_retry_ns;
                            unavailable(s, sinks, &mut sum, "empty mapping", was_open);
                            continue;
                        }
                        let new_stream = !was_open || s.sizes != (observed, captured);
                        s.src = Some(src);
                        s.last_unavailable_ns = None;
                        if new_stream {
                            s.sizes = (observed, captured);
                            s.buf.clear();
                            s.buf.resize(captured, 0);
                            s.prev.clear();
                            s.last_change_ns = now;
                            sum.opens += 1;
                            shared.opens.fetch_add(1, Ordering::Relaxed);
                            emit(
                                sinks,
                                Observation {
                                    region: Some(i),
                                    mono_ns: stamp,
                                    kind: ObsKind::Opened { observed, captured },
                                },
                            );
                        }
                    }
                    Err(e) => {
                        s.next_open_ns = now + cfg.open_retry_ns;
                        let why = if was_open {
                            "mapping gone".to_string()
                        } else {
                            reason(&e)
                        };
                        unavailable(s, sinks, &mut sum, &why, was_open);
                        continue;
                    }
                }
            }
            let Some(src) = s.src.as_deref() else {
                continue;
            };
            let t = ticker.now_ns();
            match snapshot(src, rc.counter.as_ref(), &mut s.buf, cfg.retries) {
                Err(e) => {
                    s.src = None;
                    s.next_open_ns = now + cfg.open_retry_ns;
                    let why = reason(&e);
                    unavailable(s, sinks, &mut sum, &why, true);
                }
                Ok((consistency, counter, _)) => {
                    let changed = s.prev != s.buf;
                    if changed {
                        s.prev.clone_from(&s.buf);
                        s.last_change_ns = now;
                        sum.changed += 1;
                        shared.changed.fetch_add(1, Ordering::Relaxed);
                    }
                    if consistency == Consistency::Inconsistent {
                        sum.inconsistent += 1;
                        shared.inconsistent.fetch_add(1, Ordering::Relaxed);
                    }
                    sum.observations += 1;
                    shared.observations.fetch_add(1, Ordering::Relaxed);
                    emit(
                        sinks,
                        Observation {
                            region: Some(i),
                            mono_ns: t,
                            kind: ObsKind::Data {
                                bytes: &s.buf,
                                changed,
                                consistency,
                                counter,
                            },
                        },
                    );
                }
            }
        }
        next += period;
    };
    let end = ticker.now_ns();
    for s in sinks.iter_mut() {
        s.finish(end_reason, end);
    }
    sum.end_reason = end_reason.into();
    Ok(sum)
}
