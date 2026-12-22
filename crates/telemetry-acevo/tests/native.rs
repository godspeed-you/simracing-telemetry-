//! SPEC-005A: decoder, acquisition, recorder, live source and raw replay
//! on SYNTHETIC regions (no game, no real capture). Offsets asserted here
//! are literals, independent of the ledger table.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telemetry_acevo::abi::{ACEVO_1_0, RegionId};
use telemetry_acevo::acquire::{
    AcquireConfig, AcquireShared, ObsKind, ObsSink, Observation, RegionProvider, run,
};
use telemetry_acevo::capture::{CaptureMode, RecordOptions, Recorder, header_for};
use telemetry_acevo::decode::{Compat, DecodeOptions, Decoder, Event, Obs, StartReason};
use telemetry_acevo::import::{FileInfo, ImportLimits, decode_recording};
use telemetry_acevo::live::{LiveOptions, spawn};
use telemetry_acevo::raw::{FrameKind, RawReader, read_all};
use telemetry_acevo::recorder::Ticker;
use telemetry_acevo::region::{MemRegion, RegionSource};
use telemetry_acevo::synth::{
    GRAPHICS_SIZE, PHYSICS_SIZE, PRIVATE_MARKER_NAME, PRIVATE_MARKER_SURNAME, STATIC_SIZE,
    SynthConfig, SynthGame,
};
use telemetry_core::sample::SampleValidity;
use telemetry_core::source::{
    GapReason, LiveProbe, LiveSource, LiveState, Sample, SourceEvent, TelemetrySource,
};

const MS: u64 = 1_000_000;

// ------------------------------------------------------------- decoder

fn feed(d: &mut Decoder, g: &SynthGame, t: u64, out: &mut Vec<Event>) {
    d.observe(
        RegionId::Static,
        t,
        Obs::Bytes {
            bytes: g.statics(),
            consistent: true,
        },
        out,
    );
    d.observe(
        RegionId::Graphics,
        t,
        Obs::Bytes {
            bytes: g.graphics(),
            consistent: true,
        },
        out,
    );
    d.observe(
        RegionId::Physics,
        t,
        Obs::Bytes {
            bytes: g.physics(),
            consistent: true,
        },
        out,
    );
}

fn samples(ev: &[Event]) -> Vec<Sample> {
    ev.iter()
        .flat_map(|e| match e {
            Event::Samples(v) => v.clone(),
            _ => Vec::new(),
        })
        .collect()
}

fn ds_ix(d: &Decoder, id: &str) -> u32 {
    d.descriptors()
        .iter()
        .position(|c| c.id == id)
        .unwrap_or_else(|| panic!("{id}")) as u32
}

fn value(d: &Decoder, s: &[Sample], id: &str) -> (f64, SampleValidity) {
    let ix = d
        .descriptors()
        .iter()
        .position(|c| c.id == id)
        .unwrap_or_else(|| panic!("{id}"));
    let x = s.iter().rev().find(|x| x.channel as usize == ix).unwrap();
    (x.value, x.validity)
}

#[test]
fn decodes_core_channels_at_the_literal_offsets() {
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(100 * MS);
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 100 * MS, &mut ev);
    assert!(
        matches!(d.compat(), Compat::Supported { interface, build } if interface == "1.0" && build == "0.10.2")
    );
    let Event::Session {
        epoch,
        identity,
        reason,
        ..
    } = &ev
        .iter()
        .find(|e| matches!(e, Event::Session { .. }))
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!((*epoch, *reason), (1, StartReason::Connected));
    assert_eq!(
        (
            identity.car.as_str(),
            identity.track.as_str(),
            identity.layout.as_str()
        ),
        ("SYNTHETIC GT3", "synthetic_ring", "full")
    );
    assert!(identity.synthetic);
    let s = samples(&ev);
    let tr = g.truth();
    // literal offsets of the fixture: speed f32@28, rpm i32@20, gear i32@16
    let p = g.physics().to_vec();
    let f = |o: usize| f64::from(f32::from_le_bytes(p[o..o + 4].try_into().unwrap()));
    let i = |o: usize| f64::from(i32::from_le_bytes(p[o..o + 4].try_into().unwrap()));
    assert_eq!(value(&d, &s, "acevo.speed"), (f(28), SampleValidity::Valid));
    assert_eq!(value(&d, &s, "acevo.speed").0, f64::from(tr.speed_kmh));
    assert_eq!(value(&d, &s, "acevo.rpm").0, i(20));
    // stored gear index 2.. = forward gear 1..: canonical = index - 1
    assert_eq!(value(&d, &s, "acevo.gear").0, i(16) - 1.0);
    assert_eq!(value(&d, &s, "acevo.throttle").0, f(4));
    assert_eq!(value(&d, &s, "acevo.brake").0, f(8));
    assert_eq!(value(&d, &s, "acevo.steer_input").0, f(24));
    assert_eq!(value(&d, &s, "acevo.g_lat").0, f(44));
    assert_eq!(value(&d, &s, "acevo.g_lon").0, f(52));
    assert_eq!(value(&d, &s, "acevo.tyre_pressure_rl").0, f(88 + 8));
    assert_eq!(value(&d, &s, "acevo.susp_travel_fr").0, f(184 + 4));
    // the brake bias comes from the graphics region (f32 at 1880) with
    // that region's own capture time: its first sample follows with the
    // next graphics observation after the session started
    let bias_ch = ds_ix(&d, "acevo.brake_bias");
    assert!(!s.iter().any(|x| x.channel == bias_ch));
    g.advance_to(120 * MS);
    let mut ev2 = Vec::new();
    feed(&mut d, &g, 120 * MS, &mut ev2);
    let s2 = samples(&ev2);
    let bias = s2.iter().find(|x| x.channel == bias_ch).unwrap();
    let gb = g.graphics();
    assert_eq!(
        bias.value,
        f64::from(f32::from_le_bytes(gb[1880..1884].try_into().unwrap()))
    );
    assert_eq!(
        (bias.value, bias.t_ns),
        (f64::from(0.57f32), 20 * MS as i64)
    );
    // units and canonical mapping; the steering input has no canonical id
    let ds = d.descriptors();
    let by = |id: &str| ds.iter().find(|c| c.id == id).unwrap();
    assert_eq!(by("acevo.speed").source_unit, "km/h");
    assert_eq!(
        by("acevo.speed").canonical.as_ref().unwrap().canonical_id,
        "vehicle.speed"
    );
    assert_eq!(
        by("acevo.gear").canonical.as_ref().unwrap().canonical_id,
        "gearbox.gear"
    );
    assert!(by("acevo.steer_input").canonical.is_none());
    assert!(by("acevo.steer_input").unit.is_none());
    // "verified" follows the ledger's confidence class per field
    let verified = |id: &str| by(id).canonical.as_ref().unwrap().verified;
    assert!(verified("acevo.speed") && verified("acevo.gear") && verified("acevo.tc_active"));
    // corroborated only: decoded, but the mapping stays unverified
    assert!(!verified("acevo.brake_bias") && !verified("acevo.g_lon"));
    // a candidate field produces no channel at all (missing, never zero)
    assert!(!ds.iter().any(|c| c.id == "acevo.g_vert"));
    // intervention flags, fuel and tyre air temperature at their literal offsets
    assert_eq!(value(&d, &s, "acevo.tc_active").0, f(204));
    assert_eq!(value(&d, &s, "acevo.abs_active").0, f(252));
    assert_eq!(
        by("acevo.tc_active")
            .canonical
            .as_ref()
            .unwrap()
            .canonical_id,
        "assist.tc_active"
    );
    assert_eq!(value(&d, &s, "acevo.fuel").0, f(12));
    assert_eq!(value(&d, &s, "acevo.tyre_air_temp_rr").0, f(152 + 12));
    assert_eq!(value(&d, &s, "acevo.slip_ratio_fr").0, f(640 + 4));
    // one sample per physics channel, same capture time, time origin = first observation
    assert_eq!(s.len(), ds.len() - 1);
    assert!(s.iter().all(|x| x.t_ns == 0 && x.epoch == 1));
}

#[test]
fn personal_fields_never_leave_the_decoder() {
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(50 * MS);
    assert!(
        g.graphics()
            .windows(PRIVATE_MARKER_NAME.len())
            .any(|w| w == PRIVATE_MARKER_NAME.as_bytes())
    );
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 0, &mut ev);
    let text = format!("{ev:?} {:?} {:?}", d.descriptors(), d.stats);
    assert!(!text.contains(PRIVATE_MARKER_NAME) && !text.contains(PRIVATE_MARKER_SURNAME));
}

#[test]
fn unsupported_and_untested_versions_are_refused() {
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(50 * MS);
    // unknown interface version
    g.set_versions("1.1", "0.10.2");
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 0, &mut ev);
    assert!(matches!(d.compat(), Compat::Unsupported { reason } if reason.contains("1.1")));
    assert!(samples(&ev).is_empty());
    assert_eq!(d.state().0, LiveState::Unsupported);
    // known interface, untested build: refused by default
    g.set_versions("1.0", "0.11.0");
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 0, &mut ev);
    assert!(matches!(d.compat(), Compat::UntestedBuild { build, .. } if build == "0.11.0"));
    assert!(samples(&ev).is_empty() && d.state().0 == LiveState::Unsupported);
    assert!(d.state().1.contains("--accept-untested-build"));
    // ... decoded only on request, and then unverified
    let mut d = Decoder::new(DecodeOptions {
        accept_untested_build: true,
    });
    let mut ev = Vec::new();
    feed(&mut d, &g, 0, &mut ev);
    assert!(!samples(&ev).is_empty());
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Session {
            unverified: true,
            ..
        }
    )));
    // malformed version text
    let mut bad = g.statics().to_vec();
    bad[0] = 0xff;
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    d.observe(
        RegionId::Static,
        0,
        Obs::Bytes {
            bytes: &bad,
            consistent: true,
        },
        &mut ev,
    );
    assert!(matches!(d.compat(), Compat::Unsupported { .. }));
    // an empty static region is "no session", not "unsupported"
    let mut d = Decoder::new(DecodeOptions::default());
    d.observe(
        RegionId::Static,
        0,
        Obs::Bytes {
            bytes: &[0u8; STATIC_SIZE],
            consistent: true,
        },
        &mut ev,
    );
    assert_eq!(*d.compat(), Compat::NoSession);
    assert_eq!(d.state().0, LiveState::Waiting);
}

#[test]
fn truncated_zero_filled_and_invalid_observations() {
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(50 * MS);
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 0, &mut ev);
    let n0 = samples(&ev).len();
    assert!(n0 > 0);
    // truncated physics: shorter than the ledger extent -> no samples
    ev.clear();
    g.advance_to(60 * MS);
    d.observe(
        RegionId::Physics,
        60 * MS,
        Obs::Bytes {
            bytes: &g.physics()[..600],
            consistent: true,
        },
        &mut ev,
    );
    assert!(samples(&ev).is_empty());
    assert_eq!(d.stats.short[0], 1);
    // zero-filled behind the counter -> no samples, never zeros as values
    ev.clear();
    g.zero_fill_physics();
    d.observe(
        RegionId::Physics,
        70 * MS,
        Obs::Bytes {
            bytes: g.physics(),
            consistent: true,
        },
        &mut ev,
    );
    assert!(samples(&ev).is_empty());
    assert_eq!(d.stats.zero_filled, 1);
    // inconsistent copy -> recorded elsewhere, not decoded
    ev.clear();
    g.advance_to(80 * MS);
    d.observe(
        RegionId::Physics,
        80 * MS,
        Obs::Bytes {
            bytes: g.physics(),
            consistent: false,
        },
        &mut ev,
    );
    assert!(samples(&ev).is_empty());
    assert_eq!(d.stats.inconsistent[0], 1);
    // NaN and out-of-range values are Invalid, a real zero stays a value
    ev.clear();
    g.advance_to(90 * MS);
    let mut p = g.physics().to_vec();
    p[28..32].copy_from_slice(&f32::NAN.to_le_bytes()); // speed
    p[20..24].copy_from_slice(&(-5i32).to_le_bytes()); // rpm below range
    p[4..8].copy_from_slice(&0.0f32.to_le_bytes()); // throttle 0 is valid
    p[88..92].copy_from_slice(&0.0f32.to_le_bytes()); // a tyre pressure of 0 is a transient
    d.observe(
        RegionId::Physics,
        90 * MS,
        Obs::Bytes {
            bytes: &p,
            consistent: true,
        },
        &mut ev,
    );
    let s = samples(&ev);
    assert_eq!(s.len(), n0);
    assert!(value(&d, &s, "acevo.speed").0.is_nan());
    assert_eq!(value(&d, &s, "acevo.speed").1, SampleValidity::Invalid);
    assert_eq!(value(&d, &s, "acevo.rpm").1, SampleValidity::Invalid);
    assert_eq!(
        value(&d, &s, "acevo.throttle"),
        (0.0, SampleValidity::Valid)
    );
    assert_eq!(
        value(&d, &s, "acevo.tyre_pressure_fl").1,
        SampleValidity::Invalid
    );
    assert_eq!(d.stats.invalid_samples, 3);
    // a brake bias outside its range in the graphics region is invalid too
    let mut gfx = g.graphics().to_vec();
    gfx[0] ^= 1; // a new observation
    gfx[1880..1884].copy_from_slice(&0.0f32.to_le_bytes());
    ev.clear();
    d.observe(
        RegionId::Graphics,
        95 * MS,
        Obs::Bytes {
            bytes: &gfx,
            consistent: true,
        },
        &mut ev,
    );
    assert_eq!(
        value(&d, &samples(&ev), "acevo.brake_bias").1,
        SampleValidity::Invalid
    );
}

#[test]
fn counter_duplicates_skips_wrap_and_reset() {
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(10 * MS);
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 10 * MS, &mut ev);
    // duplicate observation: no samples
    ev.clear();
    d.observe(
        RegionId::Physics,
        11 * MS,
        Obs::Bytes {
            bytes: g.physics(),
            consistent: true,
        },
        &mut ev,
    );
    assert!(samples(&ev).is_empty());
    assert_eq!(d.stats.duplicates[0], 1);
    // 10 ms later at 333 Hz: producer updates in between were not observed
    ev.clear();
    let c0 = g.physics_counter();
    g.advance_to(20 * MS);
    let skipped = (g.physics_counter() - c0 - 1) as u64;
    assert!(skipped >= 2);
    d.observe(
        RegionId::Physics,
        20 * MS,
        Obs::Bytes {
            bytes: g.physics(),
            consistent: true,
        },
        &mut ev,
    );
    assert!(!samples(&ev).is_empty());
    assert_eq!(d.stats.skipped_updates, skipped);
    // wrap of the 32-bit counter is not a reset
    ev.clear();
    let mut w = g.physics().to_vec();
    w[..4].copy_from_slice(&i32::MAX.to_le_bytes());
    d.observe(
        RegionId::Physics,
        21 * MS,
        Obs::Bytes {
            bytes: &w,
            consistent: true,
        },
        &mut ev,
    );
    w[..4].copy_from_slice(&i32::MIN.to_le_bytes());
    w[28..32].copy_from_slice(&123.0f32.to_le_bytes());
    d.observe(
        RegionId::Physics,
        22 * MS,
        Obs::Bytes {
            bytes: &w,
            consistent: true,
        },
        &mut ev,
    );
    assert_eq!(d.stats.producer_resets, 0);
    assert!(!ev.iter().any(|e| matches!(e, Event::Session { .. })));
    // counter going back: producer reset -> new epoch before the samples
    ev.clear();
    g.reset();
    d.observe(
        RegionId::Physics,
        30 * MS,
        Obs::Bytes {
            bytes: g.physics(),
            consistent: true,
        },
        &mut ev,
    );
    assert_eq!(d.stats.producer_resets, 1);
    assert!(matches!(
        ev[0],
        Event::Session {
            epoch: 2,
            reason: StartReason::ProducerReset,
            ..
        }
    ));
    assert!(samples(&ev).iter().all(|s| s.epoch == 2));
    // bytes changed while the counter did not advance (seen around respawns
    // on the real captures): counted, never decoded
    ev.clear();
    let mut same = g.physics().to_vec();
    same[28..32].copy_from_slice(&77.0f32.to_le_bytes());
    d.observe(
        RegionId::Physics,
        31 * MS,
        Obs::Bytes {
            bytes: &same,
            consistent: true,
        },
        &mut ev,
    );
    assert_eq!(d.stats.same_counter_changed, 1);
    assert!(samples(&ev).is_empty());
}

#[test]
fn stale_disconnect_reconnect_and_identity_change() {
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(10 * MS);
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    feed(&mut d, &g, 10 * MS, &mut ev);
    assert_eq!(d.state().0, LiveState::Live);
    // paused producer: graphics keeps updating, physics does not
    g.set_paused(true);
    ev.clear();
    for k in 1..=70u64 {
        let t = (10 + 10 * k) * MS;
        g.advance_to(t);
        feed(&mut d, &g, t, &mut ev);
    }
    assert_eq!(d.state().0, LiveState::Stale);
    // stale physics data is never re-emitted; the graphics region still
    // updates, so only its channel (the brake bias) delivers samples
    let bias_ch = ds_ix(&d, "acevo.brake_bias");
    assert!(samples(&ev).iter().all(|x| x.channel == bias_ch));
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(
                e,
                Event::State {
                    state: LiveState::Stale,
                    ..
                }
            ))
            .count(),
        1
    );
    // resume: gap marker, then samples, state live again
    g.set_paused(false);
    ev.clear();
    g.advance_to(800 * MS);
    feed(&mut d, &g, 800 * MS, &mut ev);
    assert!(
        matches!(ev.iter().find(|e| matches!(e, Event::Gap { .. })).unwrap(),
        Event::Gap { from_ns: 0, to_ns, reason: GapReason::SourceGap } if *to_ns == 790 * MS as i64)
    );
    assert_eq!(d.state().0, LiveState::Live);
    // the game exits: every region goes away
    ev.clear();
    for r in RegionId::ALL {
        d.observe(r, 900 * MS, Obs::Unavailable, &mut ev);
    }
    assert!(ev.iter().any(|e| matches!(e, Event::Disconnected { .. })));
    assert_eq!(d.state().0, LiveState::Disconnected);
    assert_eq!(*d.compat(), Compat::Unknown);
    // restart with another car: new epoch, new identity
    let mut g2 = SynthGame::new(SynthConfig {
        car: "SYNTHETIC HATCH".into(),
        ..SynthConfig::default()
    });
    g2.advance_to(5 * MS);
    ev.clear();
    feed(&mut d, &g2, 2000 * MS, &mut ev);
    assert!(
        matches!(ev.iter().find(|e| matches!(e, Event::Session { .. })).unwrap(),
        Event::Session { epoch: 2, reason: StartReason::Connected, identity, .. } if identity.car == "SYNTHETIC HATCH")
    );
    // track change inside a running game: identity change, new epoch
    ev.clear();
    g2.load_session("SYNTHETIC HATCH", "synthetic_oval", "short");
    g2.advance_to(20 * MS);
    feed(&mut d, &g2, 2100 * MS, &mut ev);
    assert!(ev.iter().any(|e| matches!(e, Event::Session { epoch: 3, reason: StartReason::IdentityChanged, identity, .. } if identity.track == "synthetic_oval")));
}

#[test]
fn a_session_does_not_depend_on_the_car_model_text() {
    use telemetry_acevo::decode::CAR_WAIT_NS;
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(10 * MS);
    // the car model field is unreadable (not printable text)
    let mut gfx = g.graphics().to_vec();
    gfx[3086..3119].fill(0xff);
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    let feed_bad = |d: &mut Decoder, g: &SynthGame, gfx: &[u8], t: u64, ev: &mut Vec<Event>| {
        let b = |bytes| Obs::Bytes {
            bytes,
            consistent: true,
        };
        d.observe(RegionId::Static, t, b(g.statics()), ev);
        d.observe(RegionId::Graphics, t, b(gfx), ev);
        d.observe(RegionId::Physics, t, b(g.physics()), ev);
    };
    feed_bad(&mut d, &g, &gfx, 10 * MS, &mut ev);
    // not started yet: the text may still appear
    assert!(samples(&ev).is_empty());
    assert_eq!(d.state().0, LiveState::Waiting);
    g.advance_to(1000 * MS);
    feed_bad(&mut d, &g, &gfx, 1000 * MS, &mut ev);
    assert!(samples(&ev).is_empty());
    // after the wait the session starts with an unknown car
    let t = 10 * MS + CAR_WAIT_NS;
    g.advance_to(t);
    feed_bad(&mut d, &g, &gfx, t, &mut ev);
    let car = ev.iter().find_map(|e| match e {
        Event::Session { identity, .. } => Some(identity.car.clone()),
        _ => None,
    });
    assert_eq!(car.as_deref(), Some(""));
    assert!(!samples(&ev).is_empty());
    assert_eq!(d.state().0, LiveState::Live);
    // the text appears later: one new epoch with the car, none when it
    // disappears again
    ev.clear();
    g.advance_to(t + 50 * MS);
    feed(&mut d, &g, t + 50 * MS, &mut ev);
    assert!(ev.iter().any(|e| matches!(e, Event::Session { reason: StartReason::IdentityChanged, identity, .. } if identity.car == "SYNTHETIC GT3")));
    ev.clear();
    g.advance_to(t + 100 * MS);
    feed_bad(&mut d, &g, &gfx, t + 100 * MS, &mut ev);
    assert!(!ev.iter().any(|e| matches!(e, Event::Session { .. })));
    assert!(!samples(&ev).is_empty());
    // an all-zero graphics region still means "no session"
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    let zero = vec![0u8; GRAPHICS_SIZE];
    feed_bad(&mut d, &g, &zero, 0, &mut ev);
    feed_bad(&mut d, &g, &zero, 3 * CAR_WAIT_NS, &mut ev);
    assert!(samples(&ev).is_empty());
    assert_eq!(d.state().0, LiveState::Waiting);
}

// --------------------------------------------------- synthetic "machine"

/// The simulated PC: the game (when running) writes into three regions.
struct World {
    game: Option<SynthGame>,
    /// The mapping objects exist (a game created them and a handle is open).
    mapped: bool,
    regions: [MemRegion; 3],
    /// Game time offset: game clock = now - started_at.
    started_at: u64,
    /// `(tick, action)` script.
    script: Vec<(u64, Action)>,
    tick: u64,
    late_at: Option<u64>,
    /// Racy counter: advance the physics counter during the next N copies.
    racy: u32,
}

#[derive(Clone)]
enum Action {
    Start(SynthConfig),
    Exit,
    Pause(bool),
    Reset,
}

type Shared = Arc<Mutex<World>>;

fn world(script: Vec<(u64, Action)>) -> Shared {
    Arc::new(Mutex::new(World {
        game: None,
        mapped: false,
        regions: [
            MemRegion::new(PHYSICS_SIZE),
            MemRegion::new(GRAPHICS_SIZE),
            MemRegion::new(STATIC_SIZE),
        ],
        started_at: 0,
        script,
        tick: 0,
        late_at: None,
        racy: 0,
    }))
}

struct WorldTicker {
    w: Shared,
    now: u64,
    period: u64,
}

impl Ticker for WorldTicker {
    fn now_ns(&self) -> u64 {
        self.now
    }
    fn sleep_until(&mut self, t: u64) {
        self.now = self.now.max(t);
        let mut w = self.w.lock().unwrap();
        if w.late_at == Some(w.tick) {
            self.now += 5 * self.period;
        }
        let tick = w.tick;
        let acts: Vec<Action> = w
            .script
            .iter()
            .filter(|(k, _)| *k == tick)
            .map(|(_, a)| a.clone())
            .collect();
        for a in acts {
            match a {
                Action::Start(c) => {
                    w.game = Some(SynthGame::new(c));
                    w.mapped = true;
                    w.started_at = self.now;
                }
                Action::Exit => {
                    w.game = None;
                    w.mapped = false;
                }
                Action::Pause(p) => {
                    if let Some(g) = w.game.as_mut() {
                        g.set_paused(p);
                    }
                }
                Action::Reset => {
                    if let Some(g) = w.game.as_mut() {
                        g.reset();
                    }
                }
            }
        }
        let (now, started) = (self.now, w.started_at);
        if let Some(g) = w.game.as_mut() {
            g.advance_to(now - started);
            let (p, gr, s) = (
                g.physics().to_vec(),
                g.graphics().to_vec(),
                g.statics().to_vec(),
            );
            w.regions[0].write(|d| d.copy_from_slice(&p));
            w.regions[1].write(|d| d.copy_from_slice(&gr));
            w.regions[2].write(|d| d.copy_from_slice(&s));
        }
        w.tick += 1;
    }
}

/// A region handle: reads succeed while the handle exists, like a mapped
/// view (the mapping outlives the game while a handle is open).
struct Handle {
    w: Shared,
    region: MemRegion,
    physics: bool,
}

impl RegionSource for Handle {
    fn size(&self) -> usize {
        self.region.size()
    }
    fn copy_into(&self, buf: &mut [u8]) -> io::Result<()> {
        self.region.copy_into(buf)?;
        let mut w = self.w.lock().unwrap();
        if self.physics && w.racy > 0 {
            w.racy -= 1;
            self.region.write(|d| {
                let c = i32::from_le_bytes(d[..4].try_into().unwrap()) + 1;
                d[..4].copy_from_slice(&c.to_le_bytes());
            });
        }
        Ok(())
    }
    fn read_counter(&self, spec: &telemetry_acevo::region::CounterSpec) -> Option<i64> {
        self.region.read_counter(spec)
    }
}

struct WorldProvider(Shared);

impl RegionProvider for WorldProvider {
    fn open(&mut self, name: &str) -> io::Result<Box<dyn RegionSource>> {
        let w = self.0.lock().unwrap();
        if !w.mapped {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        let ix = ["physics", "graphics", "static"]
            .iter()
            .position(|s| name.ends_with(s))
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Ok(Box::new(Handle {
            w: self.0.clone(),
            region: w.regions[ix].clone(),
            physics: ix == 0,
        }))
    }
}

fn config(rate: u32, ticks: u64) -> AcquireConfig {
    let mut c = AcquireConfig::for_profile(&ACEVO_1_0, rate);
    c.max_ticks = Some(ticks);
    c
}

/// Sink that writes the observation kinds down.
#[derive(Default)]
struct Log(Vec<String>);

impl ObsSink for Log {
    fn observe(&mut self, o: &Observation<'_>) {
        let r = o.region.map_or("-".to_string(), |r| r.to_string());
        self.0.push(match o.kind {
            ObsKind::Opened { observed, captured } => format!("{r} opened {observed}/{captured}"),
            ObsKind::Data {
                changed,
                consistency,
                ..
            } => format!("{r} data changed={changed} {consistency:?}"),
            ObsKind::Unavailable { reason } => format!("{r} unavailable {reason}"),
            ObsKind::Overrun { late_ns } => format!("overrun {late_ns}"),
        });
    }
    fn finish(&mut self, reason: &str, _t: u64) {
        self.0.push(format!("end {reason}"));
    }
}

#[test]
fn acquisition_waits_connects_detects_exit_and_reconnects() {
    // 100 Hz. Game starts at tick 150 (1.5 s), exits at tick 400, restarts at 800.
    let w = world(vec![
        (150, Action::Start(SynthConfig::default())),
        (400, Action::Exit),
        (800, Action::Start(SynthConfig::default())),
    ]);
    w.lock().unwrap().late_at = Some(260);
    let cfg = config(100, 1000);
    let mut log = Log::default();
    let shared = AcquireShared::default();
    let sum = run(
        &cfg,
        &mut WorldProvider(w.clone()),
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        },
        &AtomicBool::new(false),
        &mut [&mut log],
        &shared,
    )
    .unwrap();
    assert_eq!(sum.end_reason, "tick limit");
    assert_eq!(sum.ticks, 1000);
    let l = &log.0;
    // waiting: one "unavailable" per region at the start, then at most 1/s
    let first_open = l.iter().position(|x| x.contains("opened")).unwrap();
    let waiting: Vec<&String> = l[..first_open].iter().collect();
    assert!(
        waiting.iter().all(|x| x.contains("unavailable")),
        "{waiting:?}"
    );
    assert_eq!(waiting.len(), 3 * 2, "{waiting:?}");
    // all three regions open with their mapping sizes
    for (r, size) in [(0, PHYSICS_SIZE), (1, GRAPHICS_SIZE), (2, STATIC_SIZE)] {
        assert!(l.contains(&format!("{r} opened {size}/{size}")), "{r}");
    }
    assert_eq!(sum.opens, 6, "3 regions x (first start + restart)");
    // overrun is explicit
    assert_eq!(sum.overruns, 1);
    assert!(l.iter().any(|x| x.starts_with("overrun")));
    // after the game exits the stale regions are reopened and found gone
    assert!(
        l.iter()
            .filter(|x| x.contains("unavailable mapping gone"))
            .count()
            == 3
    );
    // unchanged observations are reported as such, never dropped
    assert!(l.iter().any(
        |x| x == "2 data changed=false CounterStable" || x == "2 data changed=false Unchecked"
    ));
    assert!(l.iter().any(|x| x.starts_with("0 data changed=true")));
    assert_eq!(l.last().unwrap(), "end tick limit");
    // the static region never changes: reopened silently while the game runs
    assert!(shared.reopen_checks.load(Ordering::Relaxed) >= 2);
    let iv = shared.intervals();
    assert_eq!(iv.p50_us, 10_000);
    assert_eq!(iv.max_us, 60_000);
}

#[test]
fn acquisition_flags_torn_copies_and_stops_on_request() {
    let w = world(vec![(0, Action::Start(SynthConfig::default()))]);
    // the counter moves during the first 10 physics copies: 4 attempts each
    // for the first two observations, then stable again
    w.lock().unwrap().racy = 10;
    let mut cfg = config(100, 50);
    cfg.retries = 3;
    let mut log = Log::default();
    let sum = run(
        &cfg,
        &mut WorldProvider(w.clone()),
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        },
        &AtomicBool::new(false),
        &mut [&mut log],
        &AcquireShared::default(),
    )
    .unwrap();
    assert_eq!(sum.inconsistent, 2);
    assert_eq!(
        log.0.iter().filter(|x| x.contains("Inconsistent")).count(),
        2
    );
    // stop flag ends the loop before the first tick
    let stop = AtomicBool::new(true);
    let sum = run(
        &config(100, 50),
        &mut WorldProvider(w.clone()),
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        },
        &stop,
        &mut [&mut Log::default()],
        &AcquireShared::default(),
    )
    .unwrap();
    assert_eq!((sum.ticks, sum.end_reason.as_str()), (0, "stopped"));
    // invalid configurations are refused
    let mut bad = config(100, 1);
    bad.rate_hz = 0;
    assert!(bad.validate().is_err());
    bad.rate_hz = 5000;
    assert!(bad.validate().is_err());
}

// ---------------------------------------------------------- recorder

#[derive(Clone, Default)]
struct SharedBuf(Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuf {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Record a scripted run. Virtual time runs much faster than the writer
/// thread, so the queue is sized to hold the whole run unless a test
/// exercises the overflow itself.
fn record(
    w: &Shared,
    cfg: &AcquireConfig,
    mut opts: RecordOptions,
) -> (Vec<u8>, telemetry_acevo::capture::RecordSummary) {
    if opts.queue_frames == RecordOptions::default().queue_frames {
        opts.queue_frames = 1 << 16;
    }
    let buf = SharedBuf::default();
    let header = header_for(
        &cfg.regions,
        cfg.rate_hz,
        opts.mode,
        "synthetic-test",
        Some(ACEVO_1_0.id),
    );
    let mut rec = Recorder::start(buf.clone(), &header, opts).unwrap();
    run(
        cfg,
        &mut WorldProvider(w.clone()),
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 1_000_000_000 / u64::from(cfg.rate_hz),
        },
        &AtomicBool::new(false),
        &mut [&mut rec],
        &AcquireShared::default(),
    )
    .unwrap();
    let sum = rec.summary();
    drop(rec);
    let b = buf.0.lock().unwrap().clone();
    (b, sum)
}

fn file() -> FileInfo {
    FileInfo {
        file_name: "synthetic.straw".into(),
        sha256: "ab".repeat(32),
        size: 0,
    }
}

#[test]
fn version2_recording_roundtrip_dedup_and_report() {
    let script = vec![
        (100, Action::Start(SynthConfig::default())),
        (350, Action::Pause(true)),
        (420, Action::Pause(false)),
        (700, Action::Exit),
    ];
    let cfg = config(100, 1000);
    let (dedup, sum) = record(&world(script.clone()), &cfg, RecordOptions::default());
    assert_eq!(sum.lost_observations, 0);
    assert_eq!(sum.status, "stopped: ended (tick limit)");
    let rec = read_all(&dedup[..], 1 << 30).unwrap();
    assert_eq!(rec.version, 2);
    assert!(rec.is_complete());
    assert_eq!(rec.header.capture_mode.as_deref(), Some("dedup"));
    assert_eq!(
        rec.header
            .regions
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["physics", "graphics", "static"]
    );
    let n = |k| rec.frames.iter().filter(|f| f.kind == k).count();
    assert_eq!(n(FrameKind::RegionOpened), 3);
    assert_eq!(n(FrameKind::End), 1);
    assert!(
        n(FrameKind::Unchanged) > 600,
        "static + paused physics + 60 Hz graphics at 100 Hz"
    );
    assert!(
        rec.frames
            .windows(2)
            .all(|w| w[1].seq == w[0].seq + 1 && w[1].mono_ns >= w[0].mono_ns)
    );
    // the unchecked capture of the same run stores every observation
    let (full, _) = record(
        &world(script),
        &cfg,
        RecordOptions {
            mode: CaptureMode::Unchecked,
            ..RecordOptions::default()
        },
    );
    let rf = read_all(&full[..], 1 << 30).unwrap();
    assert_eq!(
        rf.frames
            .iter()
            .filter(|f| f.kind == FrameKind::Unchanged)
            .count(),
        0
    );
    assert!(full.len() > dedup.len());
    // ... and both decode to exactly the same sessions (dedup is lossless)
    let dec = |b: &[u8]| {
        let mut rd = RawReader::new(b).unwrap();
        decode_recording(
            &mut rd,
            &file(),
            DecodeOptions::default(),
            &ImportLimits::default(),
            true,
        )
        .unwrap()
    };
    let (sa, ra) = dec(&dedup);
    let (sb, rb) = dec(&full);
    assert_eq!(sa, sb);
    assert_eq!(sa.len(), 1);
    assert_eq!(ra.sessions, rb.sessions);
    // report: verified, complete, rates and the producer's counter rate
    assert!(ra.complete && ra.monotonic && ra.issue.is_none());
    assert_eq!(ra.end_reason.as_deref(), Some("tick limit"));
    assert!(matches!(ra.compat, Some(Compat::Supported { .. })));
    let phys = &ra.regions[0];
    assert_eq!(phys.sizes, vec![[PHYSICS_SIZE as u64, PHYSICS_SIZE as u64]]);
    assert!(
        (phys.observed_hz - 100.0).abs() < 0.5,
        "{}",
        phys.observed_hz
    );
    // the handle keeps the dead game's mapping readable until the stale
    // reopen (2 s): 8 s covered, of which 5.3 s carried new physics data
    assert!((phys.unique_hz - 66.3).abs() < 1.0, "{}", phys.unique_hz);
    let c = phys.counter_hz.unwrap();
    assert!(
        c > 330.0 && c < 336.0,
        "producer rate from the counter over active time: {c}"
    );
    // a producer slower than the polling rate is measured correctly too
    let g = ra.regions[1].counter_hz.unwrap();
    assert!(g > 59.0 && g < 61.0, "graphics producer rate: {g}");
    assert_eq!(phys.interval.p50_us, 10_000);
    let st = ra.decode_stats.as_ref().unwrap();
    assert!(
        st.skipped_updates > 1000,
        "333 Hz producer polled at 100 Hz: not lossless"
    );
    assert_eq!(st.stale_periods, 1);
    // the session: identity, explicit timestamps, no personal data
    let s = &sa[0];
    assert_eq!(s.meta.identity.car.as_ref().unwrap().value, "SYNTHETIC GT3");
    assert!(s.meta.identity.driver.is_none());
    assert!(s.meta.source.synthetic);
    assert_eq!(s.meta.source.mapping_version, ACEVO_1_0.id);
    assert!(!s.meta.notes.iter().any(|n| n.contains("PROVISIONAL")));
    let speed = s
        .channels
        .iter()
        .find(|c| c.descriptor.id == "acevo.speed")
        .unwrap();
    assert!(speed.len() > 400 && speed.timestamps.at(0) == Some(0));
    let json = serde_json::to_string(&s.meta).unwrap() + &serde_json::to_string(&ra).unwrap();
    assert!(!json.contains(PRIVATE_MARKER_NAME) && !json.contains(PRIVATE_MARKER_SURNAME));
    // deterministic: decoding again gives identical sessions and report
    let (sa2, ra2) = dec(&dedup);
    assert_eq!(
        (sa, serde_json::to_string(&ra).unwrap()),
        (sa2, serde_json::to_string(&ra2).unwrap())
    );
}

#[test]
fn interrupted_and_corrupt_recordings_are_reported_not_skipped() {
    let cfg = config(100, 300);
    let (bytes, _) = record(
        &world(vec![(0, Action::Start(SynthConfig::default()))]),
        &cfg,
        RecordOptions::default(),
    );
    let dec = |b: &[u8]| {
        let mut rd = RawReader::new(b).unwrap();
        decode_recording(
            &mut rd,
            &file(),
            DecodeOptions::default(),
            &ImportLimits::default(),
            true,
        )
        .unwrap()
    };
    let (full, _) = dec(&bytes);
    // cut inside the last third: all complete frames are decoded
    let cut = &bytes[..bytes.len() * 2 / 3];
    let (part, rep) = dec(cut);
    assert!(rep.issue.as_ref().unwrap().contains("truncated tail"));
    assert!(!rep.complete && rep.end_reason.is_none());
    let (a, b) = (&full[0].channels[0], &part[0].channels[0]);
    assert!(b.len() > 100 && b.len() < a.len());
    assert!(
        part[0]
            .meta
            .notes
            .iter()
            .any(|n| n.contains("incomplete recording"))
    );
    assert_eq!(part[0].meta.source.files[0].status, "partial");
    // a flipped payload byte: checksum mismatch, reading stops there
    let mut bad = bytes.clone();
    let at = bad.len() / 2;
    bad[at] ^= 0x40;
    let (_, rep) = dec(&bad);
    assert!(
        rep.issue.as_ref().unwrap().contains("corrupt"),
        "{:?}",
        rep.issue
    );
    // cut at a frame boundary without an End frame: interrupted, no issue
    let rec = read_all(&bytes[..], 1 << 30).unwrap();
    assert_eq!(rec.frames.last().unwrap().kind, FrameKind::End);
    let end_len = 49 + rec.frames.last().unwrap().payload.len();
    let (_, rep) = dec(&bytes[..bytes.len() - end_len]);
    assert!(rep.issue.is_none() && !rep.complete);
    assert!(rep.notes.iter().any(|n| n.contains("interrupted")));
    // unknown versions and foreign files are refused
    let mut v9 = bytes.clone();
    v9[8] = 9;
    assert!(
        RawReader::new(&v9[..])
            .unwrap_err()
            .to_string()
            .contains("unsupported raw format version 9")
    );
    assert!(RawReader::new(&b"not a recording at all"[..]).is_err());
    // header and frame sizes are bounded whatever the file claims
    let mut huge = bytes[..14].to_vec();
    huge[10..14].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(RawReader::new(&huge[..]).is_err());
    // sample limit: decoding stops, the report says so
    let mut rd = RawReader::new(&bytes[..]).unwrap();
    let (few, rep) = decode_recording(
        &mut rd,
        &file(),
        DecodeOptions::default(),
        &ImportLimits {
            max_samples: 500,
            ..ImportLimits::default()
        },
        true,
    )
    .unwrap();
    assert!(few[0].total_samples() <= 500);
    assert!(rep.notes.iter().any(|n| n.contains("limit")));
}

/// A writer that blocks until released (a stalled disk).
struct Gate {
    open: Arc<AtomicBool>,
    inner: SharedBuf,
    fail: Arc<AtomicBool>,
}

impl Write for Gate {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        while !self.open.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        self.inner.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn stalled_disk_never_blocks_acquisition_and_the_loss_is_in_the_file() {
    let w = world(vec![(0, Action::Start(SynthConfig::default()))]);
    let cfg = config(100, 400);
    let open = Arc::new(AtomicBool::new(true));
    let buf = SharedBuf::default();
    let header = header_for(
        &cfg.regions,
        100,
        CaptureMode::Unchecked,
        "synthetic-test",
        None,
    );
    let gate = Gate {
        open: open.clone(),
        inner: buf.clone(),
        fail: Arc::new(AtomicBool::new(false)),
    };
    let mut rec = Recorder::start(
        gate,
        &header,
        RecordOptions {
            mode: CaptureMode::Unchecked,
            queue_frames: 16,
            ..RecordOptions::default()
        },
    )
    .unwrap();
    let shared = rec.shared();
    // the disk stalls right after the header; acquisition runs 400 ticks
    open.store(false, Ordering::SeqCst);
    let mut log = Log::default();
    let t0 = std::time::Instant::now();
    {
        let mut ticker = WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        };
        let mut c = cfg.clone();
        c.max_ticks = Some(399);
        // run without calling finish on the recorder: keep it for later
        struct NoFinish<'a>(&'a mut Recorder);
        impl ObsSink for NoFinish<'_> {
            fn observe(&mut self, o: &Observation<'_>) {
                self.0.observe(o);
            }
        }
        run(
            &c,
            &mut WorldProvider(w.clone()),
            &mut ticker,
            &AtomicBool::new(false),
            &mut [&mut NoFinish(&mut rec), &mut log],
            &AcquireShared::default(),
        )
        .unwrap();
    }
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "acquisition must not wait for the disk"
    );
    // every observation reached the other sink
    assert_eq!(
        log.0.iter().filter(|x| x.contains(" data ")).count(),
        3 * 399
    );
    let lost = shared.lost.load(Ordering::Relaxed);
    assert!(lost > 1000, "{lost}");
    // the queue (16) plus the one frame the writer holds while it is stuck
    assert!(shared.queue_high_water.load(Ordering::Relaxed) <= 17);
    // the disk recovers: the next observation stores the gap first
    open.store(true, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while shared.queue_depth.load(Ordering::Relaxed) > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    rec.observe(&Observation {
        region: Some(2),
        mono_ns: 5_000 * MS,
        kind: ObsKind::Unavailable { reason: "test" },
    });
    let sum = rec.close();
    assert!(sum.recorder_gaps >= 1);
    let bytes = buf.0.lock().unwrap().clone();
    let recd = read_all(&bytes[..], 1 << 30).unwrap();
    assert!(recd.is_complete());
    // every lost observation is accounted for by a gap frame
    let gaps: Vec<_> = recd
        .frames
        .iter()
        .filter(|f| f.kind == FrameKind::RecorderGap)
        .collect();
    assert_eq!(gaps.len() as u64, sum.recorder_gaps);
    let n: u64 = gaps
        .iter()
        .map(|g| u64::from_le_bytes(g.payload[..8].try_into().unwrap()))
        .sum();
    assert_eq!(n, lost);
    for g in &gaps {
        let first = u64::from_le_bytes(g.payload[8..16].try_into().unwrap());
        let last = u64::from_le_bytes(g.payload[16..24].try_into().unwrap());
        assert!(first <= last && last <= g.mono_ns);
    }
    let stored = recd
        .frames
        .iter()
        .filter(|f| matches!(f.kind, FrameKind::Snapshot))
        .count() as u64;
    assert_eq!(stored + lost, 3 * 399, "stored + lost = acquired");
    // the report carries the loss
    let mut rd = RawReader::new(&bytes[..]).unwrap();
    let (_, rep) = decode_recording(
        &mut rd,
        &file(),
        DecodeOptions::default(),
        &ImportLimits::default(),
        true,
    )
    .unwrap();
    assert_eq!(
        (rep.recorder_gaps, rep.lost_observations),
        (sum.recorder_gaps, lost)
    );
}

#[test]
fn closing_a_recorder_on_a_dead_disk_is_bounded() {
    // The disk never comes back: closing must not hang (it would block the
    // shutdown of the server), and the status must say what happened.
    let w = world(vec![(0, Action::Start(SynthConfig::default()))]);
    let cfg = config(100, 100);
    let open = Arc::new(AtomicBool::new(true));
    let header = header_for(
        &cfg.regions,
        100,
        CaptureMode::Unchecked,
        "synthetic-test",
        None,
    );
    let gate = Gate {
        open: open.clone(),
        inner: SharedBuf::default(),
        fail: Arc::new(AtomicBool::new(false)),
    };
    let mut rec = Recorder::start(
        gate,
        &header,
        RecordOptions {
            mode: CaptureMode::Unchecked,
            queue_frames: 8,
            ..RecordOptions::default()
        },
    )
    .unwrap();
    open.store(false, Ordering::SeqCst);
    let t0 = std::time::Instant::now();
    // `run` ends by calling finish on the recorder, i.e. it closes it
    run(
        &cfg,
        &mut WorldProvider(w.clone()),
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        },
        &AtomicBool::new(false),
        &mut [&mut rec],
        &AcquireShared::default(),
    )
    .unwrap();
    let took = t0.elapsed();
    assert!(took < Duration::from_secs(6), "{took:?}");
    assert!(took >= telemetry_acevo::capture::CLOSE_TIMEOUT);
    let s = rec.summary();
    assert!(s.status.contains("did not finish in time"), "{}", s.status);
    assert!(s.lost_observations > 200);
    // let the abandoned writer thread end
    open.store(true, Ordering::SeqCst);
}

#[test]
fn recorder_stops_visibly_at_limits_and_on_write_errors() {
    let cfg = config(100, 300);
    // size limit
    let (bytes, sum) = record(
        &world(vec![(0, Action::Start(SynthConfig::default()))]),
        &cfg,
        RecordOptions {
            mode: CaptureMode::Unchecked,
            max_bytes: 20_000,
            ..RecordOptions::default()
        },
    );
    assert_eq!(sum.status, "stopped: size limit reached");
    assert!(bytes.len() < 40_000);
    let rec = read_all(&bytes[..], 1 << 30).unwrap();
    assert!(rec.is_complete());
    assert_eq!(rec.frames.last().unwrap().payload, b"byte limit");
    // free-space floor
    let (bytes, sum) = record(
        &world(vec![(0, Action::Start(SynthConfig::default()))]),
        &config(100, 600),
        RecordOptions {
            free_space: Some(Box::new(|| Some(1000))),
            min_free_bytes: 1 << 20,
            ..RecordOptions::default()
        },
    );
    assert_eq!(sum.status, "stopped: free disk space below the floor");
    assert_eq!(
        read_all(&bytes[..], 1 << 30)
            .unwrap()
            .frames
            .last()
            .unwrap()
            .payload,
        b"free space floor"
    );
    // write error
    let w = world(vec![(0, Action::Start(SynthConfig::default()))]);
    let fail = Arc::new(AtomicBool::new(false));
    let header = header_for(
        &cfg.regions,
        100,
        CaptureMode::Dedup,
        "synthetic-test",
        None,
    );
    let mut rec = Recorder::start(
        Gate {
            open: Arc::new(AtomicBool::new(true)),
            inner: SharedBuf::default(),
            fail: fail.clone(),
        },
        &header,
        RecordOptions::default(),
    )
    .unwrap();
    fail.store(true, Ordering::SeqCst);
    run(
        &cfg,
        &mut WorldProvider(w.clone()),
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        },
        &AtomicBool::new(false),
        &mut [&mut rec],
        &AcquireShared::default(),
    )
    .unwrap();
    assert_eq!(rec.summary().status, "stopped: write error (StorageFull)");
}

#[test]
fn version1_recordings_of_the_released_recorder_still_decode() {
    use telemetry_acevo::recorder::{RecordLimits, Region, record as record_v1};
    use telemetry_acevo::region::{RecorderConfig, RegionSpec};
    // The v0.0.3 discovery configuration: three regions, no counters.
    let cfg = RecorderConfig {
        schema_label: "acevo-discovery-unverified-v1".into(),
        game_build: None,
        regions: ["physics", "graphics", "static"]
            .iter()
            .map(|id| RegionSpec {
                id: id.to_string(),
                mapping_name: format!("Local\\acevo_pmf_{id}"),
                counter: None,
                max_bytes: 1 << 20,
            })
            .collect(),
    };
    let w = world(vec![(0, Action::Start(SynthConfig::default()))]);
    let regions = w.lock().unwrap().regions.clone();
    let srcs: Vec<Region<'_>> = regions.iter().map(|m| Region { source: m }).collect();
    let (bytes, sum) = record_v1(
        Vec::new(),
        &cfg,
        &srcs,
        &RecordLimits {
            max_ticks: Some(200),
            ..RecordLimits::default()
        },
        &mut WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(sum.snapshots, 600);
    assert_eq!(
        u16::from_le_bytes([bytes[8], bytes[9]]),
        1,
        "the discovery recorder still writes version 1"
    );
    let mut rd = RawReader::new(&bytes[..]).unwrap();
    let (sessions, rep) = decode_recording(
        &mut rd,
        &file(),
        DecodeOptions::default(),
        &ImportLimits::default(),
        true,
    )
    .unwrap();
    assert_eq!(rep.format_version, 1);
    assert!(rep.complete && rep.decoded);
    assert_eq!(
        rep.regions[0].sizes,
        vec![[PHYSICS_SIZE as u64, PHYSICS_SIZE as u64]]
    );
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].total_samples() > 3000);
    // a recording of other regions is verified but not decoded
    let other = RecorderConfig {
        regions: vec![RegionSpec {
            id: "x".into(),
            mapping_name: "Local\\x".into(),
            counter: None,
            max_bytes: 64,
        }],
        ..cfg
    };
    let m = MemRegion::new(64);
    let (bytes, _) = record_v1(
        Vec::new(),
        &other,
        &[Region { source: &m }],
        &RecordLimits {
            max_ticks: Some(5),
            ..RecordLimits::default()
        },
        &mut WorldTicker {
            w: world(vec![]),
            now: 0,
            period: 10 * MS,
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    let mut rd = RawReader::new(&bytes[..]).unwrap();
    let (s, rep) = decode_recording(
        &mut rd,
        &file(),
        DecodeOptions::default(),
        &ImportLimits::default(),
        true,
    )
    .unwrap();
    assert!(s.is_empty() && !rep.decoded && rep.complete);
}

// ------------------------------------------------------ live source

fn drain(src: &mut dyn TelemetrySource) -> Vec<SourceEvent> {
    let mut v = Vec::new();
    loop {
        match src.next_event(Duration::from_secs(10)) {
            Ok(Some(e)) => {
                let end = matches!(e, SourceEvent::Ended { .. });
                v.push(e);
                if end {
                    return v;
                }
            }
            Ok(None) => panic!("live source stalled"),
            Err(_) => return v,
        }
    }
}

#[test]
fn live_source_equals_raw_replay_of_its_own_recording() {
    let script = vec![
        (120, Action::Start(SynthConfig::default())),
        (300, Action::Pause(true)),
        (450, Action::Pause(false)),
        (500, Action::Reset),
        (700, Action::Exit),
        (
            1100,
            Action::Start(SynthConfig {
                car: "SYNTHETIC HATCH".into(),
                ..SynthConfig::default()
            }),
        ),
    ];
    let w = world(script);
    let cfg = config(200, 3000);
    let buf = SharedBuf::default();
    let header = header_for(
        &cfg.regions,
        cfg.rate_hz,
        CaptureMode::Dedup,
        "synthetic-test",
        Some(ACEVO_1_0.id),
    );
    let rec = Recorder::start(
        buf.clone(),
        &header,
        RecordOptions {
            queue_frames: 1 << 16,
            ..RecordOptions::default()
        },
    )
    .unwrap();
    let mut live = spawn(
        LiveOptions {
            acquire: cfg,
            decode: DecodeOptions::default(),
            synthetic: true,
            event_queue: 1 << 18,
        },
        Box::new(WorldProvider(w.clone())),
        Box::new(WorldTicker {
            w: w.clone(),
            now: 0,
            period: 5 * MS,
        }),
        Some(rec),
    )
    .unwrap();
    let probe = live.probe();
    let events = drain(&mut live);
    live.stop();
    // live view
    let headers: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Header(h) => Some(h.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        headers.len(),
        3,
        "connect, producer reset, reconnect with another car"
    );
    assert_eq!(
        headers[2].session.identity.car.as_ref().unwrap().value,
        "SYNTHETIC HATCH"
    );
    assert!(
        headers
            .iter()
            .all(|h| h.mode == telemetry_core::source::SourceMode::Live)
    );
    assert!(headers[0].session.id != headers[2].session.id);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, SourceEvent::Disconnected { .. }))
            .count(),
        1
    );
    assert!(events.iter().any(|e| matches!(
        e,
        SourceEvent::Gap {
            reason: GapReason::SourceGap,
            ..
        }
    )));
    let live_samples: Vec<(u32, i64, u64, SampleValidity)> = events
        .iter()
        .flat_map(|e| match e {
            SourceEvent::Samples(v) => v.clone(),
            _ => Vec::new(),
        })
        .map(|s| (s.channel, s.t_ns, s.value.to_bits(), s.validity))
        .collect();
    assert!(live_samples.len() > 10_000);
    let st = probe.status();
    assert_eq!(st.kind, "acevo");
    assert!(st.synthetic && st.recording.starts_with("stopped: ended"));
    assert_eq!(st.compat.as_deref(), Some("supported"));
    let diag = probe.diagnostics().to_string();
    assert!(diag.contains("\"dropped_samples\":0") && !diag.contains(PRIVATE_MARKER_NAME));
    // raw replay of the recording made during that run
    let bytes = buf.0.lock().unwrap().clone();
    let mut rd = RawReader::new(&bytes[..]).unwrap();
    let (sessions, rep) = decode_recording(
        &mut rd,
        &file(),
        DecodeOptions::default(),
        &ImportLimits::default(),
        true,
    )
    .unwrap();
    assert!(rep.complete && rep.lost_observations == 0);
    assert_eq!(
        sessions.len(),
        2,
        "the reset stays inside the first stored session"
    );
    assert_eq!(rep.sessions[0].producer_resets, 1);
    let mut replay: Vec<(u32, i64, u64, SampleValidity)> = Vec::new();
    for s in &sessions {
        let t0: i64 = s.meta.source_metadata["acevo.capture_t0_ns"]
            .parse()
            .unwrap();
        for (c, ch) in s.channels.iter().enumerate() {
            for i in 0..ch.len() {
                let (v, val) = ch.value(i).unwrap();
                replay.push((
                    c as u32,
                    ch.timestamps.at(i).unwrap() + t0,
                    v.to_bits(),
                    val,
                ));
            }
        }
    }
    // same order on both sides: by capture time, then channel (physics and
    // graphics channels have their own observation times)
    let mut live_samples = live_samples;
    live_samples.sort_by_key(|x| (x.1, x.0));
    replay.sort_by_key(|x| (x.1, x.0));
    assert_eq!(live_samples.len(), replay.len());
    assert!(
        live_samples == replay,
        "live decoding and raw replay must produce identical samples"
    );
}

#[test]
fn slow_consumer_drops_samples_explicitly_and_keeps_control_events() {
    let w = world(vec![(0, Action::Start(SynthConfig::default()))]);
    let mut live = spawn(
        LiveOptions {
            acquire: config(100, 2000),
            decode: DecodeOptions::default(),
            synthetic: true,
            event_queue: 8,
        },
        Box::new(WorldProvider(w.clone())),
        Box::new(WorldTicker {
            w: w.clone(),
            now: 0,
            period: 10 * MS,
        }),
        None,
    )
    .unwrap();
    let probe = live.acevo_probe();
    // do not read until acquisition (virtual time, fast) has run for a while
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while probe.diagnostics()["event_queue"]["dropped_samples"]
        .as_u64()
        .is_none_or(|n| n <= 1000)
    {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let events = drain(&mut live);
    // the header came first and was not lost; drops are marked by overflow gaps
    assert!(matches!(events[0], SourceEvent::Header(_)));
    assert!(events.iter().any(|e| matches!(
        e,
        SourceEvent::Gap {
            reason: GapReason::Overflow,
            ..
        }
    )));
    assert!(matches!(events.last().unwrap(), SourceEvent::Ended { .. }));
    assert!(
        probe.diagnostics()["event_queue"]["overflow_gaps"]
            .as_u64()
            .unwrap()
            >= 1
    );
    // after the end the source reports disconnection, it never blocks
    assert!(live.next_event(Duration::from_millis(1)).is_err());
}

// ------------------------------------------- real time, real regions

/// The synthetic game in real time: on Windows through real named
/// mappings and `OpenFileMappingW(FILE_MAP_READ)`, elsewhere through
/// in-process regions. Waiting, live, exit, reconnect.
#[test]
fn live_source_follows_a_real_time_synthetic_game() {
    use telemetry_acevo::devsim::{Script, start};
    use telemetry_acevo::recorder::RealTicker;
    let (sim, provider) = start(Script::parse("start=0.4,exit=1.6,restart=2.4").unwrap()).unwrap();
    let mut acquire = AcquireConfig::for_profile_with_prefix(&ACEVO_1_0, &sim.prefix, 200);
    // faster stale reopen so the exit is noticed within the test
    acquire.reopen_stale_ns = 300 * MS;
    acquire.open_retry_ns = 100 * MS;
    let mut live = spawn(
        LiveOptions {
            acquire,
            decode: DecodeOptions::default(),
            synthetic: true,
            event_queue: 1 << 16,
        },
        provider,
        Box::new(RealTicker::new()),
        None,
    )
    .unwrap();
    let probe = live.acevo_probe();
    assert_eq!(probe.status().state, LiveState::Waiting);
    let t0 = std::time::Instant::now();
    let (mut headers, mut samples, mut disconnects) = (0, 0usize, 0);
    let mut states = vec![LiveState::Waiting];
    while t0.elapsed() < Duration::from_millis(3600) {
        match live.next_event(Duration::from_millis(20)) {
            Ok(Some(SourceEvent::Header(_))) => headers += 1,
            Ok(Some(SourceEvent::Samples(v))) => samples += v.len(),
            Ok(Some(SourceEvent::Disconnected { .. })) => disconnects += 1,
            Ok(_) => {}
            Err(e) => panic!("{e}"),
        }
        let s = probe.status().state;
        if states.last() != Some(&s) {
            states.push(s);
        }
    }
    live.stop();
    drop(sim);
    assert_eq!(headers, 2, "{states:?}");
    assert_eq!(disconnects, 1, "{states:?}");
    assert!(samples > 2000, "{samples}");
    assert!(
        states.contains(&LiveState::Live) && states.contains(&LiveState::Disconnected),
        "{states:?}"
    );
    // live again after the restart (a loaded machine may show a short
    // stale period at any moment, so the last state is not asserted)
    let gone = states
        .iter()
        .position(|s| *s == LiveState::Disconnected)
        .unwrap();
    assert!(states[gone..].contains(&LiveState::Live), "{states:?}");
    let d = probe.diagnostics();
    assert!(d["acquisition"]["opens"].as_u64().unwrap() >= 6);
    assert_eq!(d["event_queue"]["dropped_samples"], 0);
}
