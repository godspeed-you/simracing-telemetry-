//! R12 replay and protocol: opt-in position stream (`track-1`), track
//! state ordering across epochs, geometry endpoint, unavailable state for
//! sessions without a position source, 60-vehicle synthetic field, v1
//! compatibility and slow clients. Synthetic data only.

mod common;

use common::*;
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_storage::{ImportEvidence, Store, StoreOptions};
use telemetry_track::position::{MAX_POS_FRAME, MSG_POSITIONS, PositionFrame, decode};
use tokio_tungstenite::tungstenite::Message;

struct Tx {
    _dir: TempDir,
    store: std::path::PathBuf,
    laps: String,
    plain: String,
    geometry: String,
}

/// Store with the synthetic laps session (synthetic positions), its
/// imported synthetic geometry, and a session without position channels.
fn fixture() -> Tx {
    let dir = TempDir::new("track");
    let store = dir.0.join("store");
    let (mut st, _) = Store::open(
        &store,
        StoreOptions {
            min_free_bytes: 0,
            ..StoreOptions::default()
        },
    )
    .unwrap();
    let s = telemetry_reference::synthld::default_session();
    let sess = import_ld(
        InputFile {
            file_name: "laps.ld",
            bytes: &s.ld,
        },
        Some(InputFile {
            file_name: "laps.ldx",
            bytes: &s.ldx,
        }),
        &ImportOptions::default(),
    )
    .unwrap();
    st.insert_session_with(
        &sess,
        &ImportEvidence {
            car_folder: None,
            layout_folder: Some("Synthetic Circuit".into()),
        },
    )
    .unwrap();
    let laps = sess.meta.id.as_str().to_string();
    let (ld, ldx) = telemetry_motec::synth::generate_dashboard(60, 15);
    let p = import_ld(
        InputFile {
            file_name: "d.ld",
            bytes: &ld,
        },
        Some(InputFile {
            file_name: "d.ldx",
            bytes: &ldx,
        }),
        &ImportOptions::default(),
    )
    .unwrap();
    st.insert_session(&p).unwrap();
    let plain = p.meta.id.as_str().to_string();
    drop(st);
    let geometry =
        telemetry_server::track::import_geometry(&store, &s.geometry.canonical_json()).unwrap();
    Tx {
        _dir: dir,
        store,
        laps,
        plain,
        geometry,
    }
}

/// Everything a positions client saw, in order.
#[derive(Default, Debug)]
struct PSeen {
    /// ("text type", epoch) and ("pos", epoch) in arrival order.
    order: Vec<(String, u32)>,
    states: Vec<serde_json::Value>,
    frames: Vec<PositionFrame>,
    sizes: Vec<usize>,
    close: Option<u16>,
    welcome: Option<serde_json::Value>,
}

async fn hello_pos(r: &Running, protocols: &[u32], positions: Option<bool>, hz: Option<u16>) -> Ws {
    let mut ws = ws_connect(r, Some(&r.origin), None).await.unwrap();
    let mut h = serde_json::json!({"type":"hello","protocols":protocols,"rate_hz":30,"channels":["motec.SPEED"]});
    if let Some(p) = positions {
        h["positions"] = serde_json::json!(p);
    }
    if let Some(z) = hz {
        h["positions_hz"] = serde_json::json!(z);
    }
    ws.send(Message::Text(h.to_string().into())).await.unwrap();
    ws
}

async fn read_pos(ws: &mut Ws, dur: Duration, s: &mut PSeen) {
    let end = tokio::time::Instant::now() + dur;
    while let Ok(Some(Ok(m))) = tokio::time::timeout(
        end.saturating_duration_since(tokio::time::Instant::now()),
        ws.next(),
    )
    .await
    {
        match m {
            Message::Text(t) => {
                let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
                let ty = v["type"].as_str().unwrap_or("").to_string();
                let e = v["epoch"].as_u64().unwrap_or(0) as u32;
                if ty == "welcome" {
                    s.welcome = Some(v.clone());
                }
                if ty == "track_state" {
                    s.states.push(v.clone());
                }
                s.order.push((ty, e));
            }
            Message::Binary(b) if b.len() >= 2 && b[1] == MSG_POSITIONS => {
                let f = decode(&b).expect("valid position frame");
                s.order.push(("pos".into(), f.epoch));
                s.sizes.push(b.len());
                s.frames.push(f);
            }
            Message::Binary(_) => {}
            Message::Close(c) => {
                s.close = c.map(|c| u16::from(c.code));
                return;
            }
            _ => {}
        }
    }
}

async fn operator(r: &Running) -> (String, String) {
    pair(r, r.codes.operator.as_deref().unwrap()).await
}

async fn cmd(r: &Running, oc: &(String, String), b: serde_json::Value) -> Resp {
    post(
        r,
        "/api/v1/replay/commands",
        &b.to_string(),
        Some(&oc.0),
        Some(&oc.1),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn positions_stream_with_state_before_frames_and_epoch_resets() {
    watchdog(120, async {
        let fx = fixture();
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        cfg.initial_session = Some(fx.laps.clone());
        let r = start(cfg).await;
        let oc = operator(&r).await;
        let mut ws = hello_pos(&r, &[2], Some(true), None).await;
        let mut s = PSeen::default();
        assert_eq!(cmd(&r, &oc, serde_json::json!({"id":"p","op":"play","session_id":fx.laps})).await.status, 200);
        read_pos(&mut ws, Duration::from_secs(2), &mut s).await;
        let w = s.welcome.clone().unwrap();
        assert_eq!(w["positions"], 20);
        assert_eq!(w["limits"]["max_vehicles"], 60);
        let st = &s.states[0];
        assert_eq!(st["status"], "available", "{st}");
        assert_eq!(st["geometry"]["id"], fx.geometry.as_str());
        assert_eq!(st["geometry"]["provenance"]["kind"], "synthetic");
        assert_eq!(st["source"]["quality"], "synthetic");
        // 20 Hz for ~2 s, own vehicle only, the first frame resets
        assert!(s.frames.len() >= 25, "{}", s.frames.len());
        assert!(s.frames[0].reset);
        assert!(s.frames.iter().all(|f| f.vehicles.len() == 1 && f.own == Some(0)));
        assert!(s.frames.iter().skip(1).filter(|f| f.vehicles[0].xy.is_some()).count() > 20);
        let first_state = s.order.iter().position(|(k, _)| k == "track_state").unwrap();
        let first_pos = s.order.iter().position(|(k, _)| k == "pos").unwrap();
        assert!(first_state < first_pos);
        // seek: a new track_state precedes every frame of the new epoch,
        // whose first frame resets trails and interpolation
        let e0 = r.hub.epoch();
        let n0 = s.order.len();
        let resp = cmd(&r, &oc, serde_json::json!({"id":"sk","op":"seek","session_id":fx.laps,"epoch":e0,"position_ns":150e9})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        read_pos(&mut ws, Duration::from_secs(2), &mut s).await;
        let e1 = r.hub.epoch();
        assert!(e1 > e0);
        let after = &s.order[n0..];
        let st_i = after.iter().position(|(k, e)| k == "track_state" && *e == e1).expect("state of the new epoch");
        let pos_i = after.iter().position(|(k, e)| k == "pos" && *e == e1).expect("frames of the new epoch");
        assert!(st_i < pos_i, "{after:?}");
        assert!(after[st_i..].iter().all(|(k, e)| k != "pos" || *e == e1), "no old-epoch frame after the new state");
        let first_new = s.frames.iter().find(|f| f.epoch == e1).unwrap();
        assert!(first_new.reset && first_new.vehicles[0].discontinuity);
        assert!(first_new.t_ns >= 150_000_000_000);
        // pause: frames keep the same position (no movement invented)
        let pr = cmd(&r, &oc, serde_json::json!({"id":"pa","op":"pause","session_id":fx.laps,"epoch":r.hub.epoch()})).await;
        assert_eq!(pr.status, 200, "{}", pr.body);
        // drain frames sent before the pause took effect (they may still be
        // in the socket buffer), then compare the frames that follow
        let mut drained = PSeen::default();
        read_pos(&mut ws, Duration::from_millis(500), &mut drained).await;
        let mut p = PSeen::default();
        read_pos(&mut ws, Duration::from_millis(800), &mut p).await;
        let xs: Vec<_> = p.frames.iter().map(|f| f.vehicles[0].xy).collect();
        assert!(xs.len() > 5 && xs.windows(2).all(|w| w[0] == w[1]), "{xs:?}");
        // geometry endpoint: canonical JSON, immutable
        let g = get(&r, &format!("/api/v2/track/geometry/{}", fx.geometry), None).await;
        assert_eq!(g.status, 200);
        assert_eq!(g.header("cache-control"), Some("private, max-age=31536000, immutable"));
        let parsed = telemetry_track::Geometry::from_json(g.body.as_bytes()).unwrap();
        assert_eq!(parsed.content_id(), fx.geometry);
        assert_eq!(get(&r, "/api/v2/track/geometry/nothex", None).await.status, 400);
        assert_eq!(get(&r, &format!("/api/v2/track/geometry/{}", "0".repeat(64)), None).await.status, 404);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_without_a_position_source_are_unavailable() {
    watchdog(120, async {
        let fx = fixture();
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        cfg.initial_session = Some(fx.plain.clone());
        cfg.synthetic_field = 10;
        let r = start(cfg).await;
        let oc = operator(&r).await;
        let mut ws = hello_pos(&r, &[2], Some(true), Some(10)).await;
        assert_eq!(
            cmd(
                &r,
                &oc,
                serde_json::json!({"id":"p","op":"play","session_id":fx.plain})
            )
            .await
            .status,
            200
        );
        let mut s = PSeen::default();
        read_pos(&mut ws, Duration::from_secs(1), &mut s).await;
        let st = &s.states[0];
        assert_eq!(st["status"], "unavailable");
        assert!(
            st["reason"]
                .as_str()
                .unwrap()
                .contains("no world coordinates"),
            "{st}"
        );
        assert!(st["geometry"].is_null() && st["source"].is_null());
        assert!(
            s.frames.is_empty(),
            "no positions, not even synthetic opponents"
        );
        // switching to the synthetic session: a new state, then frames
        let resp = cmd(
            &r,
            &oc,
            serde_json::json!({"id":"sel","op":"select","session_id":fx.laps}),
        )
        .await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(
            cmd(
                &r,
                &oc,
                serde_json::json!({"id":"p2","op":"play","session_id":fx.laps})
            )
            .await
            .status,
            200
        );
        read_pos(&mut ws, Duration::from_secs(2), &mut s).await;
        let last = s.states.last().unwrap();
        assert_eq!(last["status"], "available", "{last}");
        assert_eq!(last["source"]["opponents"], 9);
        let f = s.frames.last().expect("frames at 10 Hz");
        assert_eq!(f.vehicles.len(), 10);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sixty_vehicles_v1_compatibility_and_slow_clients() {
    watchdog(120, async {
        let fx = fixture();
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        cfg.initial_session = Some(fx.laps.clone());
        cfg.synthetic_field = 60;
        let r = start(cfg).await;
        let oc = operator(&r).await;
        // v1 with positions: refused; v2 without opt-in: no position frames
        let mut v1 = hello_pos(&r, &[1], Some(true), None).await;
        let mut s1 = PSeen::default();
        read_pos(&mut v1, Duration::from_secs(2), &mut s1).await;
        assert_eq!(s1.close, Some(4400));
        let mut plain = hello_pos(&r, &[2], None, None).await;
        // a slow positions client (never reads) and a healthy one
        let mut slow = ws_connect_small_rcvbuf(&r, 4096).await;
        let h = serde_json::json!({"type":"hello","protocols":[2],"rate_hz":60,"positions":true});
        slow.send(Message::Text(h.to_string().into()))
            .await
            .unwrap();
        let mut ws = hello_pos(&r, &[2], Some(true), Some(20)).await;
        assert_eq!(
            cmd(
                &r,
                &oc,
                serde_json::json!({"id":"p","op":"play","session_id":fx.laps})
            )
            .await
            .status,
            200
        );
        let resp = cmd(
            &r,
            &oc,
            serde_json::json!({"id":"sp","op":"speed","session_id":fx.laps,"speed":10.0}),
        )
        .await;
        assert_eq!(resp.status, 200);
        let mut s = PSeen::default();
        let mut sp = PSeen::default();
        tokio::join!(
            read_pos(&mut ws, Duration::from_secs(3), &mut s),
            read_pos(&mut plain, Duration::from_secs(3), &mut sp),
        );
        assert!(
            sp.frames.is_empty() && sp.states.is_empty(),
            "no positions without opt-in"
        );
        assert!(
            s.frames.len() >= 45,
            "healthy client keeps ~20 Hz: {}",
            s.frames.len()
        );
        let f = s.frames.last().unwrap();
        assert_eq!(f.vehicles.len(), 60);
        assert_eq!(*s.sizes.last().unwrap(), MAX_POS_FRAME);
        let mut ids: Vec<u8> = f.vehicles.iter().map(|v| v.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 60);
        assert!(f.vehicles[1..].iter().all(|v| v.race_pos.is_some()));
        drop(slow);
        let d = r.hub.diagnostics();
        println!("track diagnostics: {}", d["track"]);
        assert_eq!(d["track"]["opponents"], 59);
        let rep = r.stop().await;
        assert!(rep.replay_stopped);
    })
    .await;
}
