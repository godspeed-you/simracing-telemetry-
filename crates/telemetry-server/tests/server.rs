//! SPEC-002 server integration tests (S01, S02, S04, S05, S06 CI part, S09).
//! Synthetic fixtures only; every test runs under a watchdog.

mod common;

use common::*;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use telemetry_server::protocol::{K_PER_FRAME, V_VALID};
use tokio_tungstenite::tungstenite::Message;

// ------------------------------------------------------------ S05 security

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_and_origin_are_enforced() {
    watchdog(60, async {
        let fx = fixture(20);
        let r = start(local_cfg(&fx.store)).await;
        // Correct host works.
        assert_eq!(get(&r, "/api/v1/health", None).await.status, 200);
        // DNS rebinding: foreign or missing Host.
        for host in ["evil.example", "evil.example:1", "127.0.0.1", "localhost:1"] {
            let resp = http(r.addr, "GET", "/api/v1/sessions", &[("Host", host)], None).await;
            assert_eq!(resp.status, 403, "{host}");
            assert_eq!(resp.json()["error"]["code"], "forbidden_host");
        }
        let resp = http(r.addr, "GET", "/api/v1/health", &[], None).await;
        assert!(resp.status == 400 || resp.status == 403, "{}", resp.status);
        // Foreign Origin on GET.
        let resp = http(
            r.addr,
            "GET",
            "/api/v1/sessions",
            &[("Host", &r.host), ("Origin", "http://evil.example")],
            None,
        )
        .await;
        assert_eq!(resp.status, 403);
        // POST without Origin, with null and foreign Origin.
        for origin in [
            None,
            Some("null"),
            Some("http://evil.example"),
            Some("https://127.0.0.1"),
        ] {
            let mut h = vec![
                ("Host", r.host.as_str()),
                ("Content-Type", "application/json"),
            ];
            if let Some(o) = origin {
                h.push(("Origin", o));
            }
            let resp = http(
                r.addr,
                "POST",
                "/api/v1/auth/pair",
                &h,
                Some("{\"code\":\"x\"}"),
            )
            .await;
            assert_eq!(resp.status, 403, "{origin:?}");
        }
        // WebSocket without or with foreign Origin.
        assert!(ws_connect(&r, None, None).await.is_err());
        assert!(
            ws_connect(&r, Some("http://evil.example"), None)
                .await
                .is_err()
        );
        // No CORS headers ever.
        let resp = http(
            r.addr,
            "GET",
            "/api/v1/health",
            &[("Host", &r.host), ("Origin", &r.origin)],
            None,
        )
        .await;
        assert!(resp.header("access-control-allow-origin").is_none());
        assert!(
            resp.header("content-security-policy")
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
        assert_eq!(resp.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(resp.header("referrer-policy"), Some("no-referrer"));
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_mode_is_read_only_by_default() {
    watchdog(60, async {
        let fx = fixture(20);
        let r = start(local_cfg(&fx.store)).await;
        assert!(r.codes.viewer.is_none() && r.codes.operator.is_none());
        // Anonymous local viewing.
        let resp = get(&r, "/api/v1/sessions", None).await;
        assert_eq!(resp.status, 200);
        assert_eq!(resp.json()["total"], 1);
        // Commands are disabled.
        let cmd = serde_json::json!({"id":"c1","op":"select","session_id":fx.session}).to_string();
        let resp = post(&r, "/api/v1/replay/commands", &cmd, None, None).await;
        assert_eq!(resp.status, 403);
        assert_eq!(resp.json()["error"]["code"], "control_disabled");
        // No pairing code exists, so pairing cannot succeed.
        let resp = post(&r, "/api/v1/auth/pair", "{\"code\":\"AAAA\"}", None, None).await;
        assert_eq!(resp.status, 401);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lan_mode_requires_pairing_roles_and_csrf() {
    watchdog(60, async {
        let fx = fixture(20);
        let mut cfg = lan_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        let viewer = r.codes.viewer.clone().unwrap();
        let operator = r.codes.operator.clone().unwrap();
        // No anonymous catalog, stream or capabilities on LAN.
        for p in [
            "/api/v1/sessions",
            "/api/v1/capabilities",
            "/api/v1/replay/state",
            "/api/v1/diagnostics",
        ] {
            assert_eq!(get(&r, p, None).await.status, 401, "{p}");
        }
        assert!(ws_connect(&r, Some(&r.origin), None).await.is_err());
        // Health stays minimal.
        let h = get(&r, "/api/v1/health", None).await;
        assert_eq!(h.status, 200);
        assert_eq!(h.json(), serde_json::json!({"status":"ok"}));
        // Bad code.
        let resp = post(&r, "/api/v1/auth/pair", "{\"code\":\"WRONG\"}", None, None).await;
        assert_eq!(resp.status, 401);
        // Viewer session.
        let (vcookie, vcsrf) = pair(&r, &viewer).await;
        let set = post(
            &r,
            "/api/v1/auth/pair",
            &serde_json::json!({"code": viewer}).to_string(),
            None,
            None,
        )
        .await;
        let sc = set.header("set-cookie").unwrap().to_string();
        assert!(
            sc.contains("HttpOnly") && sc.contains("SameSite=Strict") && sc.contains("Path=/"),
            "{sc}"
        );
        assert!(!sc.contains("Domain"), "host-only cookie: {sc}");
        assert_eq!(
            get(&r, "/api/v1/sessions", Some(&vcookie)).await.status,
            200
        );
        // Viewer cannot control, even with CSRF and an extra role field.
        let cmd = serde_json::json!({"id":"c1","op":"select","session_id":fx.session}).to_string();
        let resp = post(
            &r,
            "/api/v1/replay/commands",
            &cmd,
            Some(&vcookie),
            Some(&vcsrf),
        )
        .await;
        assert_eq!(resp.status, 403);
        assert_eq!(resp.json()["error"]["code"], "role");
        let resp = post(
            &r,
            "/api/v1/replay/commands",
            &serde_json::json!({"id":"c1","op":"select","session_id":fx.session,"role":"operator"})
                .to_string(),
            Some(&vcookie),
            Some(&vcsrf),
        )
        .await;
        assert_eq!(resp.status, 403);
        // Operator: CSRF required.
        let (ocookie, ocsrf) = pair(&r, &operator).await;
        let resp = post(&r, "/api/v1/replay/commands", &cmd, Some(&ocookie), None).await;
        assert_eq!(resp.status, 403);
        assert_eq!(resp.json()["error"]["code"], "csrf");
        let resp = post(
            &r,
            "/api/v1/replay/commands",
            &cmd,
            Some(&ocookie),
            Some(&vcsrf),
        )
        .await;
        assert_eq!(resp.status, 403, "another session's CSRF token");
        let resp = post(
            &r,
            "/api/v1/replay/commands",
            &cmd,
            Some(&ocookie),
            Some(&ocsrf),
        )
        .await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(resp.json()["result"], "applied");
        // Wrong content type / oversize / malformed.
        let resp = http(
            r.addr,
            "POST",
            "/api/v1/replay/commands",
            &[
                ("Host", &r.host),
                ("Origin", &r.origin),
                ("Content-Type", "text/plain"),
                ("Cookie", &ocookie),
                ("X-Simtel-CSRF", &ocsrf),
            ],
            Some(&cmd),
        )
        .await;
        assert_eq!(resp.status, 415);
        let big = format!("{{\"id\":\"{}\"}}", "a".repeat(70_000));
        let resp = post(
            &r,
            "/api/v1/replay/commands",
            &big,
            Some(&ocookie),
            Some(&ocsrf),
        )
        .await;
        assert_eq!(resp.status, 413);
        let resp = post(
            &r,
            "/api/v1/replay/commands",
            "{not json",
            Some(&ocookie),
            Some(&ocsrf),
        )
        .await;
        assert_eq!(resp.status, 400);
        assert_eq!(resp.json()["error"]["code"], "malformed");
        // Viewer WebSocket is closed on logout.
        let mut ws = ws_hello(&r, Some(&vcookie), 60, None).await;
        let mut seen = Seen::default();
        read_until(&mut ws, Duration::from_secs(10), &mut seen, |s| {
            !s.of_type("welcome").is_empty()
        })
        .await;
        assert_eq!(seen.of_type("welcome")[0]["role"], "viewer");
        let resp = post(
            &r,
            "/api/v1/auth/logout",
            "{}",
            Some(&vcookie),
            Some(&vcsrf),
        )
        .await;
        assert_eq!(resp.status, 200);
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        assert_eq!(seen.close, Some(4401));
        assert_eq!(
            get(&r, "/api/v1/sessions", Some(&vcookie)).await.status,
            401
        );
        // Revoke-all invalidates the other viewer sessions.
        let (v2, _) = pair(&r, &viewer).await;
        let resp = post(
            &r,
            "/api/v1/auth/revoke-all",
            "{}",
            Some(&ocookie),
            Some(&ocsrf),
        )
        .await;
        assert_eq!(resp.status, 200);
        assert_eq!(get(&r, "/api/v1/sessions", Some(&v2)).await.status, 401);
        assert_eq!(
            get(&r, "/api/v1/sessions", Some(&ocookie)).await.status,
            200
        );
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_is_rate_limited() {
    watchdog(60, async {
        let fx = fixture(20);
        let r = start(lan_cfg(&fx.store)).await;
        let mut last = 0;
        for _ in 0..12 {
            last = post(&r, "/api/v1/auth/pair", "{\"code\":\"WRONG\"}", None, None)
                .await
                .status;
        }
        assert_eq!(last, 429);
        // Even the right code is refused while locked.
        let ok = post(
            &r,
            "/api/v1/auth/pair",
            &serde_json::json!({"code": r.codes.viewer.clone().unwrap()}).to_string(),
            None,
            None,
        )
        .await;
        assert_eq!(ok.status, 429);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn errors_do_not_leak_paths_and_api_404_is_json() {
    watchdog(60, async {
        let fx = fixture(20);
        let r = start(local_cfg(&fx.store)).await;
        let store = fx.store.display().to_string();
        for p in [
            "/api/v1/sessions/../../etc/passwd",
            "/api/v1/sessions/s-0000000000000000",
            "/api/v1/sessions/%2e%2e",
            "/api/v1/nope",
            "/api/v1/sessions?limit=0",
            "/api/v1/sessions?limit=abc",
        ] {
            let resp = get(&r, p, None).await;
            assert!(resp.status >= 400, "{p}");
            assert!(!resp.body.contains(&store), "{p}");
            assert!(
                resp.json()["error"]["code"].is_string(),
                "{p}: {}",
                resp.body
            );
        }
        let resp = get(&r, "/etc/passwd", None).await;
        assert_eq!(resp.status, 404);
        let resp = get(&r, "/", None).await;
        assert_eq!(resp.status, 200);
        assert!(
            resp.header("content-type")
                .unwrap()
                .starts_with("text/html")
        );
        // Catalog items never carry file names.
        let resp = get(&r, "/api/v1/sessions", None).await;
        assert!(!resp.body.contains("dash.ld"), "{}", resp.body);
        let resp = get(&r, &format!("/api/v1/sessions/{}", fx.session), None).await;
        assert!(!resp.body.contains("dash.ld"));
        assert!(!resp.body.contains(&store));
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tls_serves_https_with_secure_cookie() {
    watchdog(60, async {
        let fx = fixture(20);
        let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
        let cert = fx.dir.0.join("cert.pem");
        let key = fx.dir.0.join("key.pem");
        std::fs::write(&cert, ck.cert.pem()).unwrap();
        std::fs::write(&key, ck.signing_key.serialize_pem()).unwrap();
        let mut cfg = lan_cfg(&fx.store);
        cfg.tls = Some(telemetry_server::TlsFiles { cert, key });
        let r = start(cfg).await;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ck.cert.der().clone()).unwrap();
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let cc = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let conn = tokio_rustls::TlsConnector::from(std::sync::Arc::new(cc));
        let body = serde_json::json!({"code": r.codes.viewer.clone().unwrap()}).to_string();
        let req = format!(
            "POST /api/v1/auth/pair HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            r.host,
            r.origin,
            body.len()
        );
        let tcp = tokio::net::TcpStream::connect(r.addr).await.unwrap();
        let name = rustls_pki_types::ServerName::try_from("127.0.0.1").unwrap();
        let mut tls = conn.connect(name, tcp).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tls.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        let _ = tls.read_to_end(&mut out).await;
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("HTTP/1.1 200"), "{text}");
        assert!(text.contains("__Host-simtel_session_"), "{text}");
        assert!(text.contains("; Secure"), "{text}");
        // Plain HTTP on the TLS port does not get an answer.
        let resp = tokio::time::timeout(
            Duration::from_secs(12),
            http(r.addr, "GET", "/api/v1/health", &[("Host", &r.host)], None),
        )
        .await;
        assert!(resp.map(|x| x.status != 200).unwrap_or(true));
        r.stop().await;
    })
    .await;
}

// ------------------------------------------------------ S01/S02 streaming

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stream_handshake_and_native_samples_unchanged() {
    watchdog(60, async {
        let fx = fixture(30);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let mut ws = ws_hello(
            &r,
            None,
            60,
            Some(vec![
                "motec.SPEED",
                "motec.GEAR",
                "motec.SUS_TRAVEL_LF",
                "motec.NOPE",
            ]),
        )
        .await;
        let mut seen = Seen::default();
        // Wait for 180 frames (~3 s at 60 Hz) rather than for a fixed
        // window, so a slow host delays the test instead of failing it.
        let got = read_until(&mut ws, Duration::from_secs(20), &mut seen, |s| {
            s.frames.len() >= 180
        })
        .await;
        assert!(got, "{} frames before the bound", seen.frames.len());
        // Order: welcome, state, schema, snapshot before any frame.
        let types: Vec<&str> = seen
            .texts
            .iter()
            .take(4)
            .map(|v| v["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["welcome", "state", "schema", "snapshot"]);
        let schema = seen.of_type("schema")[0];
        assert_eq!(schema["unavailable"], serde_json::json!(["motec.NOPE"]));
        assert_eq!(schema["subscribed"].as_array().unwrap().len(), 3);
        assert_eq!(seen.of_type("state")[0]["mode"], "replay");
        assert_eq!(seen.of_type("state")[0]["synthetic"], true);
        // Ascending sequence.
        for w in seen.frames.windows(2) {
            assert!(w[1].frame.seq > w[0].frame.seq);
        }
        // Every received sample is an actual stored sample (t, value) of
        // its channel: nothing resampled, interpolated or invented.
        let mut by_ch: HashMap<u32, usize> = HashMap::new();
        for f in &seen.frames {
            for b in &f.frame.blocks {
                let ch = &fx.data.channels[b.channel as usize];
                for s in &b.samples {
                    if s.validity != V_VALID {
                        continue;
                    }
                    let i = ch.timestamps.first_at_or_after(s.t_ns, ch.len());
                    assert_eq!(
                        ch.timestamps.at(i),
                        Some(s.t_ns),
                        "timestamp of ch {}",
                        b.channel
                    );
                    assert_eq!(ch.value(i).unwrap().0, s.value, "value of ch {}", b.channel);
                    *by_ch.entry(b.channel).or_default() += 1;
                }
            }
        }
        assert_eq!(by_ch.len(), 3, "{by_ch:?}");
        // Decimation happens only when a block stands for more than K
        // samples, is always flagged, and never sends more than K points.
        let mut decimated = 0usize;
        for f in &seen.frames {
            for b in &f.frame.blocks {
                assert!(b.samples.len() <= K_PER_FRAME);
                assert_eq!(b.decimated, b.represented as usize > b.samples.len());
                if b.decimated {
                    decimated += 1;
                    assert!(b.represented as usize > K_PER_FRAME, "{}", b.represented);
                }
            }
        }
        // Exact accounting (CR-004): over every run of consecutive frames,
        // the blocks of a channel represent exactly the stored samples of
        // its time span; nothing lost, duplicated or invented (a 20 Hz
        // channel is not shown as 60 Hz, a 200 Hz one is not thinned).
        // This holds however late a tick is, unlike a sample-rate window.
        for ch in by_ch.keys().copied() {
            let stored = &fx.data.channels[ch as usize];
            let mut accounted = 0usize;
            for run in seen.frames.chunk_by(|a, b| b.frame.seq == a.frame.seq + 1) {
                let blocks: Vec<_> = run
                    .iter()
                    .filter_map(|f| f.frame.blocks.iter().find(|b| b.channel == ch))
                    .collect();
                let Some(a) = blocks.iter().position(|b| !b.decimated) else {
                    continue;
                };
                let z = blocks.iter().rposition(|b| !b.decimated).unwrap();
                if a == z {
                    continue;
                }
                let t0 = blocks[a].samples[0].t_ns;
                let t1 = blocks[z].samples.last().unwrap().t_ns;
                let i0 = stored.timestamps.first_at_or_after(t0, stored.len());
                let i1 = stored.timestamps.first_at_or_after(t1, stored.len());
                let represented: u32 = blocks[a..=z].iter().map(|b| b.represented).sum();
                assert_eq!(
                    represented as usize,
                    i1 - i0 + 1,
                    "channel {ch}: frames {}..{}",
                    run[0].frame.seq,
                    run[run.len() - 1].frame.seq
                );
                accounted += represented as usize;
            }
            assert!(accounted > 0, "channel {ch} never accounted");
        }
        // How often a late tick made a 1x block exceed K is a host property
        // (measured by the benchmarks), reported here, not asserted.
        eprintln!("decimated blocks at 1x: {decimated}");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn protocol_violations_close_the_socket() {
    watchdog(60, async {
        let fx = fixture(20);
        let r = start(local_cfg(&fx.store)).await;
        // Unsupported protocol: actionable error + 4406.
        let mut ws = ws_connect(&r, Some(&r.origin), None).await.unwrap();
        ws.send(Message::Text(
            "{\"type\":\"hello\",\"protocols\":[99]}".into(),
        ))
        .await
        .unwrap();
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        assert_eq!(seen.of_type("error")[0]["code"], "unsupported_protocol");
        assert_eq!(seen.close, Some(4406));
        // Garbage hello.
        let mut ws = ws_connect(&r, Some(&r.origin), None).await.unwrap();
        ws.send(Message::Text("not json".into())).await.unwrap();
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        assert_eq!(seen.close, Some(4400));
        // Binary from the client after hello.
        let mut ws = ws_hello(&r, None, 60, None).await;
        ws.send(Message::Binary(vec![1, 2, 3].into()))
            .await
            .unwrap();
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        assert_eq!(seen.close, Some(4400));
        // Bad rate.
        let mut ws = ws_hello(&r, None, 45, None).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        assert_eq!(seen.close, Some(4400));
        // Oversized message is rejected by the transport limit.
        let mut ws = ws_hello(&r, None, 60, None).await;
        let big = format!(
            "{{\"type\":\"subscribe\",\"channels\":[\"{}\"]}}",
            "x".repeat(70_000)
        );
        let _ = ws.send(Message::Text(big.into())).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        assert!(seen.close.is_some() || seen.texts.len() < 10);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fanout_slow_client_does_not_stall_healthy_clients() {
    watchdog(90, async {
        let fx = fixture(60);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        cfg.max_clients = 5;
        let r = start(cfg).await;
        // Slow client: completes the handshake, then never reads.
        let slow = ws_hello(&r, None, 60, None).await;
        let mut healthy = Vec::new();
        for rate in [60, 60, 30] {
            healthy.push(ws_hello(&r, None, rate, None).await);
        }
        // In-process stuck client: registered like a socket client but never
        // drains its frame slot or reliable queue (deterministic, unlike a
        // socket whose kernel buffers absorb megabytes).
        let stuck = r
            .hub
            .register(
                60,
                telemetry_server::auth::Role::Viewer,
                None,
                None,
                std::sync::Arc::from("{\"type\":\"welcome\"}"),
                1,
                false,
                None,
            )
            .unwrap();
        // The socket clients' hellos are processed asynchronously: wait
        // until all five are registered, so the sixth deterministically
        // meets the cap (a race seen once under full-workspace load).
        assert!(eventually(Duration::from_secs(10), || r.hub.client_count() == 5).await);
        // Max-client cap: the sixth is refused with an actionable error.
        let mut sixth = ws_hello(&r, None, 60, None).await;
        let mut s6 = Seen::default();
        read_for(&mut sixth, Duration::from_secs(2), &mut s6).await;
        assert_eq!(s6.close, Some(4429));
        assert_eq!(s6.of_type("error")[0]["code"], "too_many_clients");
        let pos0 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        let produced = |r: &Running| {
            let d = r.hub.diagnostics();
            [
                d["frames"]["60"].as_u64().unwrap(),
                d["frames"]["30"].as_u64().unwrap(),
            ]
        };
        let p0 = produced(&r);
        let t0 = Instant::now();
        let mut results = Vec::new();
        let tasks: Vec<_> = healthy
            .into_iter()
            .map(|mut ws| {
                tokio::spawn(async move {
                    let mut s = Seen::default();
                    read_for(&mut ws, Duration::from_secs(5), &mut s).await;
                    s
                })
            })
            .collect();
        for t in tasks {
            results.push(t.await.unwrap());
        }
        let el = t0.elapsed().as_secs_f64();
        let p1 = produced(&r);
        let pos1 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        // Source keeps progressing (~1x) despite the slow client. The replay
        // is paced by its own clock, so only a blocked source falls far
        // behind; 0.8 leaves room for start-up and scheduling delay.
        let advanced = (pos1 - pos0) as f64 / 1e9;
        assert!(
            advanced > 0.8 * el,
            "source advanced {advanced:.2} s in {el:.2} s"
        );
        for (k, s) in results.iter().enumerate() {
            // Compared with the frames the hub actually produced in the
            // window (CR-004), not with the nominal rate: a late ticker on a
            // loaded host lowers both, a stalled fan-out only the received.
            let r_idx = usize::from(k == 2);
            let made = (p1[r_idx] - p0[r_idx]) as f64;
            let got = s.frames.len() as f64;
            assert!(
                got >= 0.9 * made - 2.0,
                "client {k}: received {got} of {made} produced frames"
            );
            // Sequence gaps only from replacement; healthy clients have none or few.
            let gaps: u64 = s
                .frames
                .windows(2)
                .map(|w| w[1].frame.seq - w[0].frame.seq - 1)
                .sum();
            assert!(gaps <= 5, "client {k}: {gaps} skipped frames");
        }
        // The stuck client's frames were replaced (slot bound 2), not queued.
        let replaced = stuck
            .slot
            .replaced
            .load(std::sync::atomic::Ordering::Relaxed);
        assert!(replaced > 200, "{replaced}");
        // Overflowing its reliable queue (32) disconnects it with 4408 ...
        for _ in 0..20 {
            let _ = r.hub.subscribe(stuck.id, None, None, None, None);
        }
        assert_eq!(
            stuck.slot.close.load(std::sync::atomic::Ordering::SeqCst),
            4408
        );
        assert!(r.hub.diagnostics()["slow_disconnects"].as_u64().unwrap() >= 1);
        // ... while the healthy clients keep their cadence.
        let mut again = ws_hello(&r, None, 60, None).await;
        let mut sa = Seen::default();
        read_for(&mut again, Duration::from_secs(2), &mut sa).await;
        assert!(sa.close.is_none(), "{:?}", sa.close);
        assert!(sa.frames.len() >= 100, "{}", sa.frames.len());
        r.hub.unregister(stuck.id);
        drop(slow);
        let rep = r.stop().await;
        assert!(rep.replay_stopped);
        assert_eq!(rep.clients_left, 0);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_with_clients_is_bounded() {
    watchdog(60, async {
        let fx = fixture(30);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let _a = ws_hello(&r, None, 60, None).await;
        let _b = ws_hello(&r, None, 30, None).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let t = Instant::now();
        let rep = r.stop().await;
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(rep.replay_stopped);
        assert_eq!(rep.clients_left, 0);
    })
    .await;
}

// --------------------------------------------------- S04/S09 control path

async fn operator(r: &Running) -> (String, String) {
    pair(r, r.codes.operator.as_deref().unwrap()).await
}

async fn cmd(r: &Running, c: &(String, String), body: serde_json::Value) -> Resp {
    post(
        r,
        "/api/v1/replay/commands",
        &body.to_string(),
        Some(&c.0),
        Some(&c.1),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_controls_epochs_and_staleness() {
    watchdog(90, async {
        let fx = fixture(60);
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        let op = operator(&r).await;
        let mut ws = ws_hello(&r, None, 60, Some(vec!["motec.SPEED", "motec.G_LAT", "motec.BRAKE"])).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_millis(300), &mut seen).await;
        assert_eq!(seen.of_type("state")[0]["lifecycle"], "idle");
        // Select → ready (schema + snapshot arrive).
        let resp = cmd(&r, &op, serde_json::json!({"id":"s1","op":"select","session_id":fx.session})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(resp.json()["state"]["lifecycle"], "ready");
        // Wrong session id.
        let resp = cmd(&r, &op, serde_json::json!({"id":"p0","op":"play","session_id":"s-0000000000000000"})).await;
        assert_eq!(resp.status, 409);
        assert_eq!(resp.json()["reason"], "wrong_session");
        // Play.
        let resp = cmd(&r, &op, serde_json::json!({"id":"p1","op":"play","session_id":fx.session})).await;
        assert_eq!(resp.json()["state"]["lifecycle"], "playing");
        let epoch = resp.json()["state"]["epoch"].as_u64().unwrap();
        read_for(&mut ws, Duration::from_millis(800), &mut seen).await;
        // Stale epoch rejected.
        let resp = cmd(&r, &op, serde_json::json!({"id":"x1","op":"pause","session_id":fx.session,"epoch":epoch + 100})).await;
        assert_eq!(resp.status, 409);
        assert_eq!(resp.json()["reason"], "stale_epoch");
        // Invalid values.
        for bad in [
            serde_json::json!({"id":"x2","op":"seek","session_id":fx.session,"epoch":epoch,"position_ns":-1.0}),
            serde_json::json!({"id":"x3","op":"seek","session_id":fx.session,"epoch":epoch,"position_ns":1e30}),
            serde_json::json!({"id":"x4","op":"speed","session_id":fx.session,"speed":3.0}),
            serde_json::json!({"id":"bad id!","op":"play","session_id":fx.session}),
            serde_json::json!({"id":"x5","op":"explode","session_id":fx.session}),
        ] {
            let resp = cmd(&r, &op, bad.clone()).await;
            assert_eq!(resp.status, 400, "{bad} -> {}", resp.body);
        }
        // Seek forward: new epoch; frames of the new epoch start at the target.
        let target = 30_000_000_000i64;
        let resp = cmd(&r, &op, serde_json::json!({"id":"k1","op":"seek","session_id":fx.session,"epoch":epoch,"position_ns":target})).await;
        assert_eq!(resp.json()["result"], "accepted", "{}", resp.body);
        let before = seen.frames.len();
        let ok = read_until(&mut ws, Duration::from_secs(15), &mut seen, |s| {
            s.frames[before..].iter().filter(|f| u64::from(f.frame.epoch) > epoch).count() >= 10
        })
        .await;
        assert!(ok, "no frames of the seek epoch");
        let new_epoch = seen.of_type("state").last().unwrap()["epoch"].as_u64().unwrap() as u32;
        assert!(u64::from(new_epoch) > epoch);
        let after: Vec<_> = seen.frames[before..].iter().filter(|f| f.frame.epoch == new_epoch).collect();
        assert!(!after.is_empty());
        for f in &after {
            for b in &f.frame.blocks {
                for s in &b.samples {
                    assert!(s.t_ns >= target, "old sample leaked across epoch: {}", s.t_ns);
                }
            }
        }
        // A snapshot was sent for the new epoch.
        assert!(seen.of_type("snapshot").iter().any(|s| s["epoch"].as_u64() == Some(u64::from(new_epoch))));
        // Pause: frames stop, heartbeats continue, lifecycle paused.
        let resp = cmd(&r, &op, serde_json::json!({"id":"pa","op":"pause","session_id":fx.session,"epoch":new_epoch})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut ps = Seen { channel_count: seen.channel_count, epoch: new_epoch, ..Seen::default() };
        read_for(&mut ws, Duration::from_millis(2300), &mut ps).await;
        assert!(ps.frames.len() <= 2, "{} frames while paused", ps.frames.len());
        assert!(!ps.of_type("heartbeat").is_empty());
        assert_eq!(r.hub.state_value()["lifecycle"], "paused");
        // Speed while paused, then resume.
        let resp = cmd(&r, &op, serde_json::json!({"id":"sp","op":"speed","session_id":fx.session,"speed":5.0})).await;
        assert_eq!(resp.status, 200);
        let resp = cmd(&r, &op, serde_json::json!({"id":"re","op":"resume","session_id":fx.session,"epoch":new_epoch})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let mut rs = Seen { channel_count: seen.channel_count, epoch: new_epoch, ..Seen::default() };
        // Frames keep flowing after resume at 5x.
        let ok = read_until(&mut ws, Duration::from_secs(15), &mut rs, |s| s.frames.len() > 30).await;
        assert!(ok, "{} frames after resume", rs.frames.len());
        assert_eq!(r.hub.state_value()["speed"], 5.0);
        // Stop: back to ready at 0, new generation.
        let g0 = r.hub.state_value()["generation"].as_u64().unwrap();
        let t = Instant::now();
        let resp = cmd(&r, &op, serde_json::json!({"id":"st","op":"stop","session_id":fx.session})).await;
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(resp.json()["state"]["lifecycle"], "ready");
        assert!(resp.json()["state"]["generation"].as_u64().unwrap() > g0);
        assert_eq!(resp.json()["state"]["position_ns"], 0);
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_samples_and_valid_zero_are_distinct() {
    watchdog(60, async {
        let fx = fixture(30);
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        let op = operator(&r).await;
        cmd(&r, &op, serde_json::json!({"id":"s","op":"select","session_id":fx.session})).await;
        // Start just before the invalid G_LAT run at 10.0..10.5 s.
        let resp = cmd(&r, &op, serde_json::json!({"id":"k","op":"seek","session_id":fx.session,"epoch":r.hub.epoch(),"position_ns":9_000_000_000i64})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let mut ws = ws_hello(&r, None, 60, Some(vec!["motec.G_LAT", "motec.BRAKE"])).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_millis(300), &mut seen).await;
        cmd(&r, &op, serde_json::json!({"id":"p","op":"play","session_id":fx.session})).await;
        read_for(&mut ws, Duration::from_secs(3), &mut seen).await;
        let glat = fx.data.channels.iter().position(|c| c.descriptor.id == "motec.G_LAT").unwrap() as u32;
        let brake = fx.data.channels.iter().position(|c| c.descriptor.id == "motec.BRAKE").unwrap() as u32;
        let mut invalid = 0;
        let mut zero = 0;
        for f in &seen.frames {
            for b in &f.frame.blocks {
                for s in &b.samples {
                    if b.channel == glat && s.validity == telemetry_server::protocol::V_INVALID {
                        assert!(s.value.is_nan());
                        assert!((10_000_000_000..10_500_000_000).contains(&s.t_ns));
                        invalid += 1;
                    }
                    if b.channel == brake && s.validity == V_VALID && s.value == 0.0 {
                        zero += 1;
                    }
                }
            }
        }
        assert_eq!(invalid, 10, "all 10 invalid G_LAT samples arrive as invalid");
        assert!(zero > 10, "valid zero brake samples arrive as valid 0.0");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_x_replay_is_decimated_with_real_samples_and_counts() {
    watchdog(60, async {
        let fx = fixture(60);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        cfg.initial_speed = 10.0;
        let r = start(cfg).await;
        let mut ws = ws_hello(&r, None, 60, Some(vec!["motec.SUS_TRAVEL_LF"])).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_secs(2), &mut seen).await;
        let ch = fx
            .data
            .channels
            .iter()
            .position(|c| c.descriptor.id == "motec.SUS_TRAVEL_LF")
            .unwrap();
        let data = &fx.data.channels[ch];
        let mut dec = 0;
        let mut represented = 0u64;
        for f in &seen.frames {
            for b in &f.frame.blocks {
                assert!(b.samples.len() <= 16);
                represented += u64::from(b.represented);
                if b.decimated {
                    dec += 1;
                    assert!(b.represented as usize > b.samples.len());
                }
                for s in &b.samples {
                    let i = data.timestamps.first_at_or_after(s.t_ns, data.len());
                    assert_eq!(data.timestamps.at(i), Some(s.t_ns));
                    assert_eq!(data.value(i).unwrap().0, s.value);
                }
            }
        }
        assert!(dec > 10, "{dec} decimated blocks at 10x");
        // ~2000 samples/s of source data are represented, not silently lost.
        assert!(represented > 2500, "{represented}");
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_refreshes_after_cli_import_and_empty_session_is_not_playable() {
    watchdog(60, async {
        let fx = fixture(20);
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        assert_eq!(get(&r, "/api/v1/sessions", None).await.json()["total"], 1);
        // Concurrent writer while the server holds read-only handles.
        let store = fx.store.clone();
        let id2 = tokio::task::spawn_blocking(move || import_more(&store, 25))
            .await
            .unwrap();
        let resp = get(&r, "/api/v1/sessions", None).await;
        assert_eq!(resp.json()["total"], 2, "{}", resp.body);
        // Empty (header-only) recording: listed, labelled, not playable.
        let empty = {
            let ch = telemetry_motec::writer::WriterChannel::from_raw(
                "SPEED",
                "m/s",
                60,
                &telemetry_core::sample::RawValues::F32(vec![]),
            );
            let ld = telemetry_motec::writer::write_ld(
                &telemetry_motec::writer::WriterHeader::synthetic(
                    "Synthetic Car",
                    "Synthetic Venue",
                ),
                &[ch],
            );
            let s = telemetry_motec::import_ld(
                telemetry_motec::InputFile {
                    file_name: "empty.ld",
                    bytes: &ld,
                },
                None,
                &telemetry_motec::ImportOptions::default(),
            )
            .unwrap();
            let (mut st, _) = telemetry_storage::Store::open(
                &fx.store,
                telemetry_storage::StoreOptions {
                    min_free_bytes: 0,
                    ..Default::default()
                },
            )
            .unwrap();
            st.insert_session(&s).unwrap();
            s.meta.id.as_str().to_string()
        };
        let resp = get(&r, "/api/v1/sessions?non_empty=false", None).await;
        let items = resp.json()["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], empty);
        assert_eq!(items[0]["non_empty"], false);
        let op = operator(&r).await;
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"s","op":"select","session_id":empty}),
        )
        .await;
        assert_eq!(resp.status, 200);
        let resp = cmd(
            &r,
            &op,
            serde_json::json!({"id":"p","op":"play","session_id":empty}),
        )
        .await;
        assert_eq!(resp.status, 409);
        assert_eq!(resp.json()["reason"], "not_ready");
        // Laps are always reported with certainty.
        let laps = get(&r, &format!("/api/v1/sessions/{}/laps", fx.session), None)
            .await
            .json();
        for l in laps["laps"].as_array().unwrap() {
            assert_eq!(l["certainty"], "uncertain");
            assert_eq!(l["pb_candidate"], false);
        }
        // Pagination bounds.
        let p = get(&r, "/api/v1/sessions?limit=1&offset=1", None)
            .await
            .json();
        assert_eq!(p["items"].as_array().unwrap().len(), 1);
        assert_eq!(p["total"], 3);
        assert_eq!(
            get(&r, "/api/v1/sessions?limit=201", None).await.status,
            400
        );
        let _ = id2;
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_changes_channels_and_rate() {
    watchdog(60, async {
        let fx = fixture(30);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let mut ws = ws_hello(&r, None, 60, Some(vec!["motec.SPEED"])).await;
        let mut seen = Seen::default();
        read_for(&mut ws, Duration::from_millis(500), &mut seen).await;
        ws.send(Message::Text(
            serde_json::json!({"type":"subscribe","channels":["motec.RPMS","motec.THROTTLE"],"rate_hz":30}).to_string().into(),
        ))
        .await
        .unwrap();
        let mut s2 = Seen { channel_count: seen.channel_count, ..Seen::default() };
        let ok = read_until(&mut ws, Duration::from_secs(15), &mut s2, |s| {
            s.frames.iter().filter(|f| f.frame.rate_hz == 30).count() >= 45
        })
        .await;
        assert!(ok, "30 Hz frames after the subscription change");
        let schema = s2.of_type("schema");
        assert_eq!(schema.len(), 1);
        assert_eq!(schema[0]["subscribed"].as_array().unwrap().len(), 2);
        let late: Vec<_> = s2.frames.iter().filter(|f| f.frame.rate_hz == 30).collect();
        let speed = fx.data.channels.iter().position(|c| c.descriptor.id == "motec.SPEED").unwrap() as u32;
        for f in &late {
            assert!(f.frame.blocks.iter().all(|b| b.channel != speed));
        }
        // Ping/pong for clock correlation.
        ws.send(Message::Text("{\"type\":\"ping\",\"nonce\":7}".into())).await.unwrap();
        let mut s3 = Seen { channel_count: seen.channel_count, ..Seen::default() };
        read_until(&mut ws, Duration::from_secs(10), &mut s3, |s| !s.of_type("pong").is_empty()).await;
        assert_eq!(s3.of_type("pong")[0]["nonce"], 7);
        r.stop().await;
    })
    .await;
}

// ------------------------------------- S02 source switch + saturation (load)

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_switch_and_shutdown_under_load_with_stuck_clients() {
    watchdog(90, async {
        let fx = fixture(60);
        let store = fx.store.clone();
        let other = tokio::task::spawn_blocking(move || import_more(&store, 30))
            .await
            .unwrap();
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let op = operator(&r).await;
        // A socket client that never reads, and an in-process client that
        // never drains: both stay attached through the switch and shutdown.
        let _slow = ws_hello(&r, None, 60, None).await;
        let stuck = r
            .hub
            .register(
                60,
                telemetry_server::auth::Role::Viewer,
                None,
                None,
                std::sync::Arc::from("{\"type\":\"welcome\"}"),
                1,
                false,
                None,
            )
            .unwrap();
        let mut ws = ws_hello(&r, None, 60, None).await;
        let mut seen = Seen::default();
        assert!(
            read_until(&mut ws, Duration::from_secs(15), &mut seen, |s| s.frames.len() > 50).await,
            "{} frames",
            seen.frames.len()
        );
        let old_epoch = seen.epoch;
        // Source switch while playing.
        let g0 = r.hub.state_value()["generation"].as_u64().unwrap();
        let resp = cmd(&r, &op, serde_json::json!({"id":"sw","op":"select","session_id":other})).await;
        assert_eq!(resp.status, 200, "{}", resp.body);
        let st = &resp.json()["state"];
        assert_eq!(st["session_id"], other.as_str());
        assert!(st["generation"].as_u64().unwrap() > g0);
        let resp = cmd(&r, &op, serde_json::json!({"id":"pl","op":"play","session_id":other})).await;
        assert_eq!(resp.json()["state"]["lifecycle"], "playing", "{}", resp.body);
        let mark = seen.frames.len();
        let texts_mark = seen.texts.len();
        // Wait until the play command's epoch is announced and 30 frames of
        // it have arrived (opening the new source may take a while on a
        // loaded host; a fixed 1.5 s window made this test flaky).
        let play_epoch = resp.json()["state"]["epoch"].as_u64().unwrap() as u32;
        let ok = read_until(&mut ws, Duration::from_secs(20), &mut seen, |s| {
            s.frames[mark..].iter().filter(|f| f.frame.epoch >= play_epoch).count() >= 30
        })
        .await;
        assert!(ok, "no frames of epoch {play_epoch} after the switch");
        // A new schema for the new source arrives before its frames, and
        // no frame of the old epoch follows it.
        let schema_idx = seen.texts[texts_mark..]
            .iter()
            .position(|v| v["type"] == "schema")
            .expect("schema after switch");
        let schema_epoch = seen.texts[texts_mark + schema_idx]["epoch"].as_u64().unwrap() as u32;
        assert!(schema_epoch > old_epoch);
        // Play may open a further epoch; frames of the new source carry the
        // latest one, and no old-source frame follows any new-source frame.
        let new_epoch = seen.epoch;
        assert!(new_epoch >= schema_epoch);
        let after: Vec<_> = seen.frames[mark..].iter().collect();
        let first_new = after.iter().position(|f| f.frame.epoch >= schema_epoch).expect("new frames");
        assert!(
            after[first_new..].iter().all(|f| f.frame.epoch >= schema_epoch),
            "old-epoch frame after the switch"
        );
        assert!(after.iter().any(|f| f.frame.epoch == new_epoch));
        // Command saturation: the burst is rate limited (429), never blocks
        // the stream, and the replay keeps progressing.
        let pos0 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        let mut limited = 0;
        for k in 0..40 {
            let resp = cmd(&r, &op, serde_json::json!({"id":format!("b{k}"),"op":"speed","session_id":other,"speed":1.0})).await;
            assert!(resp.status == 200 || resp.status == 429, "{}", resp.body);
            if resp.status == 429 {
                limited += 1;
            }
        }
        assert!(limited > 0);
        let mut more = Seen { channel_count: seen.channel_count, epoch: new_epoch, ..Seen::default() };
        let ok = read_until(&mut ws, Duration::from_secs(15), &mut more, |s| s.frames.len() >= 45).await;
        assert!(ok, "stream blocked after the command burst: {}", more.frames.len());
        assert!(r.hub.state_value()["position_ns"].as_i64().unwrap() > pos0);
        assert!(stuck.slot.replaced.load(std::sync::atomic::Ordering::Relaxed) > 50);
        // Shutdown with the stuck clients still attached is bounded.
        let t = Instant::now();
        let rep = r.stop().await;
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(rep.replay_stopped);
        drop(stuck);
    })
    .await;
}

// ------------------------------------------ S05 hardening (security review)

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn body_deadline_and_planted_cookie() {
    watchdog(60, async {
        let fx = fixture(10);
        let r = start(lan_cfg(&fx.store)).await;
        // A POST that announces a body and never sends it is answered (408)
        // and does not hold the connection forever.
        let t = Instant::now();
        let mut s = tokio::net::TcpStream::connect(r.addr).await.unwrap();
        let head = format!(
            "POST /api/v1/auth/pair HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n",
            r.host, r.origin
        );
        tokio::io::AsyncWriteExt::write_all(&mut s, head.as_bytes())
            .await
            .unwrap();
        let mut buf = Vec::new();
        let _ = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf),
        )
        .await
        .expect("connection not released");
        let text = String::from_utf8_lossy(&buf);
        assert!(text.starts_with("HTTP/1.1 408"), "{text}");
        assert!(t.elapsed() < Duration::from_secs(15));
        // A planted cookie of the same name does not shadow the real session.
        let (cookie, _) = pair(&r, r.codes.viewer.as_deref().unwrap()).await;
        let name = cookie.split('=').next().unwrap();
        assert!(name.ends_with(&format!("_{}", r.addr.port())), "{name}");
        let planted = format!("{name}={}; {cookie}", "0".repeat(64));
        assert_eq!(get(&r, "/api/v1/sessions", Some(&planted)).await.status, 200);
        assert_eq!(
            get(&r, "/api/v1/sessions", Some(&format!("{name}={}", "0".repeat(64)))).await.status,
            401
        );
        r.stop().await;
    })
    .await;
}

// ------------------------------- CR-010 write timeout, CR-011 incoming load

/// Frames the hub produced so far at 60 and 30 Hz.
fn produced(r: &Running) -> [u64; 2] {
    let d = r.hub.diagnostics();
    [
        d["frames"]["60"].as_u64().unwrap(),
        d["frames"]["30"].as_u64().unwrap(),
    ]
}

/// A reader task that records everything until `stop` is set (checked
/// after every message; frames arrive at 60 Hz) or the socket closes.
fn reader(
    ws: Ws,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> tokio::task::JoinHandle<(Ws, Seen)> {
    reader_from(ws, stop, Seen::default())
}

/// Like `reader`, continuing a stream whose schema was already received
/// (`seen.channel_count` decodes its frames).
fn reader_from(
    mut ws: Ws,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    seen: Seen,
) -> tokio::task::JoinHandle<(Ws, Seen)> {
    tokio::spawn(async move {
        let mut s = seen;
        read_until(&mut ws, Duration::from_secs(60), &mut s, |_| {
            stop.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        (ws, s)
    })
}

fn seq_gaps(s: &Seen) -> u64 {
    s.frames
        .windows(2)
        .map(|w| w[1].frame.seq.saturating_sub(w[0].frame.seq + 1))
        .sum()
}

/// CR-010: a client whose socket stays blocked is dropped after the write
/// timeout, counted exactly once, and releases its client slot, while
/// healthy clients, the replay, reconnection and shutdown are unaffected.
/// Real TCP sockets; the kernel buffering is bounded by a small server
/// `SO_SNDBUF` and client `SO_RCVBUF`, so the block is reached in
/// milliseconds instead of after megabytes of auto-tuned buffers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn write_timeout_drops_blocked_client_and_releases_it() {
    watchdog(90, async {
        let fx = fixture(60);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        cfg.max_clients = 2;
        cfg.write_timeout = Duration::from_millis(500);
        cfg.socket_send_buffer = Some(4096);
        let r = start(cfg).await;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let healthy = reader(ws_hello(&r, None, 60, None).await, stop.clone());
        assert!(eventually(Duration::from_secs(10), || r.hub.client_count() == 1).await);
        let p0 = produced(&r);
        let pos0 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        let t0 = Instant::now();
        // The blocked client: all channels at 60 Hz, never reads. Its socket
        // stays open (not dropped) until the end of the test.
        let mut blocked = ws_connect_small_rcvbuf(&r, 4096).await;
        let hello = serde_json::json!({"type":"hello","protocols":[1],"rate_hz":60});
        blocked
            .send(Message::Text(hello.to_string().into()))
            .await
            .unwrap();
        assert!(
            eventually(Duration::from_secs(20), || diag(&r, "write_timeouts") >= 1).await,
            "blocked client was never timed out"
        );
        let detected = t0.elapsed();
        // Its slot and hub entry are released ...
        assert!(
            eventually(Duration::from_secs(5), || r.hub.client_count() == 1).await,
            "{} clients",
            r.hub.client_count()
        );
        // ... it is counted exactly once (and stays so) ...
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(diag(&r, "write_timeouts"), 1);
        // ... and the freed slot admits a new client (max_clients = 2).
        let mut again = ws_hello(&r, None, 60, None).await;
        let mut sa = Seen::default();
        let ok = read_until(&mut again, Duration::from_secs(10), &mut sa, |s| {
            s.frames.len() >= 30
        })
        .await;
        assert!(
            ok && sa.close.is_none(),
            "reconnect: {:?} {}",
            sa.close,
            sa.frames.len()
        );
        // The healthy client kept its cadence and the replay kept going.
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let (_h, hs) = healthy.await.unwrap();
        let el = t0.elapsed().as_secs_f64();
        let made = (produced(&r)[0] - p0[0]) as f64;
        assert!(hs.close.is_none(), "{:?}", hs.close);
        assert!(
            hs.frames.len() as f64 >= 0.9 * made - 2.0,
            "healthy client received {} of {made}",
            hs.frames.len()
        );
        assert!(seq_gaps(&hs) <= 5, "{} skipped frames", seq_gaps(&hs));
        let advanced = (r.hub.state_value()["position_ns"].as_i64().unwrap() - pos0) as f64 / 1e9;
        assert!(
            advanced > 0.8 * el,
            "source advanced {advanced:.2} s in {el:.2} s"
        );
        eprintln!(
            "write timeout detected after {:.2} s; slow_disconnects {}",
            detected.as_secs_f64(),
            diag(&r, "slow_disconnects")
        );
        // Shutdown stays within its deadline with the blocked socket open.
        let t = Instant::now();
        let rep = r.stop().await;
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(rep.replay_stopped);
        assert_eq!(rep.clients_left, 0);
        drop(blocked);
    })
    .await;
}

/// Send `make(k)` for k = 0, 1, ... as fast as the connection accepts
/// for `dur`, while recording everything received until `dur + tail`.
async fn flood(
    ws: Ws,
    dur: Duration,
    tail: Duration,
    make: impl Fn(u32) -> String + Send + 'static,
) -> (u32, Seen) {
    let (mut tx, mut rx) = ws.split();
    let deadline = tokio::time::Instant::now() + dur;
    let sender = tokio::spawn(async move {
        let mut k = 0u32;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }
            match tokio::time::timeout(left, tx.send(Message::Text(make(k).into()))).await {
                Ok(Ok(())) => k += 1,
                _ => break,
            }
        }
        (k, tx)
    });
    let mut seen = Seen::default();
    let end = deadline + tail;
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, rx.next()).await {
            Ok(Some(Ok(m))) => {
                if !record(m, &mut seen) {
                    break;
                }
            }
            _ => break,
        }
    }
    let (k, _tx) = sender.await.unwrap();
    (k, seen)
}

/// CR-011: sustained ping and subscribe floods are bounded by the
/// per-connection budget (reading pauses; nothing is dropped, reordered or
/// closed), the flooding client still receives its own frames, healthy
/// clients and the replay are unaffected, and malformed input is still
/// rejected while throttled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_floods_are_bounded_and_fair() {
    watchdog(120, async {
        let fx = fixture(60);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let healthy = reader(ws_hello(&r, None, 30, None).await, stop.clone());
        let pinger = ws_hello(&r, None, 60, Some(vec!["motec.SPEED"])).await;
        let subber = ws_hello(&r, None, 60, None).await;
        assert!(eventually(Duration::from_secs(10), || r.hub.client_count() == 3).await);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let p0 = produced(&r);
        let pos0 = r.hub.state_value()["position_ns"].as_i64().unwrap();
        let t0 = Instant::now();
        let dur = Duration::from_secs(4);
        let tail = Duration::from_secs(1);
        let ping = tokio::spawn(flood(pinger, dur, tail, |k| {
            format!("{{\"type\":\"ping\",\"nonce\":{k}}}")
        }));
        let sets = ["[\"motec.SPEED\"]", "[\"motec.SPEED\",\"motec.RPMS\"]"];
        let sub = tokio::spawn(flood(subber, dur, tail, move |k| {
            format!(
                "{{\"type\":\"subscribe\",\"channels\":{},\"rate_hz\":60}}",
                sets[(k % 2) as usize]
            )
        }));
        let (pings_sent, ps) = ping.await.unwrap();
        let (subs_sent, ss) = sub.await.unwrap();
        let el = t0.elapsed().as_secs_f64();
        let made = produced(&r);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let (h, hs) = healthy.await.unwrap();
        // Keep reading the healthy client through the rest of the test: an
        // unread socket would (correctly) be dropped by the write timeout once
        // its kernel buffers fill, which happens within seconds on Windows.
        let stop2 = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let healthy2 = reader_from(
            h,
            stop2.clone(),
            Seen {
                channel_count: hs.channel_count,
                epoch: hs.epoch,
                ..Seen::default()
            },
        );
        let budget = telemetry_server::IN_BURST + telemetry_server::IN_RATE * el;
        // Neither flooder was closed; both were throttled.
        assert!(ps.close.is_none() && ss.close.is_none(), "{:?} {:?}", ps.close, ss.close);
        assert!(diag(&r, "incoming_throttled") >= 2);
        assert_eq!(diag(&r, "slow_disconnects"), 0);
        // Processing is bounded by the budget: 1 token per ping, 4 per
        // subscribe (each answered by one pong / one schema + snapshot).
        let pongs: Vec<u64> = ps
            .of_type("pong")
            .iter()
            .map(|p| p["nonce"].as_u64().unwrap())
            .collect();
        assert!(pings_sent as usize > pongs.len(), "{pings_sent} sent, {} answered", pongs.len());
        assert!((pongs.len() as f64) <= budget + 1.0, "{} pongs > budget {budget:.0}", pongs.len());
        assert!(pongs.len() >= 32, "{} pongs", pongs.len());
        // Nothing dropped or reordered: pongs answer pings 0, 1, 2, ... in order.
        assert!(pongs.iter().enumerate().all(|(i, &n)| n == i as u64), "{pongs:?}");
        let schemas = ss.of_type("schema").len();
        assert!(subs_sent as usize > schemas, "{subs_sent} sent, {schemas} schemas");
        assert!(schemas as f64 <= budget / 4.0 + 2.0, "{schemas} schemas > {:.0}", budget / 4.0);
        assert_eq!(ss.of_type("snapshot").len(), schemas);
        // Fairness: each flooder still received the frames the hub made.
        let made60 = (made[0] - p0[0]) as f64;
        let made30 = (made[1] - p0[1]) as f64;
        for (name, s) in [("pinger", &ps), ("subscriber", &ss)] {
            assert!(
                s.frames.len() as f64 >= 0.9 * made60 - 2.0,
                "{name} received {} of {made60} frames",
                s.frames.len()
            );
        }
        assert!(hs.close.is_none());
        assert!(
            hs.frames.len() as f64 >= 0.9 * made30 - 2.0,
            "healthy client received {} of {made30}",
            hs.frames.len()
        );
        assert!(seq_gaps(&hs) <= 3, "{} skipped frames", seq_gaps(&hs));
        let advanced = (r.hub.state_value()["position_ns"].as_i64().unwrap() - pos0) as f64 / 1e9;
        assert!(advanced > 0.8 * el, "source advanced {advanced:.2} s in {el:.2} s");
        eprintln!(
            "flood {el:.1} s: {pings_sent} pings -> {} pongs; {subs_sent} subscribes -> {schemas} schemas; \
             throttled {}; frames pinger {} subscriber {} healthy {} (made {made60}/{made30})",
            pongs.len(),
            diag(&r, "incoming_throttled"),
            ps.frames.len(),
            ss.frames.len(),
            hs.frames.len()
        );

        // Malformed and oversized input is still rejected while throttled.
        let mut bad = ws_hello(&r, None, 60, None).await;
        for k in 0..200u32 {
            let _ = bad
                .send(Message::Text(format!("{{\"type\":\"ping\",\"nonce\":{k}}}").into()))
                .await;
        }
        let _ = bad.send(Message::Text("not json".into())).await;
        let mut sb = Seen::default();
        read_until(&mut bad, Duration::from_secs(30), &mut sb, |_| false).await;
        assert_eq!(sb.close, Some(4400), "malformed after flood");
        let mut big = ws_hello(&r, None, 60, None).await;
        let huge = format!("{{\"type\":\"ping\",\"nonce\":1,\"x\":\"{}\"}}", "x".repeat(70_000));
        let _ = big.send(Message::Text(huge.into())).await;
        let mut sg = Seen::default();
        read_until(&mut big, Duration::from_secs(10), &mut sg, |_| false).await;
        // The transport limit (64 KiB) ends the connection: either a 4400
        // close or an abrupt end, never a processed message.
        assert!(sg.of_type("pong").is_empty());
        // Every closed flooder released its hub entry; only the healthy
        // client is left.
        assert!(
            eventually(Duration::from_secs(10), || r.hub.client_count() == 1).await,
            "{} clients",
            r.hub.client_count()
        );
        // The healthy client was never closed and kept receiving.
        stop2.store(true, std::sync::atomic::Ordering::SeqCst);
        let (_h, hs2) = healthy2.await.unwrap();
        assert!(hs2.close.is_none(), "{:?}", hs2.close);
        assert!(!hs2.frames.is_empty());
        r.stop().await;
    })
    .await;
}

/// CR-011: logout and shutdown reach a connection that is flooding and
/// throttled, within their usual bounds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logout_and_shutdown_under_incoming_flood() {
    watchdog(90, async {
        let fx = fixture(60);
        let mut cfg = lan_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let (vcookie, vcsrf) = pair(&r, r.codes.viewer.as_deref().unwrap()).await;
        let (wcookie, _) = pair(&r, r.codes.viewer.as_deref().unwrap()).await;
        let victim = ws_hello(&r, Some(&vcookie), 60, None).await;
        let other = ws_hello(&r, Some(&wcookie), 60, None).await;
        let flooding = tokio::spawn(flood(
            victim,
            Duration::from_secs(30),
            Duration::ZERO,
            |k| format!("{{\"type\":\"ping\",\"nonce\":{k}}}"),
        ));
        let flooding2 = tokio::spawn(flood(other, Duration::from_secs(30), Duration::ZERO, |k| {
            format!("{{\"type\":\"ping\",\"nonce\":{k}}}")
        }));
        // Let the budget run dry first.
        assert!(
            eventually(Duration::from_secs(10), || diag(&r, "incoming_throttled")
                >= 2)
            .await
        );
        let t = Instant::now();
        let resp = post(
            &r,
            "/api/v1/auth/logout",
            "{}",
            Some(&vcookie),
            Some(&vcsrf),
        )
        .await;
        assert_eq!(resp.status, 200);
        let (_, vs) = flooding.await.unwrap();
        let closed_after = t.elapsed();
        assert_eq!(vs.close, Some(4401), "logged-out flooder");
        // The close is driven by the writer side, not by reading, so a
        // throttled connection sees it as fast as an idle one.
        assert!(closed_after < Duration::from_secs(3), "{closed_after:?}");
        eprintln!("logout close after {closed_after:?}");
        // Shutdown while the second connection is still flooding.
        let t = Instant::now();
        let rep = r.stop().await;
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(rep.replay_stopped);
        assert_eq!(rep.clients_left, 0);
        let (_, os) = flooding2.await.unwrap();
        assert!(
            os.close == Some(1001) || os.close.is_none(),
            "{:?}",
            os.close
        );
    })
    .await;
}

/// Found by the CR-004 repetition runs (1 of 28): a client whose writer
/// already ended (socket closed) but is not yet unregistered was counted as
/// a slow client when a reliable message arrived in that window. Only a
/// full reliable queue is a slow client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_writer_is_not_counted_as_slow() {
    watchdog(30, async {
        let fx = fixture(20);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        cfg.autoplay = true;
        let r = start(cfg).await;
        let gone = r
            .hub
            .register(
                60,
                telemetry_server::auth::Role::Viewer,
                None,
                None,
                std::sync::Arc::from("{\"type\":\"welcome\"}"),
                1,
                false,
                None,
            )
            .unwrap();
        let (id, slot) = (gone.id, gone.slot.clone());
        drop(gone); // the writer's receiver is gone, as after a socket error
        for _ in 0..40 {
            let _ = r.hub.subscribe(id, None, None, None, None);
        }
        // Heartbeats (1 s) also hit the closed queue.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(diag(&r, "slow_disconnects"), 0);
        assert_eq!(slot.close.load(std::sync::atomic::Ordering::SeqCst), 0);
        r.hub.unregister(id);
        // A full queue still is a slow client (control).
        let stuck = r
            .hub
            .register(
                60,
                telemetry_server::auth::Role::Viewer,
                None,
                None,
                std::sync::Arc::from("{\"type\":\"welcome\"}"),
                1,
                false,
                None,
            )
            .unwrap();
        for _ in 0..20 {
            let _ = r.hub.subscribe(stuck.id, None, None, None, None);
        }
        assert_eq!(diag(&r, "slow_disconnects"), 1);
        assert_eq!(
            stuck.slot.close.load(std::sync::atomic::Ordering::SeqCst),
            4408
        );
        r.hub.unregister(stuck.id);
        r.stop().await;
    })
    .await;
}

/// Closing handshake: a client with unread data in the server's socket (it
/// is throttled, CR-011) still gets the Close frame and a clean end of the
/// TCP stream. Without the handshake the server closed the socket with
/// unread data, which makes the OS send a reset: on Windows the reset can
/// discard the Close frame before the client reads it, and on Linux the
/// client's Close reply then fails with a reset error.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_close_completes_the_handshake_with_unread_client_data() {
    watchdog(60, async {
        let fx = fixture(60);
        let mut cfg = local_cfg(&fx.store);
        cfg.initial_session = Some(fx.session.clone());
        let r = start(cfg).await;
        let mut ws = ws_hello(&r, None, 60, None).await;
        // Far more than the burst: the rest stays unread while throttled.
        for k in 0..400u32 {
            ws.send(Message::Text(
                format!("{{\"type\":\"ping\",\"nonce\":{k}}}").into(),
            ))
            .await
            .unwrap();
        }
        assert!(
            eventually(Duration::from_secs(10), || diag(&r, "incoming_throttled")
                >= 1)
            .await
        );
        let t = Instant::now();
        let stopper = tokio::spawn(r.stop());
        let mut close = None;
        while let Ok(Some(m)) = tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
            match m.expect("stream error before the Close frame") {
                Message::Close(c) => {
                    close = c.map(|c| u16::from(c.code));
                    break;
                }
                _ => continue,
            }
        }
        assert_eq!(close, Some(1001), "server shutdown close code");
        // Reading on sends our Close reply; the server then ends the stream
        // cleanly instead of resetting it.
        let end = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("stream end");
        assert!(
            matches!(
                end,
                None | Some(Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed))
            ),
            "{end:?}"
        );
        let rep = stopper.await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(rep.replay_stopped);
        assert_eq!(rep.clients_left, 0);
    })
    .await;
}
