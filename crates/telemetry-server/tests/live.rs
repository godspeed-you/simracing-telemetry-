//! SPEC-005A: the live source in the hub (ADR-0014). Synthetic sources
//! only: a scripted fake for exact protocol assertions and the native
//! adapter over the synthetic game for the end-to-end path.

mod common;

use common::*;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telemetry_acevo::abi::{ACEVO_1_0, RegionId};
use telemetry_acevo::decode::{DecodeOptions, Decoder, Event, Obs};
use telemetry_acevo::synth::{PRIVATE_MARKER_NAME, PRIVATE_MARKER_SURNAME, SynthConfig, SynthGame};
use telemetry_core::sample::SampleValidity;
use telemetry_core::session::{SessionId, SessionMeta};
use telemetry_core::source::{
    LiveProbe, LiveSource, LiveState, LiveStatus, Sample, SourceError, SourceEvent, SourceMode,
    StreamHeader, TelemetrySource,
};
use telemetry_server::ServeConfig;
use telemetry_storage::{Store, StoreOptions};

fn empty_store(tag: &str) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new(tag);
    let store = dir.0.join("store");
    Store::open(
        &store,
        StoreOptions {
            min_free_bytes: 0,
            ..StoreOptions::default()
        },
    )
    .unwrap();
    (dir, store)
}

// ------------------------------------------------------- scripted source

struct FakeProbe(Mutex<LiveStatus>);

impl LiveProbe for FakeProbe {
    fn status(&self) -> LiveStatus {
        self.0.lock().unwrap().clone()
    }
    fn diagnostics(&self) -> serde_json::Value {
        serde_json::json!({"kind": "fake"})
    }
}

struct FakeLive {
    rx: Receiver<SourceEvent>,
    probe: Arc<FakeProbe>,
}

impl TelemetrySource for FakeLive {
    fn mode(&self) -> SourceMode {
        SourceMode::Live
    }
    fn next_event(&mut self, timeout: Duration) -> Result<Option<SourceEvent>, SourceError> {
        match self.rx.recv_timeout(timeout) {
            Ok(e) => Ok(Some(e)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err(SourceError::Disconnected),
        }
    }
}

impl LiveSource for FakeLive {
    fn probe(&self) -> Arc<dyn LiveProbe> {
        self.probe.clone()
    }
}

struct Script {
    tx: Sender<SourceEvent>,
    probe: Arc<FakeProbe>,
    meta: SessionMeta,
    seq: u64,
}

impl Script {
    fn set(&self, state: LiveState, detail: &str) {
        let mut g = self.probe.0.lock().unwrap();
        g.state = state;
        g.detail = detail.into();
    }

    fn header(&self, epoch: u32) {
        let mut m = self.meta.clone();
        m.id = SessionId::from_source_sha256(&format!("{epoch:016x}"));
        self.tx
            .send(SourceEvent::Header(StreamHeader::new(
                SourceMode::Live,
                epoch,
                Arc::new(m),
            )))
            .unwrap();
    }

    /// One sample per channel at `t_ns`; channel `c` gets `base + c`.
    fn samples(&mut self, epoch: u32, t_ns: i64, base: f64) {
        let n = self.meta.channels.len() as u32;
        let v = (0..n)
            .map(|c| {
                self.seq += 1;
                Sample {
                    seq: self.seq,
                    epoch,
                    channel: c,
                    t_ns,
                    source_t_ns: None,
                    value: base + f64::from(c),
                    validity: SampleValidity::Valid,
                }
            })
            .collect();
        self.tx.send(SourceEvent::Samples(v)).unwrap();
    }
}

/// A scripted live source with the native adapter's channel descriptors.
fn fake() -> (Box<dyn LiveSource>, Script) {
    // real descriptors: decode one synthetic observation
    let mut g = SynthGame::new(SynthConfig::default());
    g.advance_to(1_000_000);
    let mut d = Decoder::new(DecodeOptions::default());
    let mut ev = Vec::new();
    for (r, b) in [
        (RegionId::Static, g.statics()),
        (RegionId::Graphics, g.graphics()),
        (RegionId::Physics, g.physics()),
    ] {
        d.observe(
            r,
            0,
            Obs::Bytes {
                bytes: b,
                consistent: true,
            },
            &mut ev,
        );
    }
    let Some(Event::Session {
        identity,
        unverified,
        ..
    }) = ev.iter().find(|e| matches!(e, Event::Session { .. }))
    else {
        panic!("no session")
    };
    let meta = telemetry_acevo::session::session_meta(
        SessionId::from_source_sha256(&"0".repeat(16)),
        &ACEVO_1_0,
        identity,
        *unverified,
        d.descriptors(),
        Vec::new(),
        0,
        Vec::new(),
        Default::default(),
    );
    let probe = Arc::new(FakeProbe(Mutex::new(LiveStatus {
        kind: "acevo".into(),
        state: LiveState::Waiting,
        detail: "waiting for the simulator".into(),
        compat: None,
        abi: None,
        decoder: None,
        recording: "off".into(),
        synthetic: true,
    })));
    let (tx, rx) = channel();
    (
        Box::new(FakeLive {
            rx,
            probe: probe.clone(),
        }),
        Script {
            tx,
            probe,
            meta,
            seq: 0,
        },
    )
}

async fn start_live(cfg: ServeConfig, src: Box<dyn LiveSource>) -> Running {
    let r = start(cfg).await;
    r.hub.attach_live(src).unwrap();
    r
}

fn last_state(seen: &Seen) -> serde_json::Value {
    (*seen.of_type("state").last().expect("a state message")).clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_lifecycle_epochs_aliases_and_snapshots() {
    watchdog(60, async {
        let (_dir, store) = empty_store("live1");
        let (src, mut sc) = fake();
        let r = start_live(local_cfg(&store), src).await;
        // --- waiting: live mode, idle, no schema, no data
        let mut ws = ws_hello(&r, None, 60, Some(vec!["motec.SPEED", "motec.GEAR", "acevo.rpm", "vehicle.speed", "motec.NOPE", "motec.STEERANGLE"])).await;
        let mut seen = Seen::default();
        assert!(read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| !s.of_type("state").is_empty()).await);
        let st = last_state(&seen);
        assert_eq!((st["mode"].as_str(), st["lifecycle"].as_str()), (Some("live"), Some("idle")));
        assert_eq!(st["source"]["state"], "waiting");
        assert_eq!(st["source"]["kind"], "acevo");
        assert!(st["session_id"].is_null() && seen.of_type("schema").is_empty());
        // --- the game appears: header -> epoch, schema with aliases
        let e0 = st["epoch"].as_u64().unwrap();
        sc.set(LiveState::Live, "");
        sc.header(1);
        assert!(read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| !s.of_type("schema").is_empty()).await);
        let schema = seen.of_type("schema")[0].clone();
        let e1 = schema["epoch"].as_u64().unwrap();
        assert!(e1 > e0);
        let ix = |id: &str| schema["channels"].as_array().unwrap().iter().position(|c| c["id"] == id).unwrap() as u64;
        // requested MoTeC export ids resolve by canonical role; nothing is renamed
        assert_eq!(schema["aliases"]["motec.SPEED"], ix("acevo.speed"));
        assert_eq!(schema["aliases"]["motec.GEAR"], ix("acevo.gear"));
        assert_eq!(schema["aliases"]["vehicle.speed"], ix("acevo.speed"));
        assert!(schema["aliases"].get("acevo.rpm").is_none(), "a real id is not an alias");
        // the steering input has no canonical mapping: stays unavailable
        let un: Vec<&str> = schema["unavailable"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(un, ["motec.NOPE", "motec.STEERANGLE"]);
        let sub: Vec<u64> = schema["subscribed"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert_eq!(sub, { let mut v = vec![ix("acevo.speed"), ix("acevo.gear"), ix("acevo.rpm")]; v.sort(); v });
        assert_eq!(schema["session"]["status"], "live");
        assert_eq!(schema["session"]["car"], "SYNTHETIC GT3");
        let st = last_state(&seen);
        assert_eq!((st["lifecycle"].as_str(), st["source"]["state"].as_str()), (Some("playing"), Some("live")));
        assert_eq!(st["synthetic"], true);
        // --- samples arrive in frames of the current epoch
        for k in 0..30 {
            sc.samples(1, 1_000_000_000 + k * 10_000_000, 100.0 + k as f64);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let speed = ix("acevo.speed") as u32;
        assert!(read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| {
            s.frames.iter().flat_map(|f| &f.frame.blocks).filter(|b| b.channel == speed).map(|b| b.samples.len()).sum::<usize>() >= 30
        }).await);
        assert!(seen.frames.iter().all(|f| u64::from(f.frame.epoch) == e1));
        let vals: Vec<f64> = seen.frames.iter().flat_map(|f| &f.frame.blocks).filter(|b| b.channel == speed).flat_map(|b| b.samples.iter().map(|s| s.value)).collect();
        assert_eq!(vals.first().copied(), Some(100.0 + f64::from(speed)));
        assert_eq!(vals.last().copied(), Some(129.0 + f64::from(speed)));
        // only subscribed channels are sent
        let chans: std::collections::BTreeSet<u64> = seen.frames.iter().flat_map(|f| &f.frame.blocks).map(|b| u64::from(b.channel)).collect();
        assert!(chans.iter().all(|c| sub.contains(c)));
        // --- a late client gets the newest values in its snapshot
        let mut ws2 = ws_hello(&r, None, 30, None).await;
        let mut seen2 = Seen::default();
        assert!(read_until(&mut ws2, Duration::from_secs(5), &mut seen2, |s| !s.of_type("snapshot").is_empty()).await);
        let snap = seen2.of_type("snapshot")[0].clone();
        let latest = snap["latest"].as_array().unwrap();
        assert_eq!(latest.len(), sc.meta.channels.len(), "default subscription: every available live channel");
        let sp = latest.iter().find(|l| l["ch"] == u64::from(speed)).unwrap();
        assert_eq!((sp["v"].as_f64(), sp["validity"].as_str()), (Some(129.0 + f64::from(speed)), Some("valid")));
        // --- stale: state says so, lifecycle stays playing, position advances
        sc.set(LiveState::Stale, "no new physics data");
        assert!(read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| last_state(s)["source"]["state"] == "stale").await);
        assert_eq!(last_state(&seen)["lifecycle"], "playing");
        let p0 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let p1 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        assert!(p1 - p0 > 200_000_000, "the live position follows the clock so silent channels age: {p0} {p1}");
        // --- the game exits
        sc.set(LiveState::Disconnected, "the simulator's shared memory is gone");
        sc.tx.send(SourceEvent::Disconnected { at_ns: 2_000_000_000 }).unwrap();
        assert!(read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| last_state(s)["lifecycle"] == "ended").await);
        let st = last_state(&seen);
        assert_eq!((st["source_connected"].as_bool(), st["source"]["state"].as_str()), (Some(false), Some("disconnected")));
        // --- restart: a new epoch; nothing of the old epoch is delivered afterwards
        let n_frames = seen.frames.len();
        sc.set(LiveState::Live, "");
        sc.header(2);
        sc.samples(2, 3_000_000_000, 500.0);
        assert!(read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| s.of_type("schema").len() >= 2
            && s.frames.iter().flat_map(|f| &f.frame.blocks).any(|b| b.channel == speed && b.samples.iter().any(|x| x.value >= 500.0))).await);
        let e2 = seen.of_type("schema")[1]["epoch"].as_u64().unwrap();
        assert!(e2 > e1);
        assert!(seen.frames[n_frames..].iter().filter(|f| !f.frame.blocks.is_empty()).all(|f| u64::from(f.frame.epoch) == e2));
        assert!(seen.of_type("schema")[1]["session"]["id"] != schema["session"]["id"]);
        assert_eq!(last_state(&seen)["lifecycle"], "playing");
        // the map and the comparison say why they are unavailable
        let mut ws3 = ws_connect(&r, Some(&r.origin), None).await.unwrap();
        use futures_util::SinkExt;
        ws3.send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"hello","protocols":[2],"rate_hz":30,"channels":["acevo.speed"],"comparison":true,"positions":true,"positions_hz":10}).to_string().into(),
        )).await.unwrap();
        let mut seen3 = Seen::default();
        assert!(read_until(&mut ws3, Duration::from_secs(5), &mut seen3, |s| !s.of_type("track_state").is_empty() && !s.of_type("comparison_state").is_empty()).await, "{:?}", seen3.texts);
        let ts = seen3.of_type("track_state")[0].clone();
        assert_eq!(ts["status"], "unavailable");
        assert!(ts["reason"].as_str().unwrap().contains("not validated"));
        assert_eq!(seen3.of_type("comparison_state")[0]["status"], "inactive");
        let report = r.stop().await;
        assert!(report.replay_stopped && report.clients_left == 0);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_control_is_rejected_and_capabilities_say_live() {
    watchdog(60, async {
        let fx = fixture(5);
        let (src, sc) = fake();
        let mut cfg = lan_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start_live(cfg, src).await;
        let (cookie, csrf) = pair(&r, &r.codes.operator.clone().unwrap()).await;
        let caps = get(&r, "/api/v1/capabilities", Some(&cookie)).await.json();
        assert_eq!(caps["source_modes"], serde_json::json!(["live"]));
        assert_eq!(caps["native_sources"], serde_json::json!(["acevo"]));
        assert_eq!(caps["aliases"], "aliases-1");
        // every replay command is refused with one explicit reason, waiting or live
        for round in 0..2 {
            for op in ["select", "play", "pause", "seek", "speed", "restart", "stop"] {
                let cmd = serde_json::json!({"id": format!("c-{op}-{round}"), "op": op, "session_id": fx.session, "epoch": 0, "position_ns": 0, "speed": 1.0}).to_string();
                let resp = post(&r, "/api/v1/replay/commands", &cmd, Some(&cookie), Some(&csrf)).await;
                assert_eq!(resp.status, 409, "{op}");
                assert_eq!(resp.json()["reason"], "live_source", "{op}");
                assert_eq!(resp.json()["state"]["mode"], "live");
            }
            sc.set(LiveState::Live, "");
            sc.header(1);
            assert!(eventually(Duration::from_secs(5), || r.hub.state_value()["lifecycle"] == "playing").await);
        }
        // the stored session is still listed, but cannot be selected while live
        assert_eq!(get(&r, "/api/v1/sessions", Some(&cookie)).await.json()["total"], 1);
        assert!(r.hub.state_value()["session_id"].as_str().unwrap() != fx.session);
        // --session is refused for a live server
        assert!(r.hub.startup_select(&fx.session, false).await.unwrap_err().contains("live source"));
        // a viewer cannot send commands at all (unchanged)
        let (vc, vcsrf) = pair(&r, &r.codes.viewer.clone().unwrap()).await;
        let cmd = serde_json::json!({"id":"v1","op":"play","session_id":fx.session}).to_string();
        assert_eq!(post(&r, "/api/v1/replay/commands", &cmd, Some(&vc), Some(&vcsrf)).await.status, 403);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_and_dead_sources_are_explicit_errors() {
    watchdog(60, async {
        let (_dir, store) = empty_store("live3");
        let (src, sc) = fake();
        let r = start_live(local_cfg(&store), src).await;
        sc.set(
            LiveState::Unsupported,
            "interface version \"9.9\" is not in the ledger",
        );
        assert!(
            eventually(Duration::from_secs(5), || r.hub.state_value()["lifecycle"]
                == "error")
            .await
        );
        let st = r.hub.state_value();
        assert!(st["error"].as_str().unwrap().contains("9.9"));
        assert_eq!(st["source"]["state"], "unsupported");
        assert!(st["session_id"].is_null(), "no session, no schema, no data");
        // back to waiting clears the error
        sc.set(LiveState::Waiting, "waiting for the simulator");
        assert!(
            eventually(Duration::from_secs(5), || r.hub.state_value()["lifecycle"]
                == "idle")
            .await
        );
        assert!(r.hub.state_value()["error"].is_null());
        // the source dies without an end event
        drop(sc);
        assert!(
            eventually(Duration::from_secs(5), || r.hub.state_value()["lifecycle"]
                == "error")
            .await
        );
        assert!(
            r.hub.state_value()["error"]
                .as_str()
                .unwrap()
                .contains("stopped unexpectedly")
        );
        // a second source cannot be attached
        let (src2, _sc2) = fake();
        assert!(r.hub.attach_live(src2).is_err());
        let report = r.stop().await;
        assert!(report.replay_stopped);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_client_does_not_slow_ingest_or_other_clients() {
    watchdog(90, async {
        let (_dir, store) = empty_store("live4");
        let (src, mut sc) = fake();
        let mut cfg = local_cfg(&store);
        cfg.write_timeout = Duration::from_millis(500);
        cfg.socket_send_buffer = Some(8 * 1024);
        let r = start_live(cfg, src).await;
        sc.set(LiveState::Live, "");
        sc.header(1);
        // a client that completes the handshake and then never reads
        let mut stalled = ws_connect_small_rcvbuf(&r, 4096).await;
        use futures_util::SinkExt;
        stalled
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({"type":"hello","protocols":[1],"rate_hz":60,"channels":null})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let mut ws = ws_hello(&r, None, 60, None).await;
        let mut seen = Seen::default();
        assert!(
            read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| !s
                .of_type("schema")
                .is_empty())
            .await
        );
        // 4 s of data at 200 Hz from the source thread
        let n_ch = sc.meta.channels.len() as u64;
        let feeder = std::thread::spawn(move || {
            for k in 0..800i64 {
                sc.samples(1, k * 5_000_000, k as f64);
                std::thread::sleep(Duration::from_millis(5));
            }
            sc
        });
        let t0 = std::time::Instant::now();
        assert!(
            read_until(&mut ws, Duration::from_secs(20), &mut seen, |s| {
                s.frames
                    .iter()
                    .flat_map(|f| &f.frame.blocks)
                    .any(|b| b.samples.iter().any(|x| x.t_ns >= 799 * 5_000_000))
            })
            .await
        );
        let sc = feeder.join().unwrap();
        // the healthy client kept its cadence while the other one was stalled
        let frames = seen
            .frames
            .iter()
            .filter(|f| !f.frame.blocks.is_empty())
            .count();
        let secs = t0.elapsed().as_secs_f64();
        assert!(
            frames as f64 / secs > 40.0,
            "{frames} frames in {secs:.2} s"
        );
        // every sample was ingested: acquisition never waited for a client
        assert_eq!(diag(&r, "samples_in"), 800 * n_ch);
        // the stalled client was dropped by the write timeout, not the others
        assert!(
            eventually(Duration::from_secs(10), || diag(&r, "write_timeouts")
                + diag(&r, "slow_disconnects")
                >= 1)
            .await
        );
        assert_eq!(r.hub.client_count(), 1);
        drop(sc);
        drop(stalled);
        r.stop().await;
    })
    .await;
}

// --------------------------------------------- native adapter end to end

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_adapter_streams_records_and_follows_restarts() {
    use telemetry_acevo::acquire::AcquireConfig;
    use telemetry_acevo::capture::{CaptureMode, RecordOptions, Recorder, header_for};
    use telemetry_acevo::devsim;
    use telemetry_acevo::live::{LiveOptions, spawn};
    use telemetry_acevo::recorder::RealTicker;
    watchdog(90, async {
        let (dir, store) = empty_store("live5");
        // the "game" starts 0.5 s after the server, exits at 2.0 s, returns at 2.8 s
        let (sim, provider) =
            devsim::start(devsim::Script::parse("start=0.5,exit=2.0,restart=2.8").unwrap())
                .unwrap();
        let mut acquire = AcquireConfig::for_profile_with_prefix(&ACEVO_1_0, &sim.prefix, 200);
        acquire.reopen_stale_ns = 300_000_000;
        acquire.open_retry_ns = 100_000_000;
        let file = dir.0.join("live.straw");
        let header = header_for(
            &acquire.regions,
            200,
            CaptureMode::Dedup,
            "synthetic-test",
            Some(ACEVO_1_0.id),
        );
        let rec = Recorder::start(
            std::io::BufWriter::new(std::fs::File::create(&file).unwrap()),
            &header,
            RecordOptions::default(),
        )
        .unwrap();
        let live = spawn(
            LiveOptions {
                acquire,
                decode: DecodeOptions::default(),
                synthetic: true,
                event_queue: 4096,
            },
            provider,
            Box::new(RealTicker::new()),
            Some(rec),
        )
        .unwrap();
        let r = start_live(local_cfg(&store), Box::new(live)).await;
        assert_eq!(r.hub.state_value()["source"]["state"], "waiting");
        let mut ws = ws_hello(
            &r,
            None,
            60,
            Some(vec![
                "motec.SPEED",
                "motec.RPMS",
                "motec.GEAR",
                "motec.THROTTLE",
                "motec.BRAKE",
            ]),
        )
        .await;
        let mut seen = Seen::default();
        // two sessions (before and after the restart) with data in both
        let have = |s: &Seen| {
            let schemas = s.of_type("schema");
            schemas.len() >= 2 && {
                let e2 = schemas[1]["epoch"].as_u64().unwrap();
                s.frames
                    .iter()
                    .filter(|f| u64::from(f.frame.epoch) == e2 && !f.frame.blocks.is_empty())
                    .count()
                    > 20
            }
        };
        assert!(
            read_until(&mut ws, Duration::from_secs(30), &mut seen, have).await,
            "states: {:?}",
            seen.of_type("state")
                .iter()
                .map(|s| s["source"]["state"].clone())
                .collect::<Vec<_>>()
        );
        let states: Vec<String> = seen
            .of_type("state")
            .iter()
            .filter_map(|s| s["source"]["state"].as_str().map(str::to_string))
            .collect();
        for want in ["waiting", "live", "disconnected"] {
            assert!(states.iter().any(|s| s == want), "{want} in {states:?}");
        }
        assert_eq!(
            seen.of_type("state").last().unwrap()["source"]["recording"],
            "on"
        );
        // decoded values are the synthetic car's: speed 60..240 km/h, forward gears
        let schema = seen.of_type("schema")[0].clone();
        let speed = schema["aliases"]["motec.SPEED"].as_u64().unwrap() as u32;
        let gear = schema["aliases"]["motec.GEAR"].as_u64().unwrap() as u32;
        let vals = |ch: u32| -> Vec<f64> {
            seen.frames
                .iter()
                .flat_map(|f| &f.frame.blocks)
                .filter(|b| b.channel == ch)
                .flat_map(|b| {
                    b.samples
                        .iter()
                        .filter(|s| s.validity == telemetry_server::protocol::V_VALID)
                        .map(|s| s.value)
                })
                .collect()
        };
        let sp = vals(speed);
        assert!(
            sp.len() > 100 && sp.iter().all(|v| (59.0..=241.0).contains(v)),
            "{:?}",
            &sp[..5]
        );
        assert!(
            vals(gear)
                .iter()
                .all(|g| (1.0..=6.0).contains(g) && g.fract() == 0.0)
        );
        let c = &schema["channels"][speed as usize];
        assert_eq!(
            (
                c["id"].as_str(),
                c["source_unit"].as_str(),
                c["canonical_id"].as_str()
            ),
            (Some("acevo.speed"), Some("km/h"), Some("vehicle.speed"))
        );
        assert_eq!(c["mapping_verified"], false);
        assert_eq!(schema["channels"][gear as usize]["kind"], "discrete");
        // no personal data anywhere a client or an operator can see
        let diag = r.hub.diagnostics();
        assert_eq!(diag["live"]["kind"], "acevo");
        assert!(diag["live"]["acquisition"]["ticks"].as_u64().unwrap() > 100);
        let visible = format!("{diag} {:?}", seen.texts);
        assert!(
            !visible.contains(PRIVATE_MARKER_NAME) && !visible.contains(PRIVATE_MARKER_SURNAME)
        );
        // shutdown is bounded and ends the recording properly
        let t0 = std::time::Instant::now();
        let report = r.stop().await;
        assert!(report.replay_stopped && report.clients_left == 0);
        assert!(t0.elapsed() < Duration::from_secs(8));
        drop(sim);
        let f = std::fs::File::open(&file).unwrap();
        let mut rd = telemetry_acevo::raw::RawReader::new(std::io::BufReader::new(f)).unwrap();
        let (sessions, rep) = telemetry_acevo::import::decode_recording(
            &mut rd,
            &telemetry_acevo::import::FileInfo {
                file_name: "live.straw".into(),
                sha256: "cd".repeat(32),
                size: 0,
            },
            DecodeOptions::default(),
            &telemetry_acevo::import::ImportLimits::default(),
            true,
        )
        .unwrap();
        assert!(rep.complete, "{:?} {:?}", rep.issue, rep.end_reason);
        assert_eq!(rep.lost_observations, 0);
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().all(|s| s.total_samples() > 1000));
    })
    .await;
}
