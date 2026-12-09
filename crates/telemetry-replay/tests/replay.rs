use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use telemetry_core::sample::RawValues;
use telemetry_core::session::Session;
use telemetry_core::source::{
    EndReason, GapReason, Sample, SourceError, SourceEvent, SourceMode, TelemetrySource,
};
use telemetry_motec::synth::{SynthProfile, generate};
use telemetry_motec::writer::{WriterChannel, WriterHeader, write_ld};
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_replay::clock::{RealClock, VirtualClock};
use telemetry_replay::{
    ConfigError, Control, Fault, ReplayConfig, ScheduledControl, Speed, TraceHasher, spawn,
};

const MS: i64 = 1_000_000;

/// Two channels: A 10 Hz (0..9), B 5 Hz (100..104). Equal timestamps at
/// multiples of 200 ms. Duration 900 ms.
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

fn cfg(speed: Speed) -> ReplayConfig {
    ReplayConfig {
        speed,
        ..ReplayConfig::default()
    }
}

struct Run {
    events: Vec<SourceEvent>,
    hash: String,
    clock_end: u64,
}

impl Run {
    fn samples(&self) -> Vec<Sample> {
        self.events
            .iter()
            .filter_map(|e| match e {
                SourceEvent::Samples(v) => Some(v.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }
    fn non_samples(&self) -> Vec<&SourceEvent> {
        self.events
            .iter()
            .filter(|e| !matches!(e, SourceEvent::Samples(_)))
            .collect()
    }
}

fn run_virtual(s: Arc<Session>, c: ReplayConfig) -> Run {
    let mut h = spawn(s, c, VirtualClock::new()).unwrap();
    let stats = h.stats();
    let mut events = Vec::new();
    let mut hasher = TraceHasher::new();
    while let Some(ev) = h.recv() {
        hasher.update(&ev);
        events.push(ev);
    }
    h.shutdown();
    Run {
        events,
        hash: hasher.finish(),
        clock_end: stats.clock_ns_at_end.load(Ordering::Relaxed),
    }
}

fn at(ms: u64, control: Control) -> ScheduledControl {
    ScheduledControl {
        at_clock_ns: ms * 1_000_000,
        control,
    }
}

#[test]
fn equal_timestamps_are_ordered_by_channel() {
    let r = run_virtual(tiny(), cfg(Speed::Unpaced));
    let s = r.samples();
    assert_eq!(s.len(), 15);
    assert_eq!((s[0].t_ns, s[0].channel, s[0].value), (0, 0, 0.0));
    assert_eq!((s[1].t_ns, s[1].channel, s[1].value), (0, 1, 100.0));
    for w in s.windows(2) {
        assert!((w[0].t_ns, w[0].channel) < (w[1].t_ns, w[1].channel));
        assert_eq!(w[1].seq, w[0].seq + 1);
    }
    assert!(matches!(r.events[0], SourceEvent::Header(_)));
    assert!(matches!(
        r.events.last(),
        Some(SourceEvent::Ended {
            reason: EndReason::Completed
        })
    ));
}

#[test]
fn paced_and_unpaced_produce_identical_samples() {
    let s = small();
    let a = run_virtual(s.clone(), cfg(Speed::Unpaced)).samples();
    let b = run_virtual(s.clone(), cfg(Speed::Factor(1.0))).samples();
    let c = run_virtual(s.clone(), cfg(Speed::Factor(10.0))).samples();
    assert_eq!(a.len() as u64, s.total_samples());
    assert_eq!(a, b);
    assert_eq!(a, c);
}

#[test]
fn virtual_time_pacing_matches_speed() {
    let wait = ReplayConfig::default().min_wait.as_nanos() as u64;
    for (speed, expect_ms) in [(0.1, 9000u64), (1.0, 900), (10.0, 90)] {
        let r = run_virtual(tiny(), cfg(Speed::Factor(speed)));
        let expect = expect_ms * 1_000_000;
        assert!(
            r.clock_end >= expect && r.clock_end <= expect + wait,
            "speed {speed}: clock {} vs {expect}",
            r.clock_end
        );
        assert_eq!(r.samples().len(), 15);
    }
}

fn scenario() -> ReplayConfig {
    ReplayConfig {
        speed: Speed::Factor(10.0),
        scripted: vec![
            at(100, Control::Pause),
            at(400, Control::Resume),
            at(450, Control::Seek(2_000 * MS)),
            at(500, Control::SetSpeed(Speed::Factor(2.0))),
            at(900, Control::Seek(500 * MS)),
        ],
        faults: vec![
            Fault::Gap {
                from_ns: 3_000 * MS,
                to_ns: 3_500 * MS,
                channels: Some(vec![0, 3]),
            },
            Fault::Disconnect {
                at_ns: 6_000 * MS,
                duration_ns: 1_000 * MS,
            },
        ],
        looping: true,
        max_loops: Some(2),
        ..ReplayConfig::default()
    }
}

#[test]
fn trace_hash_is_deterministic_across_runs() {
    let s = small();
    let hashes: Vec<String> = (0..3)
        .map(|_| run_virtual(s.clone(), scenario()).hash)
        .collect();
    assert_eq!(hashes[0], hashes[1]);
    assert_eq!(hashes[1], hashes[2]);
    // A different scenario yields a different hash.
    let other = run_virtual(s, cfg(Speed::Factor(10.0))).hash;
    assert_ne!(hashes[0], other);
    println!("scenario trace hash: {}", hashes[0]);
}

#[test]
fn pause_resume_preserves_all_samples() {
    let c = ReplayConfig {
        scripted: vec![at(300, Control::Pause), at(2300, Control::Resume)],
        ..cfg(Speed::Factor(1.0))
    };
    let r = run_virtual(tiny(), c);
    let ev = r.non_samples();
    let paused = ev
        .iter()
        .find_map(|e| match e {
            SourceEvent::Paused { at_ns } => Some(*at_ns),
            _ => None,
        })
        .unwrap();
    assert!((300 * MS..=302 * MS).contains(&paused), "{paused}");
    assert!(ev.iter().any(|e| matches!(e, SourceEvent::Resumed { .. })));
    assert_eq!(r.samples().len(), 15);
    // 0.9 s of data + 2 s paused.
    assert!(
        r.clock_end >= 2_900_000_000 && r.clock_end < 2_910_000_000,
        "{}",
        r.clock_end
    );
    // Nothing emitted beyond the pause position until resume.
    let mut seen_pause = false;
    for e in &r.events {
        match e {
            SourceEvent::Paused { .. } => seen_pause = true,
            SourceEvent::Resumed { .. } => break,
            SourceEvent::Samples(_) if seen_pause => panic!("samples while paused"),
            _ => {}
        }
    }
}

#[test]
fn seek_forward_and_backward() {
    let c = ReplayConfig {
        scripted: vec![at(100, Control::Seek(700 * MS)), at(250, Control::Seek(0))],
        ..cfg(Speed::Factor(1.0))
    };
    let r = run_virtual(tiny(), c);
    let seeks: Vec<(i64, i64)> = r
        .events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Seeked { from_ns, to_ns } => Some((*from_ns, *to_ns)),
            _ => None,
        })
        .collect();
    assert_eq!(seeks.len(), 2);
    assert_eq!(seeks[0].1, 700 * MS);
    assert_eq!(seeks[1].1, 0);
    let s = r.samples();
    // After the first seek the next sample is at 700 ms.
    let first_after = s.iter().position(|x| x.t_ns >= 700 * MS).unwrap();
    assert!(s[..first_after].iter().all(|x| x.t_ns <= 100 * MS));
    // After seeking back, t=0 samples appear again; seq still increases.
    assert!(s.iter().filter(|x| x.t_ns == 0).count() >= 4);
    assert!(s.windows(2).all(|w| w[1].seq > w[0].seq));
}

#[test]
fn looping_replays_n_times() {
    let c = ReplayConfig {
        looping: true,
        max_loops: Some(3),
        ..cfg(Speed::Unpaced)
    };
    let r = run_virtual(tiny(), c);
    assert_eq!(r.samples().len(), 45);
    let loops: Vec<u32> = r
        .events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Looped { iteration } => Some(*iteration),
            _ => None,
        })
        .collect();
    assert_eq!(loops, vec![1, 2]);
}

#[test]
fn injected_gap_suppresses_samples_explicitly() {
    let c = ReplayConfig {
        faults: vec![Fault::Gap {
            from_ns: 200 * MS,
            to_ns: 500 * MS,
            channels: Some(vec![0]),
        }],
        ..cfg(Speed::Unpaced)
    };
    let r = run_virtual(tiny(), c);
    let s = r.samples();
    assert!(
        !s.iter()
            .any(|x| x.channel == 0 && (200 * MS..500 * MS).contains(&x.t_ns))
    );
    assert_eq!(s.iter().filter(|x| x.channel == 1).count(), 5);
    assert_eq!(s.len(), 15 - 3);
    let gap_pos = r
        .events
        .iter()
        .position(|e| {
            matches!(
                e,
                SourceEvent::Gap {
                    reason: GapReason::Injected,
                    ..
                }
            )
        })
        .unwrap();
    // Gap announced before any sample at/after 200 ms.
    let first_200 = r
        .events
        .iter()
        .position(|e| matches!(e, SourceEvent::Samples(v) if v.iter().any(|x| x.t_ns >= 200 * MS)))
        .unwrap();
    assert!(gap_pos <= first_200);
}

#[test]
fn disconnect_emits_gap_and_fresh_header() {
    let c = ReplayConfig {
        faults: vec![Fault::Disconnect {
            at_ns: 300 * MS,
            duration_ns: 300 * MS,
        }],
        batch_max: 1,
        ..cfg(Speed::Unpaced)
    };
    let r = run_virtual(tiny(), c);
    let s = r.samples();
    assert!(!s.iter().any(|x| (300 * MS..600 * MS).contains(&x.t_ns)));
    assert!(s.iter().filter(|x| x.t_ns < 300 * MS).all(|x| x.epoch == 0));
    assert!(
        s.iter()
            .filter(|x| x.t_ns >= 600 * MS)
            .all(|x| x.epoch == 1)
    );
    let kinds: Vec<&str> = r
        .non_samples()
        .iter()
        .map(|e| match e {
            SourceEvent::Header(h) if h.epoch == 0 => "header0",
            SourceEvent::Header(h) if h.epoch == 1 => "header1",
            SourceEvent::Disconnected { .. } => "disconnected",
            SourceEvent::Gap {
                reason: GapReason::Disconnect,
                ..
            } => "gap",
            SourceEvent::Ended { .. } => "ended",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        vec!["header0", "disconnected", "gap", "header1", "ended"]
    );
}

#[test]
fn cancellation_is_prompt_with_real_clock() {
    let mut h = spawn(small(), cfg(Speed::Factor(0.1)), RealClock::new()).unwrap();
    assert!(matches!(h.recv(), Some(SourceEvent::Header(_))));
    let t = Instant::now();
    h.controller().try_send(Control::Cancel).unwrap();
    loop {
        match h.recv() {
            Some(SourceEvent::Ended { reason }) => {
                assert_eq!(reason, EndReason::Cancelled);
                break;
            }
            Some(_) => {}
            None => panic!("stream closed without Ended"),
        }
    }
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn paused_replay_does_not_busy_wait() {
    let mut h = spawn(small(), cfg(Speed::Factor(1.0)), RealClock::new()).unwrap();
    let stats = h.stats();
    h.controller().try_send(Control::Pause).unwrap();
    // Drain until Paused is observed.
    loop {
        if let Some(SourceEvent::Paused { .. }) = h.recv() {
            break;
        }
    }
    let before = stats.paused_wakeups.load(Ordering::Relaxed);
    let sent_before = stats.samples_sent.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(300));
    let after = stats.paused_wakeups.load(Ordering::Relaxed);
    assert!(
        after - before <= 1,
        "paused loop woke {} times",
        after - before
    );
    assert_eq!(stats.samples_sent.load(Ordering::Relaxed), sent_before);
    h.shutdown();
}

#[test]
fn bounded_queue_applies_backpressure() {
    let c = ReplayConfig {
        queue_capacity: 2,
        batch_max: 1,
        ..cfg(Speed::Unpaced)
    };
    let h = spawn(small(), c, RealClock::new()).unwrap();
    let stats = h.stats();
    std::thread::sleep(Duration::from_millis(200));
    // Header + at most `capacity` events can be queued without a reader.
    assert!(stats.events_sent.load(Ordering::Relaxed) <= 2);
    let t = Instant::now();
    h.shutdown();
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn invalid_configuration_is_rejected() {
    let s = tiny();
    let e = |c: ReplayConfig| spawn(s.clone(), c, VirtualClock::new()).unwrap_err();
    assert_eq!(e(cfg(Speed::Factor(0.0))), ConfigError::InvalidSpeed);
    assert_eq!(e(cfg(Speed::Factor(f64::NAN))), ConfigError::InvalidSpeed);
    assert_eq!(e(cfg(Speed::Factor(2000.0))), ConfigError::InvalidSpeed);
    assert_eq!(
        e(ReplayConfig {
            channels: Some(vec![9]),
            ..cfg(Speed::Unpaced)
        }),
        ConfigError::UnknownChannel(9)
    );
    assert_eq!(
        e(ReplayConfig {
            range: Some((5, 1)),
            ..cfg(Speed::Unpaced)
        }),
        ConfigError::InvalidRange
    );
    assert_eq!(
        e(ReplayConfig {
            batch_max: 0,
            ..cfg(Speed::Unpaced)
        }),
        ConfigError::InvalidBatch
    );
    let bad_faults = [
        Fault::Gap {
            from_ns: 5,
            to_ns: 5,
            channels: None,
        },
        Fault::Gap {
            from_ns: 9,
            to_ns: 1,
            channels: None,
        },
        Fault::Gap {
            from_ns: 0,
            to_ns: 1,
            channels: Some(vec![]),
        },
        Fault::Gap {
            from_ns: 0,
            to_ns: 1,
            channels: Some(vec![99]),
        },
        Fault::Disconnect {
            at_ns: 0,
            duration_ns: 0,
        },
    ];
    for f in bad_faults {
        assert_eq!(
            e(ReplayConfig {
                faults: vec![f.clone()],
                ..cfg(Speed::Unpaced)
            }),
            ConfigError::InvalidFault(0),
            "{f:?}"
        );
    }
    assert_eq!(Speed::parse("10x"), Some(Speed::Factor(10.0)));
    assert_eq!(Speed::parse("0.1"), Some(Speed::Factor(0.1)));
    assert_eq!(Speed::parse("unpaced"), Some(Speed::Unpaced));
    assert_eq!(Speed::parse("0"), None);
    assert_eq!(Speed::parse("fast"), None);
}

#[test]
fn range_and_channel_filter() {
    let c = ReplayConfig {
        range: Some((200 * MS, 600 * MS)),
        channels: Some(vec![1]),
        ..cfg(Speed::Unpaced)
    };
    let s = run_virtual(tiny(), c).samples();
    assert_eq!(
        s.iter().map(|x| x.value).collect::<Vec<_>>(),
        vec![101.0, 102.0, 103.0]
    );
}

/// Minimal "live" source for the contract test.
struct FakeLive {
    events: std::collections::VecDeque<SourceEvent>,
}

impl TelemetrySource for FakeLive {
    fn mode(&self) -> SourceMode {
        SourceMode::Live
    }
    fn next_event(&mut self, _t: Duration) -> Result<Option<SourceEvent>, SourceError> {
        self.events
            .pop_front()
            .map(Some)
            .ok_or(SourceError::Disconnected)
    }
}

/// A consumer written once against the contract.
fn count_samples(src: &mut dyn TelemetrySource) -> (u64, bool) {
    let mut n = 0;
    loop {
        match src.next_event(Duration::from_secs(5)) {
            Ok(Some(SourceEvent::Samples(v))) => n += v.len() as u64,
            Ok(Some(SourceEvent::Ended { .. })) => return (n, true),
            Ok(_) => {}
            Err(_) => return (n, false),
        }
    }
}

#[test]
fn replay_and_live_share_the_source_contract() {
    let mut replay = spawn(tiny(), cfg(Speed::Unpaced), VirtualClock::new()).unwrap();
    assert_eq!(replay.mode(), SourceMode::Replay);
    assert_eq!(count_samples(&mut replay), (15, true));
    assert_eq!(
        replay.next_event(Duration::from_millis(1)),
        Err(SourceError::Disconnected)
    );
    let mut live = FakeLive {
        events: vec![
            SourceEvent::Samples(vec![Sample {
                seq: 0,
                epoch: 0,
                channel: 0,
                t_ns: 0,
                source_t_ns: None,
                value: 1.0,
                validity: telemetry_core::sample::SampleValidity::Valid,
            }]),
            SourceEvent::Ended {
                reason: EndReason::Completed,
            },
        ]
        .into(),
    };
    assert_eq!(live.mode(), SourceMode::Live);
    assert_eq!(count_samples(&mut live), (1, true));
}
