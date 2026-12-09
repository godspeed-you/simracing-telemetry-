//! Clocks driving replay pacing.
//!
//! The replay engine never reads wall-clock time directly. [`RealClock`]
//! blocks on the control channel with a timeout (no busy waiting);
//! [`VirtualClock`] jumps straight to the requested deadline, which makes
//! paced replay fully deterministic and instantaneous in tests.

use crate::Control;
use crossbeam_channel::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// Result of waiting.
#[derive(Debug)]
pub enum WaitResult {
    Control(Control),
    Timeout,
    /// All control senders dropped.
    ControlClosed,
}

pub trait Clock: Send {
    /// Nanoseconds since the clock was created.
    fn now_ns(&self) -> u64;
    /// Wait for a control message or until `deadline_ns` (clock time).
    /// `None` waits for a control message only.
    fn wait(&mut self, rx: &Receiver<Control>, deadline_ns: Option<u64>) -> WaitResult;
}

#[derive(Debug)]
pub struct RealClock {
    start: Instant,
}

impl RealClock {
    pub fn new() -> Self {
        RealClock {
            start: Instant::now(),
        }
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RealClock {
    fn now_ns(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn wait(&mut self, rx: &Receiver<Control>, deadline_ns: Option<u64>) -> WaitResult {
        match deadline_ns {
            None => match rx.recv() {
                Ok(c) => WaitResult::Control(c),
                Err(_) => WaitResult::ControlClosed,
            },
            Some(d) => {
                let now = self.now_ns();
                let dur = Duration::from_nanos(d.saturating_sub(now));
                match rx.recv_timeout(dur) {
                    Ok(c) => WaitResult::Control(c),
                    Err(RecvTimeoutError::Timeout) => WaitResult::Timeout,
                    Err(RecvTimeoutError::Disconnected) => {
                        // Senders gone: still honour the deadline so pacing
                        // stays correct for fire-and-forget replays.
                        let left = d.saturating_sub(self.now_ns());
                        if left > 0 {
                            std::thread::sleep(Duration::from_nanos(left));
                        }
                        WaitResult::Timeout
                    }
                }
            }
        }
    }
}

/// Deterministic clock: time only advances when the engine waits.
#[derive(Debug, Default)]
pub struct VirtualClock {
    now: u64,
}

impl VirtualClock {
    pub fn new() -> Self {
        VirtualClock { now: 0 }
    }
}

impl Clock for VirtualClock {
    fn now_ns(&self) -> u64 {
        self.now
    }

    fn wait(&mut self, rx: &Receiver<Control>, deadline_ns: Option<u64>) -> WaitResult {
        match rx.try_recv() {
            Ok(c) => return WaitResult::Control(c),
            Err(TryRecvError::Disconnected) if deadline_ns.is_none() => {
                return WaitResult::ControlClosed;
            }
            Err(_) => {}
        }
        match deadline_ns {
            Some(d) => {
                self.now = self.now.max(d);
                WaitResult::Timeout
            }
            None => match rx.recv() {
                Ok(c) => WaitResult::Control(c),
                Err(_) => WaitResult::ControlClosed,
            },
        }
    }
}
