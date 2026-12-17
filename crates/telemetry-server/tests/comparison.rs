//! SPEC-003B server tests (R06 replay/offline equivalence on the server
//! path, R08 protocol/security): version negotiation, v1 compatibility,
//! comparison ordering across epochs, API roles, malicious payloads and
//! limits. Synthetic data only.

mod common;

use common::*;
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use telemetry_analysis::intervals::BoundarySource;
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_reference::Library;
use telemetry_reference::compare::{Request, compare};
use telemetry_reference::index::index_session;
use telemetry_reference::intervals::classify_sessions;
use telemetry_reference::refs::create_full;
use telemetry_server::comparison::{CmpState, decode_cmp, prepare};
use telemetry_server::protocol::decode_frame;
use telemetry_storage::{ImportEvidence, Store, StoreOptions};
use tokio_tungstenite::tungstenite::Message;

struct Lx {
    _dir: TempDir,
    store: std::path::PathBuf,
    session: String,
    laps: Vec<String>,
    lap_bounds: Vec<(i64, i64)>,
    reference: String,
    data: Arc<telemetry_core::session::Session>,
}

/// Store with the synthetic four-lap session, a reference on lap 1 and the
/// shared selection set to it.
fn laps_fixture(select: bool) -> Lx {
    let dir = TempDir::new("cmp");
    let store = dir.0.join("store");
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
    let (mut st, _) = Store::open(
        &store,
        StoreOptions {
            min_free_bytes: 0,
            ..StoreOptions::default()
        },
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
    let id = sess.meta.id.as_str().to_string();
    let mut lib = Library::new(st);
    index_session(&mut lib, &id).unwrap();
    let si = classify_sessions(&mut lib, &[]).unwrap().remove(0);
    let laps: Vec<_> = si
        .intervals
        .iter()
        .filter(|i| i.start.source == BoundarySource::Ldx && i.end.source == BoundarySource::Ldx)
        .cloned()
        .collect();
    let r = create_full(&mut lib, &id, &laps[0].key, "lap 1", "test").unwrap();
    if select {
        lib.store
            .set_selection(std::slice::from_ref(&r.id), "test")
            .unwrap();
    }
    Lx {
        _dir: dir,
        store,
        session: id,
        laps: laps.iter().map(|i| i.key.clone()).collect(),
        lap_bounds: laps.iter().map(|i| (i.start.t_ns, i.end.t_ns)).collect(),
        reference: r.id,
        data: Arc::new(sess),
    }
}

#[test]
fn server_engine_final_result_equals_offline_comparison() {
    // R06: the hub's engine, advanced in irregular clock steps (as replay
    // batches at different speeds would), gives bit-identical final points
    // for a finished lap as the offline comparison.
    let fx = laps_fixture(true);
    let p = prepare(&fx.store, Some(&fx.data));
    assert_eq!(p.status, "active", "{:?}", p.reasons);
    let (t0, t1) = fx.lap_bounds[1];
    let off = {
        let st = Store::open_read_only(&fx.store, StoreOptions::default()).unwrap();
        let mut lib = Library::new(st);
        compare(
            &mut lib,
            &Request {
                session: fx.session.clone(),
                interval_key: fx.laps[1].clone(),
                references: vec![fx.reference.clone()],
                partial_start_ns: None,
            },
        )
        .unwrap()
    };
    let off_pts = &off.payload.slots[0].points;
    for (k, step) in [16_666_667i64, 333_333_333, 1_700_000_001]
        .into_iter()
        .enumerate()
    {
        let mut c = CmpState::default();
        let p = prepare(&fx.store, Some(&fx.data));
        // the rebuild job (normally on the comparison worker) runs inline
        if let Some(job) = c.install(Arc::new(p), 1, 0) {
            let built = job.run(&|| false).expect("not cancelled");
            assert!(c.complete(built));
        }
        let mut t = 0;
        let mut texts = Vec::new();
        let mut hist_at_end = Vec::new();
        while t < t1 + 500_000_000 {
            t += step;
            texts.extend(c.advance(t.min(t1)));
            if t >= t1 && hist_at_end.is_empty() {
                hist_at_end = c.history(0);
            }
        }
        // the lap's run ended at its end boundary; its history up to t1
        let live: Vec<_> = hist_at_end
            .into_iter()
            .filter(|q| q.t_ns > t0 && q.t_ns <= t1)
            .collect();
        let ends = texts
            .iter()
            .filter(|t| t.contains("\"event\":\"end\""))
            .count();
        println!(
            "step {step}: {} live points, {} offline points, {} run ends",
            live.len(),
            off_pts.len(),
            ends
        );
        // the run is still open at exactly t1 (the end resolves on the next
        // SPEED sample); compare the common domain
        let n = live.len().min(off_pts.len());
        assert!(
            n + 2 >= off_pts.len(),
            "case {k}: coverage {n} of {}",
            off_pts.len()
        );
        for (a, b) in live.iter().zip(off_pts.iter()).take(n.saturating_sub(1)) {
            assert_eq!(a.t_ns, b.t_ns);
            if b.quality == telemetry_analysis::Quality::Anchored && a.quality == b.quality {
                assert_eq!(a.u_m, b.u_m, "u at {}", a.t_ns);
                assert_eq!(a.delta_s, b.delta_s);
            }
        }
    }
}

fn record2(
    m: Message,
    seen: &mut Seen,
    cmp: &mut Vec<telemetry_server::comparison::DecodedCmp>,
    versions: &mut Vec<u8>,
) -> bool {
    match m {
        Message::Binary(b) if b.len() >= 2 && b[1] == 2 => {
            cmp.push(decode_cmp(&b).expect("valid comparison frame"));
            true
        }
        Message::Binary(b) => {
            versions.push(b[0]);
            let mut v = b.to_vec();
            v[0] = 1; // identical layout; the v1 decoder checks the version byte
            seen.frames
                .push(decode_frame(&v, seen.channel_count).expect("valid frame"));
            true
        }
        other => record(other, seen),
    }
}

async fn hello(r: &Running, protocols: &[u32], comparison: Option<bool>) -> Ws {
    let mut ws = ws_connect(r, Some(&r.origin), None).await.unwrap();
    let mut h = serde_json::json!({"type":"hello","protocols":protocols,"rate_hz":60,"channels":["motec.SPEED"]});
    if let Some(c) = comparison {
        h["comparison"] = serde_json::json!(c);
    }
    ws.send(Message::Text(h.to_string().into())).await.unwrap();
    ws
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn negotiation_v1_unchanged_and_v2_comparison_stream() {
    watchdog(120, async {
        let fx = laps_fixture(true);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        cfg.initial_speed = 10.0;
        let r = start(cfg).await;
        // capabilities advertise both protocols
        let caps = get(&r, "/api/v2/capabilities", None).await;
        assert_eq!(caps.status, 200, "{}", caps.body);
        assert_eq!(caps.json()["protocols"], serde_json::json!([2, 1]));
        assert_eq!(caps.json()["store"]["migrated"], true);
        // comparison with protocol 1 is a protocol violation
        let mut bad = hello(&r, &[1], Some(true)).await;
        let mut s0 = Seen::default();
        read_for(&mut bad, Duration::from_millis(500), &mut s0).await;
        assert_eq!(s0.close, Some(4400));
        // v1 client: welcome protocol 1, version-1 frames, no comparison
        let mut v1 = hello(&r, &[1], None).await;
        let mut s1 = Seen::default();
        let (mut c1, mut ver1) = (Vec::new(), Vec::new());
        // v2 client with comparison
        let mut v2 = hello(&r, &[2, 1], Some(true)).await;
        let mut s2 = Seen::default();
        let (mut c2, mut ver2) = (Vec::new(), Vec::new());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        while tokio::time::Instant::now() < deadline {
            tokio::select! {
                m = v1.next() => { if let Some(Ok(m)) = m { record2(m, &mut s1, &mut c1, &mut ver1); } }
                m = v2.next() => { if let Some(Ok(m)) = m { record2(m, &mut s2, &mut c2, &mut ver2); } }
            }
            let lap1_end = fx.lap_bounds[0].1;
            if s2.texts.iter().any(|t| t["type"] == "comparison_run" && t["event"] == "end" && t["t_ns"].as_i64().unwrap_or(0) >= lap1_end) && c2.len() > 50 {
                break;
            }
        }
        assert_eq!(s1.of_type("welcome")[0]["protocol"], 1);
        assert!(s1.texts.iter().all(|t| !t["type"].as_str().unwrap_or("").starts_with("comparison")));
        assert!(c1.is_empty() && ver1.iter().all(|&v| v == 1) && !ver1.is_empty());
        assert_eq!(s2.of_type("welcome")[0]["protocol"], 2);
        assert_eq!(s2.of_type("welcome")[0]["comparison"], true);
        assert!(ver2.iter().all(|&v| v == 2) && !ver2.is_empty());
        let states = s2.of_type("comparison_state");
        assert!(!states.is_empty());
        let last = states.last().unwrap();
        assert_eq!(last["status"], "active", "{last}");
        assert_eq!(last["slots"][0]["reference_id"], fx.reference.as_str());
        // every comparison frame belongs to a generation/epoch announced before
        let cgen = last["generation"].as_u64().unwrap() as u32;
        assert!(c2.iter().all(|f| f.generation == cgen));
        assert!(c2.iter().all(|f| f.blocks.iter().all(|b| b.4.len() <= 16)));
        let runs = s2.of_type("comparison_run");
        let end = runs
            .iter()
            .find(|t| t["event"] == "end" && t["t_ns"].as_i64().unwrap_or(0) >= fx.lap_bounds[0].1)
            .expect("lap 1 ended");
        println!("run end: {end}");
        assert_eq!(end["end_pair"], true);
        // lap 1 against its own reference: the lap delta is ~0
        assert!(end["final"][0]["delta_s"].as_f64().unwrap().abs() < 0.01, "{end}");
        let corr = s2.of_type("comparison_correction");
        assert!(!corr.is_empty(), "anchors produce corrections");
        // revisions strictly increase per slot within a run
        let mut last_rev = std::collections::HashMap::new();
        for c in &corr {
            let key = (c["slot"].as_u64().unwrap(), c["run"].as_u64().unwrap());
            let rev = c["revision"].as_u64().unwrap();
            let prev = last_rev.insert(key, rev).unwrap_or(0);
            assert!(rev > prev);
            assert!(c["points"].as_array().unwrap().len() <= 1024);
        }
        let d = get(&r, "/api/v1/diagnostics", None).await.json();
        println!("comparison diagnostics: {}", d["comparison"]);
        assert_eq!(d["comparison"]["status"], "active");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seek_rebuilds_with_state_and_snapshot_before_frames() {
    watchdog(120, async {
        let fx = laps_fixture(true);
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        cfg.initial_session = Some(fx.session.clone());
        let r = start(cfg).await;
        let code = r.codes.operator.clone().unwrap();
        let (cookie, csrf) = pair(&r, &code).await;
        let cmd = |b: serde_json::Value| {
            let (c, x) = (cookie.clone(), csrf.clone());
            let r = &r;
            async move { post(r, "/api/v1/replay/commands", &b.to_string(), Some(&c), Some(&x)).await }
        };
        let mut ws = hello(&r, &[2], Some(true)).await;
        let mut seen = Seen::default();
        let (mut cf, mut vers) = (Vec::new(), Vec::new());
        let resp = cmd(serde_json::json!({"id":"p","op":"play","session_id":fx.session})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let resp = cmd(serde_json::json!({"id":"sp","op":"speed","session_id":fx.session,"speed":10.0})).await;
        assert!(resp.status == 200, "{}", resp.body);
        let t_end = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < t_end {
            if let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(200), ws.next()).await {
                record2(m, &mut seen, &mut cf, &mut vers);
            }
        }
        // seek into the middle of lap 3
        let (a, _) = fx.lap_bounds[2];
        let target = a + 50_000_000_000;
        let epoch = r.hub.epoch();
        let n_before = seen.texts.len();
        let cf_before = cf.len();
        let resp = cmd(serde_json::json!({"id":"sk","op":"seek","session_id":fx.session,"epoch":epoch,"position_ns":target as f64})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let t_end = tokio::time::Instant::now() + Duration::from_secs(4);
        // ordered list of (kind, epoch) after the seek
        let mut order: Vec<(String, u32)> = Vec::new();
        while tokio::time::Instant::now() < t_end {
            if let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(200), ws.next()).await {
                let before = (seen.texts.len(), cf.len());
                record2(m, &mut seen, &mut cf, &mut vers);
                if seen.texts.len() > before.0 {
                    let t = seen.texts.last().unwrap();
                    if t["type"].as_str().unwrap_or("").starts_with("comparison") {
                        order.push((t["type"].as_str().unwrap().into(), t["epoch"].as_u64().unwrap_or(0) as u32));
                    }
                }
                if cf.len() > before.1 {
                    order.push(("frame".into(), cf.last().unwrap().epoch));
                }
            }
        }
        let new_epoch = r.hub.epoch();
        assert!(new_epoch > epoch);
        let first_state = order.iter().position(|(k, e)| k == "comparison_state" && *e == new_epoch).expect("state of the new epoch");
        // the rebuild runs on the comparison worker: `preparing` first, then
        // the published state
        let states: Vec<&serde_json::Value> = seen.texts[n_before..]
            .iter()
            .filter(|t| t["type"] == "comparison_state" && t["epoch"] == new_epoch)
            .collect();
        assert_eq!(states.first().unwrap()["status"], "preparing", "{states:?}");
        assert_eq!(states.last().unwrap()["status"], "active", "{states:?}");
        let first_snapshot = order.iter().position(|(k, e)| k == "comparison_snapshot" && *e == new_epoch).expect("snapshot");
        let first_frame = order.iter().position(|(k, e)| k == "frame" && *e == new_epoch).expect("frames of the new epoch");
        assert!(first_state < first_snapshot && first_snapshot < first_frame, "{order:?}");
        assert!(order[first_state..].iter().all(|(_, e)| *e == new_epoch), "no stale epoch after the new state");
        // the snapshot reconstructs the lap so far (prefix replay)
        let snap = seen.texts[n_before..].iter().find(|t| t["type"] == "comparison_snapshot" && t["epoch"] == new_epoch).unwrap();
        let pts = snap["points"].as_array().unwrap();
        assert!(pts.len() > 100, "prefix history {}", pts.len());
        // history up to the publication (prefix + catch-up), all before the
        // first frame of the new epoch
        let first_pos = cf.iter().find(|f| f.epoch == new_epoch).unwrap().position_ns;
        assert!(pts.last().unwrap()[0].as_i64().unwrap() <= first_pos);
        assert!(pts.first().unwrap()[0].as_i64().unwrap() >= a);
        let _ = cf_before;
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn api_v2_roles_payloads_and_limits() {
    watchdog(120, async {
        let fx = laps_fixture(false);
        let mut cfg = lan_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        let viewer = r.codes.viewer.clone().unwrap();
        let operator = r.codes.operator.clone().unwrap();
        // anonymous LAN access refused
        for p in ["/api/v2/capabilities", "/api/v2/references", "/api/v2/comparison", "/api/v2/overrides"] {
            assert_eq!(get(&r, p, None).await.status, 401, "{p}");
        }
        let (vc, vx) = pair(&r, &viewer).await;
        let (oc, ox) = pair(&r, &operator).await;
        // viewer reads
        let a = get(&r, &format!("/api/v2/sessions/{}/analysis", fx.session), Some(&vc)).await;
        assert_eq!(a.status, 200, "{}", a.body);
        assert!(!a.body.contains("laps.ld") && !a.body.contains("/tmp") && !a.body.contains("\\\\"), "no file names or paths");
        assert_eq!(a.json()["analysis"]["layout"]["layout"], "synthetic-circuit");
        let refs = get(&r, "/api/v2/references", Some(&vc)).await;
        assert_eq!(refs.json()["references"][0]["eligible"], true);
        let tr = get(&r, &format!("/api/v2/references/{}/trace?channels=speed,brake", fx.reference), Some(&vc)).await;
        assert_eq!(tr.status, 200, "{}", tr.body);
        assert!(tr.json()["channels"][0]["d_m"].as_array().unwrap().len() <= 8000);
        assert_eq!(get(&r, &format!("/api/v2/references/{}/trace?channels=nope", fx.reference), Some(&vc)).await.status, 400);
        assert_eq!(get(&r, "/api/v2/references/r-..%2F..%2Fx/trace", Some(&vc)).await.status, 400);
        // viewer may not mutate
        let sel = serde_json::json!({"references":[fx.reference]}).to_string();
        let resp = post(&r, "/api/v2/comparison", &sel, Some(&vc), Some(&vx)).await;
        assert_eq!(resp.status, 403, "{}", resp.body);
        let lay = serde_json::json!({"session_id":fx.session,"layout":"x","confirm":true}).to_string();
        assert_eq!(post(&r, "/api/v2/layouts", &lay, Some(&vc), Some(&vx)).await.status, 403);
        // operator without CSRF refused, with CSRF accepted
        assert_eq!(post(&r, "/api/v2/comparison", &sel, Some(&oc), None).await.status, 403);
        let resp = post(&r, "/api/v2/comparison", &sel, Some(&oc), Some(&ox)).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let st = get(&r, "/api/v2/comparison", Some(&vc)).await.json();
        assert_eq!(st["state"]["slots"][0]["reference_id"], fx.reference.as_str());
        // stale epoch on the selection
        let stale = serde_json::json!({"references":[fx.reference],"epoch": r.hub.epoch() + 7}).to_string();
        assert_eq!(post(&r, "/api/v2/comparison", &stale, Some(&oc), Some(&ox)).await.status, 409);
        // layout assignment needs confirm
        let noconf = serde_json::json!({"session_id":fx.session,"layout":"x"}).to_string();
        assert_eq!(post(&r, "/api/v2/layouts", &noconf, Some(&oc), Some(&ox)).await.status, 400);
        // malicious and malformed offline requests
        for body in [
            serde_json::json!({"session_id":"../etc","interval_key":fx.laps[1],"references":[fx.reference]}),
            serde_json::json!({"session_id":fx.session,"interval_key":"1;drop","references":[fx.reference]}),
            serde_json::json!({"session_id":fx.session,"interval_key":fx.laps[1],"references":[]}),
            serde_json::json!({"session_id":fx.session,"interval_key":fx.laps[1],"references":[fx.reference,fx.reference,fx.reference,fx.reference,fx.reference]}),
            serde_json::json!({"session_id":fx.session,"interval_key":fx.laps[1],"references":[fx.reference],"path":"/etc/passwd"}),
        ] {
            let resp = post(&r, "/api/v2/compare", &body.to_string(), Some(&vc), Some(&vx)).await;
            assert_eq!(resp.status, 400, "{body} -> {}", resp.body);
        }
        // viewer offline comparison works; the global rate limit applies
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let ok = serde_json::json!({"session_id":fx.session,"interval_key":fx.laps[1],"references":[fx.reference]}).to_string();
        let resp = post(&r, "/api/v2/compare", &ok, Some(&vc), Some(&vx)).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let j = resp.json();
        assert_eq!(j["payload"]["format"], "simtel-comparison-1");
        assert!(j["traces"][0]["points"].as_array().unwrap().len() <= 8000);
        assert!(resp.body.len() <= 4 << 20);
        // four concurrent requests: the global bucket (2/s) and the single
        // offline worker refuse some with 429, never queue them
        let (a1, a2, a3, a4) = tokio::join!(
            post(&r, "/api/v2/compare", &ok, Some(&vc), Some(&vx)),
            post(&r, "/api/v2/compare", &ok, Some(&vc), Some(&vx)),
            post(&r, "/api/v2/compare", &ok, Some(&vc), Some(&vx)),
            post(&r, "/api/v2/compare", &ok, Some(&vc), Some(&vx)),
        );
        let codes: Vec<u16> = [a1, a2, a3, a4].iter().map(|x| x.status).collect();
        println!("concurrent offline comparisons: {codes:?}");
        assert!(codes.contains(&429), "offline comparisons are limited globally: {codes:?}");
        assert!(codes.iter().all(|c| *c == 200 || *c == 429));
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let ex = post(&r, "/api/v2/export", &ok, Some(&vc), Some(&vx)).await;
        assert_eq!(ex.status, 200, "{}", ex.body);
        assert!(ex.json()["traces_csv"].as_str().unwrap().starts_with("slot,reference,t_s"));
        // operator retires the reference: the shared comparison loses it
        let resp = post(&r, &format!("/api/v2/references/{}/retire", fx.reference), "{}", Some(&oc), Some(&ox)).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let refs = get(&r, "/api/v2/references", Some(&vc)).await.json();
        assert_eq!(refs["references"][0]["status"], "retired");
        let log = get(&r, "/api/v2/overrides", Some(&vc)).await.json();
        let actions: Vec<_> = log["log"].as_array().unwrap().iter().map(|l| l["action"].as_str().unwrap().to_string()).collect();
        assert!(actions.contains(&"selection".to_string()) && actions.contains(&"reference-retired".to_string()), "{actions:?}");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v1_store_serves_in_compatibility_mode() {
    watchdog(60, async {
        // a v1 store (released v0.0.2 fixture): v1 API works, v2 reports
        // the store state, the comparison is unavailable
        let t = TempDir::new("v1");
        let root = t.0.join("store");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../telemetry-storage/tests/fixtures/v1-store-v0.0.2");
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        std::fs::create_dir_all(root.join("tmp")).unwrap();
        std::fs::copy(src.join("catalog.sqlite"), root.join("catalog.sqlite")).unwrap();
        for e in std::fs::read_dir(src.join("sessions")).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), root.join("sessions").join(e.file_name())).unwrap();
        }
        let r = start(local_cfg(&root)).await;
        assert_eq!(get(&r, "/api/v1/sessions", None).await.json()["total"], 1);
        let caps = get(&r, "/api/v2/capabilities", None).await.json();
        assert_eq!(caps["store"]["migrated"], false);
        assert_eq!(get(&r, "/api/v2/references", None).await.status, 409);
        let st = get(&r, "/api/v2/comparison", None).await.json();
        assert_ne!(st["state"]["status"], "active");
        r.stop().await;
    })
    .await;
}

#[test]
fn unit_interpretation_and_all_zero_surface_temperatures() {
    use telemetry_core::sample::RawValues;
    use telemetry_core::session::Attributed;
    use telemetry_server::catalog::{channel_info, enrich, is_acevo};
    let (ld, ldx) = telemetry_motec::synth::generate_dashboard(20, 10);
    let mut s = import_ld(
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
    // one surface temperature channel exported as all zero
    let k = s
        .meta
        .channels
        .iter()
        .position(|c| c.id == "motec.L_SURF_TEMP_LF")
        .unwrap();
    if let RawValues::F32(v) = &mut s.channels[k].raw {
        v.iter_mut().for_each(|x| *x = 0.0);
    }
    let infos = |s: &telemetry_core::session::Session| {
        let mut i: Vec<_> = s.meta.channels.iter().map(channel_info).collect();
        enrich(&mut i, s);
        i
    };
    let plain = infos(&s);
    let g = plain.iter().find(|c| c.id == "motec.G_LAT").unwrap();
    assert!(
        g.unit_interpretation.is_none(),
        "no rule without the simulator assertion"
    );
    let j = serde_json::to_value(g).unwrap();
    assert!(
        j.get("unit_interpretation").is_none(),
        "v1 JSON unchanged when no rule applies"
    );
    assert!(plain[k].quality.iter().any(|q| q == "all_zero_unavailable"));
    let other = plain
        .iter()
        .find(|c| c.id == "motec.C_SURF_TEMP_LF")
        .unwrap();
    assert!(
        !other.quality.iter().any(|q| q == "all_zero_unavailable"),
        "per channel, not global"
    );
    s.meta.identity.simulator = Some(Attributed::new("Assetto Corsa EVO", "user"));
    let ac = infos(&s);
    let g = ac.iter().find(|c| c.id == "motec.G_LAT").unwrap();
    let u = g.unit_interpretation.as_ref().unwrap();
    assert_eq!(
        (u.unit, u.status, u.rule),
        ("g", "inferred", "acevo-motec-g-1")
    );
    assert_eq!(g.source_unit, "m/s2", "the source unit is unchanged");
    assert!(
        is_acevo(Some("AC EVO"))
            && is_acevo(Some("assetto corsa evo"))
            && !is_acevo(Some("Assetto Corsa Competizione"))
    );
    // a simulator not asserted by the user never triggers the rule
    s.meta.identity.simulator = Some(Attributed::new("Assetto Corsa EVO", "ld.header"));
    assert!(infos(&s).iter().all(|c| c.unit_interpretation.is_none()));
}

/// CR-012: authentication and authorization precede every state-dependent
/// check. Unauthorized requests get the same answer whatever the epoch,
/// the references or the resource ids they carry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthorized_requests_reveal_no_state() {
    watchdog(120, async {
        let fx = laps_fixture(false);
        let mut cfg = lan_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        let (vc, vx) = pair(&r, r.codes.viewer.as_deref().unwrap()).await;
        let (oc, _ox) = pair(&r, r.codes.operator.as_deref().unwrap()).await;
        let cur = r.hub.epoch();
        let bodies = [
            serde_json::json!({"references":[fx.reference],"epoch":cur}),
            serde_json::json!({"references":[fx.reference],"epoch":cur + 7}),
            serde_json::json!({"references":[fx.reference],"epoch":"x"}),
            serde_json::json!({"references":["r-0000000000000000"]}),
            serde_json::json!({"references":["not-a-reference"],"epoch":cur}),
            serde_json::json!({"unexpected":true}),
        ];
        // (cookie, csrf) of: anonymous, viewer with CSRF, operator without CSRF
        let callers: [(Option<&str>, Option<&str>); 3] =
            [(None, None), (Some(&vc), Some(&vx)), (Some(&oc), None)];
        for (cookie, csrf) in callers {
            let answers: Vec<(u16, String)> = {
                let mut v = Vec::new();
                for b in &bodies {
                    let resp = post(&r, "/api/v2/comparison", &b.to_string(), cookie, csrf).await;
                    v.push((resp.status, resp.body));
                }
                v
            };
            assert!(
                answers.iter().all(|a| a == &answers[0]),
                "caller {:?}: answers differ: {answers:?}",
                cookie.map(|_| "session")
            );
            assert!(matches!(answers[0].0, 401 | 403), "{answers:?}");
            assert!(!answers[0].1.contains("stale_epoch"));
            // the other mutating routes: existing and unknown ids alike
            for path in [
                format!("/api/v2/references/{}/retire", fx.reference),
                "/api/v2/references/r-0000000000000000/retire".to_string(),
                "/api/v2/references/r-..%2Fx/retire".to_string(),
            ] {
                let resp = post(&r, &path, "{}", cookie, csrf).await;
                assert_eq!((resp.status, &resp.body), (answers[0].0, &answers[0].1), "{path}");
            }
            for (path, body) in [
                ("/api/v2/layouts", serde_json::json!({"session_id":fx.session,"layout":"x","confirm":true})),
                ("/api/v2/layouts", serde_json::json!({"session_id":"s-0000000000000000","layout":"x","confirm":true})),
                ("/api/v2/references", serde_json::json!({"session_id":fx.session,"interval_key":fx.laps[1]})),
                ("/api/v2/references", serde_json::json!({"session_id":"bogus","interval_key":"1"})),
            ] {
                let resp = post(&r, path, &body.to_string(), cookie, csrf).await;
                assert_eq!((resp.status, &resp.body), (answers[0].0, &answers[0].1), "{path} {body}");
            }
        }
        // the state did not change
        let st = get(&r, "/api/v2/comparison", Some(&vc)).await.json();
        assert_eq!(st["state"]["status"], "inactive", "{st}");
        assert_eq!(r.hub.epoch(), cur);
        r.stop().await;
    })
    .await;
}
