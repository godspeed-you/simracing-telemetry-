//! The comparison worker (ADR-0007 amendment 1, CR-013): one thread that
//! runs prefix rebuilds off the hub lock and off the async runtime.
//!
//! * At most one rebuild runs at a time; a newer job replaces a queued one
//!   (latest wins), so queued work is bounded to one job.
//! * A running job is cancelled between 2 s prefix chunks as soon as the
//!   hub's comparison ticket (generation, epoch) moves on, or at shutdown.
//! * Publication happens through [`crate::hub::Hub::publish_rebuild`],
//!   which accepts only a result for the current ticket; allocator
//!   trimming follows outside the hub lock.

use crate::comparison::{CmpState, RebuildJob};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Counters for diagnostics and tests.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct WorkerStats {
    pub submitted: u64,
    /// Queued jobs replaced by a newer one before they started.
    pub superseded: u64,
    /// Jobs that stopped early because they became obsolete or at shutdown.
    pub cancelled: u64,
    /// Finished rebuilds that were obsolete at publication and dropped.
    pub discarded: u64,
    pub published: u64,
    /// Longest rebuild (off the lock).
    pub rebuild_us_max: u64,
    /// Longest hub-lock hold while publishing (includes catch-up).
    pub publish_lock_us_max: u64,
    /// Longest time from cancellation request to the job stopping.
    pub cancel_us_max: u64,
    /// Most rebuilds running at the same time (1 by construction).
    pub concurrent_max: u64,
}

/// Something that can publish a rebuild (the hub).
pub trait Publisher: Send + Sync {
    /// Publish `built` for `ticket`. Returns whether it was current and how
    /// long the hub lock was held (µs, acquisition excluded).
    fn publish(&self, ticket: u64, built: CmpState) -> (bool, u64);
}

#[derive(Default)]
struct Shared {
    job: Option<RebuildJob>,
}

#[derive(Default)]
pub struct CmpWorker {
    shared: Mutex<Shared>,
    cv: Condvar,
    /// The ticket the hub currently wants; anything else is obsolete.
    latest: AtomicU64,
    /// Set when `latest` changed, to time cancellations.
    latest_changed_at: Mutex<Option<Instant>>,
    stop: AtomicBool,
    /// Test hook: hold jobs before they start.
    hold: AtomicBool,
    running: AtomicU64,
    stats: Mutex<WorkerStats>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for CmpWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CmpWorker")
            .field("latest", &self.latest.load(Ordering::SeqCst))
            .finish()
    }
}

impl CmpWorker {
    /// Start the worker thread for `publisher` (held weakly: the worker
    /// does not keep the hub alive).
    pub fn start<P: Publisher + 'static>(self: &Arc<Self>, publisher: Weak<P>) {
        let w = self.clone();
        let h = std::thread::Builder::new()
            .name("simtel-cmp".into())
            .spawn(move || w.run(publisher));
        if let Ok(h) = h {
            *self.handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
        }
    }

    /// The hub's comparison moved to `ticket`: running work for any other
    /// ticket is obsolete.
    pub fn set_latest(&self, ticket: u64) {
        if self.latest.swap(ticket, Ordering::SeqCst) != ticket {
            *self
                .latest_changed_at
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        }
    }

    /// Queue `job` (replacing a queued one) and make it the latest.
    pub fn submit(&self, job: RebuildJob) {
        self.set_latest(job.ticket());
        let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
        st.submitted += 1;
        if sh.job.replace(job).is_some() {
            st.superseded += 1;
        }
        drop(st);
        drop(sh);
        self.cv.notify_all();
    }

    pub fn stats(&self) -> WorkerStats {
        *self.stats.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a job is queued or running.
    pub fn busy(&self) -> bool {
        self.running.load(Ordering::SeqCst) > 0
            || self
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .job
                .is_some()
    }

    #[doc(hidden)]
    pub fn hold(&self, on: bool) {
        self.hold.store(on, Ordering::SeqCst);
        self.cv.notify_all();
    }

    /// Stop the thread: a running job is cancelled at its next chunk.
    /// Returns how long joining took.
    pub fn shutdown(&self) -> Duration {
        let t = Instant::now();
        self.stop.store(true, Ordering::SeqCst);
        self.cv.notify_all();
        let h = self.handle.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = h {
            let _ = h.join();
        }
        t.elapsed()
    }

    fn run<P: Publisher>(&self, publisher: Weak<P>) {
        loop {
            let job = {
                let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if self.stop.load(Ordering::SeqCst) {
                        return;
                    }
                    if !self.hold.load(Ordering::SeqCst)
                        && let Some(j) = sh.job.take()
                    {
                        break j;
                    }
                    sh = self
                        .cv
                        .wait_timeout(sh, Duration::from_millis(50))
                        .map(|(g, _)| g)
                        .unwrap_or_else(|e| e.into_inner().0);
                }
            };
            let ticket = job.ticket();
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            {
                let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                st.concurrent_max = st.concurrent_max.max(n);
            }
            let t = Instant::now();
            let cancelled =
                || self.stop.load(Ordering::SeqCst) || self.latest.load(Ordering::SeqCst) != ticket;
            let built = job.run(&cancelled);
            let us = t.elapsed().as_micros() as u64;
            match built {
                None => {
                    let since = self
                        .latest_changed_at
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .map(|c| c.elapsed().as_micros() as u64)
                        .unwrap_or(0);
                    let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                    st.cancelled += 1;
                    st.cancel_us_max = st.cancel_us_max.max(since);
                }
                Some(b) => {
                    {
                        let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                        st.rebuild_us_max = st.rebuild_us_max.max(us);
                    }
                    let applied = match publisher.upgrade() {
                        Some(p) => {
                            let (ok, lock_us) = p.publish(ticket, b);
                            let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                            st.publish_lock_us_max = st.publish_lock_us_max.max(lock_us);
                            ok
                        }
                        None => false,
                    };
                    let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                    if applied {
                        st.published += 1;
                    } else {
                        st.discarded += 1;
                    }
                }
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            // freed history, engine and prefix buffers go back to the OS
            // (ADR-0011), outside the hub lock
            crate::memory::release_free();
        }
    }
}
