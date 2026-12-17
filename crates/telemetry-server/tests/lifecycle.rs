//! CR-013 (ADR-0007 amendment 1): comparison preparation and rebuild
//! lifecycle under concurrency. A comparison prepared or rebuilt for an
//! obsolete request, session load, generation or epoch never becomes
//! visible; rebuild work is bounded (one at a time, latest wins) and
//! cancellable; shutdown during a rebuild is bounded. Synthetic data only.

mod common;

use common::*;
use std::time::{Duration, Instant};
use telemetry_analysis::intervals::IntervalClass;
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_reference::Library;
use telemetry_reference::index::index_session;
use telemetry_reference::intervals::classify_sessions;
use telemetry_reference::refs::create_full;
use telemetry_server::comparison::prepare;
use telemetry_storage::{ImportEvidence, Store, StoreOptions};

struct Fx {
    _dir: TempDir,
    store: std::path::PathBuf,
    /// The four-lap session (references are made from it) and a second one.
    a: String,
    b: String,
    refs: Vec<String>,
    a_len_ns: i64,
}

fn import(st: &mut Store, s: &telemetry_reference::synthld::SynthSession, name: &str) -> String {
    let sess = import_ld(
        InputFile {
            file_name: name,
            bytes: &s.ld,
        },
        Some(InputFile {
            file_name: "x.ldx",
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
    sess.meta.id.as_str().to_string()
}

fn fixture() -> Fx {
    let dir = TempDir::new("life");
    let store = dir.0.join("store");
    let (mut st, _) = Store::open(
        &store,
        StoreOptions {
            min_free_bytes: 0,
            ..StoreOptions::default()
        },
    )
    .unwrap();
    let sa = telemetry_reference::synthld::default_session();
    let a_len_ns = (sa.markers_ns.last().copied().unwrap_or(0)) + 5_000_000_000;
    let a = import(&mut st, &sa, "a.ld");
    let b = import(
        &mut st,
        &telemetry_reference::synthld::alt_session(),
        "b.ld",
    );
    let mut lib = Library::new(st);
    index_session(&mut lib, &a).unwrap();
    index_session(&mut lib, &b).unwrap();
    let si = classify_sessions(&mut lib, &[]).unwrap();
    let sa_iv = si.iter().find(|s| s.session == a).unwrap();
    let mut refs = Vec::new();
    for (k, iv) in sa_iv
        .intervals
        .iter()
        .filter(|i| i.class == IntervalClass::Consistent)
        .take(2)
        .enumerate()
    {
        refs.push(
            create_full(&mut lib, &a, &iv.key, &format!("r{k}"), "test")
                .unwrap()
                .id,
        );
    }
    assert_eq!(refs.len(), 2, "two consistent laps");
    Fx {
        _dir: dir,
        store,
        a,
        b,
        refs,
        a_len_ns,
    }
}

fn select_in_store(store: &std::path::Path, refs: &[String]) {
    let (mut st, _) = Store::open(
        store,
        StoreOptions {
            min_free_bytes: 0,
            lock_timeout: Duration::from_secs(5),
            ..StoreOptions::default()
        },
    )
    .unwrap();
    st.set_selection(refs, "test").unwrap();
}

struct Op {
    cookie: String,
    csrf: String,
}

async fn operator(r: &Running) -> Op {
    let (cookie, csrf) = pair(r, r.codes.operator.as_deref().unwrap()).await;
    Op { cookie, csrf }
}

async fn cmd(r: &Running, op: &Op, b: serde_json::Value) -> Resp {
    post(
        r,
        "/api/v1/replay/commands",
        &b.to_string(),
        Some(&op.cookie),
        Some(&op.csrf),
    )
    .await
}

/// Seek with the newest epoch. A seek moves the epoch when the replay
/// engine reports it, so a quick second seek may carry a stale epoch; the
/// rejection names the current one (the client-side protocol rule).
async fn seek(r: &Running, op: &Op, session: &str, pos: i64) {
    let mut e = r.hub.epoch();
    for attempt in 0..10 {
        let resp = cmd(
            r,
            op,
            serde_json::json!({"id": format!("s{pos}-{attempt}"), "op":"seek","session_id":session,"epoch":e,"position_ns":pos as f64}),
        )
        .await;
        let j = resp.json();
        if resp.status == 200 && j["result"] != "rejected" {
            return;
        }
        assert_eq!(resp.status, 409, "{}", resp.body);
        assert_eq!(j["reason"], "stale_epoch", "{j}");
        e = j["state"]["epoch"].as_u64().unwrap() as u32;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("seek not accepted");
}

fn cmp_state(r: &Running) -> serde_json::Value {
    r.hub.comparison_state()
}

fn slot_ids(st: &serde_json::Value) -> Vec<String> {
    st["slots"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| s["reference_id"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

async fn settled(r: &Running) {
    assert!(
        eventually(Duration::from_secs(20), || !r.hub.cmpw.busy()
            && cmp_state(r)["status"] != "preparing")
        .await,
        "comparison settles"
    );
}

async fn start_with(fx: &Fx, session: &str) -> (Running, Op) {
    let mut cfg = local_cfg(&fx.store);
    cfg.browser_control = true;
    cfg.initial_session = Some(session.to_string());
    let r = start(cfg).await;
    let op = operator(&r).await;
    settled(&r).await;
    (r, op)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_preparations_completing_in_reverse_order() {
    watchdog(120, async {
        let fx = fixture();
        let (r, _op) = start_with(&fx, &fx.a).await;
        // request 1 for selection A, request 2 for selection B (same session)
        select_in_store(&fx.store, &fx.refs[..1]);
        let (req1, load1, s1) = r.hub.begin_reload();
        let p1 = prepare(&fx.store, s1.as_deref());
        select_in_store(&fx.store, &fx.refs[1..2]);
        let (req2, load2, s2) = r.hub.begin_reload();
        let p2 = prepare(&fx.store, s2.as_deref());
        assert_eq!(load1, load2);
        // the newer one completes first, the older one afterwards
        assert!(r.hub.install_comparison(p2, req2, load2));
        assert!(
            !r.hub.install_comparison(p1, req1, load1),
            "older request dropped"
        );
        settled(&r).await;
        assert_eq!(slot_ids(&cmp_state(&r)), vec![fx.refs[1].clone()]);
        // and in the opposite order: the older one is dropped as well
        select_in_store(&fx.store, &fx.refs[..1]);
        let (req3, l3, s3) = r.hub.begin_reload();
        let p3 = prepare(&fx.store, s3.as_deref());
        let (req4, l4, s4) = r.hub.begin_reload();
        let p4 = prepare(&fx.store, s4.as_deref());
        assert!(
            !r.hub.install_comparison(p3, req3, l3),
            "superseded before install"
        );
        assert!(r.hub.install_comparison(p4, req4, l4));
        settled(&r).await;
        assert_eq!(slot_ids(&cmp_state(&r)), vec![fx.refs[0].clone()]);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_selection_requests_end_at_the_stored_selection() {
    watchdog(120, async {
        let fx = fixture();
        let (r, op) = start_with(&fx, &fx.a).await;
        for round in 0..4 {
            let (x, y) = if round % 2 == 0 { (0, 1) } else { (1, 0) };
            let bx = serde_json::json!({"references":[fx.refs[x]]}).to_string();
            let by = serde_json::json!({"references":[fx.refs[y]]}).to_string();
            let (ra, rb) = tokio::join!(
                post(
                    &r,
                    "/api/v2/comparison",
                    &bx,
                    Some(&op.cookie),
                    Some(&op.csrf)
                ),
                post(
                    &r,
                    "/api/v2/comparison",
                    &by,
                    Some(&op.cookie),
                    Some(&op.csrf)
                ),
            );
            // one writer at a time: a concurrent write is refused as busy,
            // never queued (bounded work); at least one is applied
            for x in [&ra, &rb] {
                assert!(x.status == 200 || x.body.contains("\"busy\""), "{}", x.body);
            }
            assert!(ra.status == 200 || rb.status == 200);
            settled(&r).await;
            let stored = {
                let st = Store::open_read_only(&fx.store, StoreOptions::default()).unwrap();
                st.selection()
                    .unwrap()
                    .into_iter()
                    .map(|x| x.reference_id)
                    .collect::<Vec<_>>()
            };
            assert_eq!(slot_ids(&cmp_state(&r)), stored, "round {round}");
        }
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seek_during_preparation_and_overlapping_seeks() {
    watchdog(120, async {
        let fx = fixture();
        select_in_store(&fx.store, &fx.refs);
        let (r, op) = start_with(&fx, &fx.a).await;
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"p","op":"play","session_id":fx.a}),
        )
        .await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        settled(&r).await;
        let w0 = r.hub.cmpw.stats();
        // hold the worker: a selection change and five seeks queue up; only
        // the newest job may run and be published
        r.hub.cmpw.hold(true);
        r.hub.reload_comparison().await;
        for k in 1..=5i64 {
            seek(&r, &op, &fx.a, k * 40_000_000_000).await;
        }
        // the source applies queued seeks asynchronously after the commands
        // return (one epoch per applied seek): wait until the last seek
        // (200 s; the earlier ones end below it) has been applied, then the
        // held comparison must be `preparing` for exactly that epoch. A
        // stable epoch alone is not enough: seeks still in the source queue
        // can follow a pause longer than the poll interval.
        let last = 5 * 40_000_000_000i64;
        assert!(
            eventually(Duration::from_secs(10), || {
                let s = r.hub.state_value();
                s["position_ns"].as_i64().is_some_and(|p| p >= last)
                    && s["lifecycle"] != "seeking"
                    && cmp_state(&r)["epoch"] == r.hub.epoch()
            })
            .await,
            "last seek applied: {}",
            r.hub.state_value()
        );
        let latest_epoch = r.hub.epoch();
        assert_eq!(cmp_state(&r)["status"], "preparing");
        assert_eq!(cmp_state(&r)["epoch"], latest_epoch);
        r.hub.cmpw.hold(false);
        settled(&r).await;
        let st = cmp_state(&r);
        assert_eq!(st["status"], "active");
        assert_eq!(
            st["epoch"], latest_epoch,
            "only the newest epoch is published"
        );
        assert_eq!(
            r.hub.epoch(),
            latest_epoch,
            "no epoch change after the seeks"
        );
        let w = r.hub.cmpw.stats();
        println!("worker stats: {w:?}");
        assert!(
            w.superseded - w0.superseded >= 5,
            "queued jobs replaced: {w:?}"
        );
        assert_eq!(
            w.published - w0.published,
            1,
            "exactly one publication: {w:?}"
        );
        assert_eq!(w.concurrent_max, 1);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switch_away_and_back_during_preparation() {
    watchdog(120, async {
        let fx = fixture();
        select_in_store(&fx.store, &fx.refs[..1]);
        let (r, op) = start_with(&fx, &fx.a).await;
        let (req, load, s) = r.hub.begin_reload();
        let p = prepare(&fx.store, s.as_deref());
        for sid in [&fx.b, &fx.a] {
            let resp = cmd(
                &r,
                &op,
                serde_json::json!({"id": format!("sel{sid}"), "op":"select","session_id":sid}),
            )
            .await;
            assert_eq!(resp.status, 200, "{}", resp.body);
        }
        settled(&r).await;
        let gen_before = cmp_state(&r)["generation"].clone();
        // prepared for the earlier load of the same session id: dropped
        assert!(!r.hub.install_comparison(p, req, load));
        assert_eq!(cmp_state(&r)["generation"], gen_before);
        assert_eq!(cmp_state(&r)["session_id"], fx.a.as_str());
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_during_preparation() {
    watchdog(120, async {
        let fx = fixture();
        select_in_store(&fx.store, &fx.refs);
        let (r, op) = start_with(&fx, &fx.a).await;
        let (req, load, s) = r.hub.begin_reload();
        let p = prepare(&fx.store, s.as_deref());
        assert_eq!(p.status, "active");
        // the reference is retired while the old preparation is in flight
        let resp = post(
            &r,
            &format!("/api/v2/references/{}/retire", fx.refs[0]),
            "{}",
            Some(&op.cookie),
            Some(&op.csrf),
        )
        .await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert!(
            !r.hub.install_comparison(p, req, load),
            "stale identity not installed"
        );
        settled(&r).await;
        let st = cmp_state(&r);
        // the retired reference is no longer active in the comparison
        for slot in st["slots"].as_array().unwrap() {
            assert!(
                slot["reference_id"] != fx.refs[0].as_str() || slot["status"] != "active",
                "{st}"
            );
        }
        assert_eq!(slot_ids(&st), vec![fx.refs[1].clone()], "{st}");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_discontinuity_during_rebuild() {
    watchdog(120, async {
        let fx = fixture();
        select_in_store(&fx.store, &fx.refs);
        let (r, op) = start_with(&fx, &fx.a).await;
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"p","op":"play","session_id":fx.a}),
        )
        .await;
        assert_eq!(resp.status, 200);
        settled(&r).await;
        r.hub.cmpw.hold(true);
        seek(&r, &op, &fx.a, 150_000_000_000).await;
        // stop and restart: a new source generation and epoch
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"st","op":"stop","session_id":fx.a}),
        )
        .await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"p2","op":"play","session_id":fx.a}),
        )
        .await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let e = r.hub.epoch();
        r.hub.cmpw.hold(false);
        settled(&r).await;
        assert_eq!(cmp_state(&r)["epoch"], e);
        assert_eq!(cmp_state(&r)["status"], "active");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_during_a_long_prefix_rebuild_is_bounded() {
    watchdog(120, async {
        let fx = fixture();
        select_in_store(&fx.store, &fx.refs);
        let (r, op) = start_with(&fx, &fx.a).await;
        r.hub.cmpw.hold(true);
        // near the end of the session: the longest prefix
        seek(&r, &op, &fx.a, fx.a_len_ns - 10_000_000_000).await;
        r.hub.cmpw.hold(false);
        // stop while the rebuild runs (or just finished)
        let t = Instant::now();
        let rep = r.stop().await;
        let took = t.elapsed();
        println!("shutdown during rebuild: {took:?}, {rep:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rebuild_does_not_hold_the_hub_lock_and_delivery_continues() {
    watchdog(120, async {
        let fx = fixture();
        select_in_store(&fx.store, &fx.refs);
        let (r, op) = start_with(&fx, &fx.a).await;
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"p","op":"play","session_id":fx.a}),
        )
        .await;
        assert_eq!(resp.status, 200);
        // a telemetry client measures the longest gap between frames while
        // long rebuilds are held on the worker: the hub keeps delivering
        let mut ws = ws_hello(&r, None, 60, Some(vec!["motec.SPEED"])).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_millis(500), &mut seen).await;
        r.hub.cmpw.hold(true);
        seek(&r, &op, &fx.a, fx.a_len_ns - 20_000_000_000).await;
        let n0 = seen.frames.len();
        read_for(&mut ws, Duration::from_secs(2), &mut seen).await;
        assert!(
            seen.frames.len() - n0 > 60,
            "frames keep flowing while the rebuild waits"
        );
        // the state of the comparison while held is `preparing`
        assert_eq!(cmp_state(&r)["status"], "preparing");
        r.hub.cmpw.hold(false);
        settled(&r).await;
        let w = r.hub.cmpw.stats();
        let d = r.hub.diagnostics();
        println!(
            "rebuild_us_max {} publish_lock_us_max {} cancel_us_max {} catchup_us_max {}",
            w.rebuild_us_max,
            w.publish_lock_us_max,
            w.cancel_us_max,
            d["comparison"]["stats"]["catchup_us_max"]
        );
        assert_eq!(w.concurrent_max, 1);
        r.stop().await;
    })
    .await;
}
