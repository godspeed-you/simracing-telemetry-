//! CR-002: bounded control queue, backpressure, cancellation under
//! saturation, FIFO ordering and determinism of controller-driven controls.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use telemetry_core::sample::RawValues;
use telemetry_core::session::Session;
use telemetry_core::source::{EndReason, SourceEvent};
use telemetry_motec::synth::{SynthProfile, generate};
use telemetry_motec::writer::{WriterChannel, WriterHeader, write_ld};
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_replay::clock::{RealClock, VirtualClock};
use telemetry_replay::{
    ConfigError, Control, ControlError, ReplayConfig, ReplayController, ReplayHandle,
    ScheduledControl, Speed, TraceHasher, spawn,
};

const MS: i64 = 1_000_000;
/// Generous upper bound for anything that must not hang (deadlock guard).
const WATCHDOG: Duration = Duration::from_secs(10);

fn small() -> Arc<Session> {
    let (ld, ldx) = generate(SynthProfile::SMALL);
    Arc::new(
        import_ld(
            InputFile {
                file_name: "s.ld",
                bytes: &ld,
            },
            Some(InputFile {
                file_name: "s.ldx",
                bytes: &ldx,
            }),
            &ImportOptions::default(),
        )
        .unwrap(),
    )
}

/// 10 Hz and 5 Hz channel, 900 ms of data.
fn tiny() -> Arc<Session> {
    let a = WriterChannel::from_raw("A", "m", 10, &RawValues::I16((0..10).collect()));
    let b = WriterChannel::from_raw("B", "m", 5, &RawValues::I16((100..105).collect()));
    let ld = write_ld(&WriterHeader::synthetic("c", "v"), &[a, b]);
    Arc::new(
        import_ld(
            InputFile {
                file_name: "tiny.ld",
                bytes: &ld,
            },
            None,
            &ImportOptions::default(),
        )
        .unwrap(),
    )
}

/// Runs `f` on another thread and fails the test if it does not finish
/// within the watchdog limit.
fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(WATCHDOG)
        .unwrap_or_else(|_| panic!("{what} did not complete within {WATCHDOG:?} (deadlock?)"))
}

/// Starts an unpaced replay whose output queue (capacity 1) is full because
/// nobody reads it, so the engine is blocked on output, then floods the
/// control queue. Returns (handle, controller, accepted, rejected).
fn saturated(
    control_capacity: usize,
    flood: usize,
) -> (ReplayHandle, ReplayController, usize, usize) {
    let cfg = ReplayConfig {
        speed: Speed::Unpaced,
        queue_capacity: 1,
        batch_max: 1,
        control_capacity,
        ..ReplayConfig::default()
    };
    let h = spawn(small(), cfg, RealClock::new()).unwrap();
    let stats = h.stats();
    // Wait until the engine has filled the output queue and blocks.
    let t = Instant::now();
    while stats.events_sent.load(Ordering::Relaxed) < 1 {
        assert!(t.elapsed() < WATCHDOG, "engine did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    let ctl = h.controller();
    let (mut ok, mut full) = (0, 0);
    for i in 0..flood {
        match ctl.try_send(Control::Seek((i as i64 % 7) * 100 * MS)) {
            Ok(()) => ok += 1,
            Err(ControlError::Full(Control::Seek(_))) => full += 1,
            Err(e) => panic!("unexpected {e}"),
        }
    }
    (h, ctl, ok, full)
}

fn drain_until_ended(h: &mut ReplayHandle) -> (EndReason, usize) {
    let mut n = 0;
    loop {
        match h.recv() {
            Some(SourceEvent::Ended { reason }) => return (reason, n),
            Some(_) => n += 1,
            None => panic!("stream closed without Ended"),
        }
    }
}

#[test]
fn flood_is_bounded_by_control_capacity() {
    let (h, ctl, ok, full) = saturated(8, 100_000);
    assert_eq!(ok, 8, "exactly `control_capacity` controls are accepted");
    assert_eq!(full, 100_000 - 8);
    assert_eq!(ctl.queued(), 8);
    assert_eq!(ctl.capacity(), 8);
    let stats = h.stats();
    assert_eq!(
        stats.controls_rejected_full.load(Ordering::Relaxed),
        (100_000 - 8) as u64
    );
    within("shutdown after flood", move || h.shutdown());
}

#[test]
fn cancel_is_prompt_when_both_queues_are_full() {
    let (mut h, ctl, ok, _) = saturated(4, 1_000);
    assert_eq!(ok, 4);
    let t = Instant::now();
    // Cancel must not be refused because the control queue is full.
    ctl.try_send(Control::Cancel).unwrap();
    let (reason, _) = within("cancel under saturation", move || {
        let r = drain_until_ended(&mut h);
        assert!(h.recv().is_none(), "nothing after Ended");
        r
    });
    assert_eq!(reason, EndReason::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    // The replay is gone: further controls report Closed, cancel stays a no-op.
    let t = Instant::now();
    loop {
        match ctl.try_send(Control::Pause) {
            Err(ControlError::Closed(Control::Pause)) => break,
            // The engine thread may still be dropping its receiver.
            Err(ControlError::Full(_)) | Ok(()) => {
                assert!(t.elapsed() < WATCHDOG, "control queue never closed");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("unexpected {e}"),
        }
    }
    ctl.cancel();
}

#[test]
fn cancel_while_paused_and_saturated() {
    let cfg = ReplayConfig {
        speed: Speed::Factor(1.0),
        queue_capacity: 1,
        batch_max: 1,
        control_capacity: 4,
        ..ReplayConfig::default()
    };
    let mut h = spawn(small(), cfg, RealClock::new()).unwrap();
    let ctl = h.controller();
    ctl.try_send(Control::Pause).unwrap();
    within("observe Paused", {
        let ctl = ctl.clone();
        move || {
            loop {
                if let Some(SourceEvent::Paused { .. }) = h.recv() {
                    break;
                }
            }
            // Each seek while paused emits `Seeked`; without a reader the
            // output queue fills and the engine blocks, then the control
            // queue fills.
            let mut full = 0;
            for _ in 0..1_000 {
                if ctl.try_send(Control::Seek(0)).is_err() {
                    full += 1;
                }
                std::thread::yield_now();
            }
            assert!(full > 0, "control queue never saturated");
            ctl.cancel();
            let (reason, _) = drain_until_ended(&mut h);
            assert_eq!(reason, EndReason::Cancelled);
            h.shutdown();
        }
    });
}

#[test]
fn shutdown_and_drop_complete_under_flood() {
    let (h, _ctl, _, _) = saturated(16, 10_000);
    within("shutdown under flood", move || h.shutdown());
    let (h, _ctl, _, _) = saturated(16, 10_000);
    within("drop under flood", move || drop(h));
    // A clone of the controller outliving the handle does not keep the
    // engine alive and does not block.
    let (h, ctl, _, _) = saturated(1, 10);
    within("drop with live controller", move || drop(h));
    assert!(matches!(
        ctl.try_send(Control::Resume),
        Err(ControlError::Closed(_))
    ));
}

#[test]
fn send_timeout_applies_backpressure_and_releases() {
    let (mut h, ctl, ok, _) = saturated(2, 10);
    assert_eq!(ok, 2);
    let stats = h.stats();
    let before = stats.controls_rejected_full.load(Ordering::Relaxed);
    let t = Instant::now();
    assert!(matches!(
        ctl.send_timeout(Control::Pause, Duration::from_millis(50)),
        Err(ControlError::Full(Control::Pause))
    ));
    assert!(t.elapsed() >= Duration::from_millis(50));
    assert_eq!(
        stats.controls_rejected_full.load(Ordering::Relaxed),
        before + 1
    );
    // Start consuming: the engine progresses, drains the control queue and
    // the waiting sender gets through.
    let consumer = std::thread::spawn(move || {
        let r = drain_until_ended(&mut h);
        h.shutdown();
        r
    });
    ctl.send_timeout(Control::SetSpeed(Speed::Unpaced), WATCHDOG)
        .expect("released once the consumer reads");
    let (reason, _) = within("consumer", move || consumer.join().unwrap());
    assert_eq!(reason, EndReason::Completed);
    assert!(stats.controls_applied.load(Ordering::Relaxed) >= 3);
    assert!(stats.pending_controls_peak.load(Ordering::Relaxed) <= 2);
}

/// Controls arriving through the controller while the replay is paused are
/// applied in FIFO order; the result is independent of how the engine
/// batches them and therefore deterministic under the virtual clock.
fn controller_driven_run() -> (String, Vec<SourceEvent>, u64) {
    let cfg = ReplayConfig {
        speed: Speed::Factor(1.0),
        scripted: vec![ScheduledControl {
            at_clock_ns: 300 * MS as u64,
            control: Control::Pause,
        }],
        ..ReplayConfig::default()
    };
    let mut h = spawn(tiny(), cfg, VirtualClock::new()).unwrap();
    let stats = h.stats();
    let ctl = h.controller();
    let mut events = Vec::new();
    let mut hasher = TraceHasher::new();
    let mut sent = false;
    while let Some(ev) = h.recv() {
        if !sent && matches!(ev, SourceEvent::Paused { .. }) {
            ctl.try_send(Control::Seek(100 * MS)).unwrap();
            ctl.try_send(Control::SetSpeed(Speed::Factor(2.0))).unwrap();
            ctl.try_send(Control::Pause).unwrap(); // idempotent while paused
            ctl.try_send(Control::Resume).unwrap();
            sent = true;
        }
        hasher.update(&ev);
        events.push(ev);
    }
    h.shutdown();
    (
        hasher.finish(),
        events,
        stats.clock_ns_at_end.load(Ordering::Relaxed),
    )
}

#[test]
fn controller_pause_seek_speed_resume_fifo_and_deterministic() {
    let runs: Vec<_> = (0..5).map(|_| controller_driven_run()).collect();
    for r in &runs[1..] {
        assert_eq!(r.0, runs[0].0, "trace hash differs between runs");
    }
    let (_, events, clock_end) = &runs[0];
    let marks: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Paused { at_ns } => Some(format!("P{}", at_ns / MS)),
            SourceEvent::Seeked { to_ns, .. } => Some(format!("S{}", to_ns / MS)),
            SourceEvent::Resumed { at_ns } => Some(format!("R{}", at_ns / MS)),
            SourceEvent::Ended { reason } => Some(format!("E{reason:?}")),
            _ => None,
        })
        .collect();
    assert_eq!(marks, ["P300", "S100", "R100", "ECompleted"]);
    // 300 ms at 1x, then 800 ms of stream at 2x = 400 ms; paused time does
    // not advance the virtual clock.
    assert!(
        (700_000_000..710_000_000).contains(clock_end),
        "{clock_end}"
    );
    // After resuming, samples restart at 100 ms.
    let after: Vec<i64> = events
        .iter()
        .skip_while(|e| !matches!(e, SourceEvent::Resumed { .. }))
        .filter_map(|e| match e {
            SourceEvent::Samples(v) => Some(v.iter().map(|s| s.t_ns).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(after.first(), Some(&(100 * MS)));
    println!("controller-driven trace hash: {}", runs[0].0);
}

#[test]
fn control_capacity_is_validated() {
    let e = |n: usize| {
        spawn(
            tiny(),
            ReplayConfig {
                control_capacity: n,
                ..ReplayConfig::default()
            },
            VirtualClock::new(),
        )
        .err()
    };
    assert_eq!(e(0), Some(ConfigError::InvalidControlQueue));
    assert_eq!(e(65_537), Some(ConfigError::InvalidControlQueue));
    assert_eq!(e(1), None);
    assert_eq!(e(65_536), None);
    assert_eq!(ReplayConfig::default().control_capacity, 32);
}
