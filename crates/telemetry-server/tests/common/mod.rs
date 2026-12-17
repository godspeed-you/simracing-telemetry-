//! Shared helpers for server integration tests: synthetic fixtures (never
//! private recordings), a raw HTTP/1.1 client that can send hostile headers,
//! and a WebSocket client.
#![allow(dead_code)]

use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use telemetry_core::session::Session;
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_server::auth::PairingCodes;
use telemetry_server::hub::Hub;
use telemetry_server::protocol::{DecodedFrame, decode_frame};
use telemetry_server::{ServeConfig, Server, ShutdownReport};
use telemetry_storage::{Store, StoreOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("simtel-srv-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Fx {
    pub dir: TempDir,
    pub store: PathBuf,
    pub session: String,
    pub data: Arc<Session>,
}

/// Synthetic dashboard-shaped session in a fresh store.
pub fn fixture(duration_s: u32) -> Fx {
    let dir = TempDir::new("fx");
    let store = dir.0.join("store");
    let (ld, ldx) = telemetry_motec::synth::generate_dashboard(duration_s, 15);
    let s = import_ld(
        InputFile {
            file_name: "dash.ld",
            bytes: &ld,
        },
        Some(InputFile {
            file_name: "dash.ldx",
            bytes: &ldx,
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
    st.insert_session(&s).unwrap();
    let session = s.meta.id.as_str().to_string();
    Fx {
        dir,
        store,
        session,
        data: Arc::new(s),
    }
}

/// Import a second, different synthetic session into an existing store.
pub fn import_more(store: &std::path::Path, duration_s: u32) -> String {
    let (ld, _) = telemetry_motec::synth::generate_dashboard(duration_s, 15);
    let s = import_ld(
        InputFile {
            file_name: "more.ld",
            bytes: &ld,
        },
        None,
        &ImportOptions::default(),
    )
    .unwrap();
    let (mut st, _) = Store::open(
        store,
        StoreOptions {
            min_free_bytes: 0,
            ..StoreOptions::default()
        },
    )
    .unwrap();
    st.insert_session(&s).unwrap();
    s.meta.id.as_str().to_string()
}

/// Local config. The SPEC-002/003 suites pair several browsers with one
/// code, so they use the high-entropy code mode explicitly; PIN mode is
/// covered by `tests/pairing.rs`.
pub fn local_cfg(store: &std::path::Path) -> ServeConfig {
    let mut c = ServeConfig::new(store.to_path_buf());
    c.bind = "127.0.0.1:0".parse().unwrap();
    c.pairing = Some(telemetry_server::auth::PairingMode::Code);
    c
}

/// LAN-mode config bound to all interfaces but accepting only 127.0.0.1
/// as Host (wildcard bind is the only LAN bind available on a CI runner).
pub fn lan_cfg(store: &std::path::Path) -> ServeConfig {
    let mut c = ServeConfig::new(store.to_path_buf());
    c.bind = "0.0.0.0:0".parse().unwrap();
    c.lan = true;
    c.allow_wildcard_bind = true;
    c.allowed_hosts = vec!["127.0.0.1".into()];
    c.pairing = Some(telemetry_server::auth::PairingMode::Code);
    c
}

/// A private IPv4 address of this machine (no packet is sent: a UDP
/// socket is only connected to learn the route's source address), or
/// `None` when the machine has none (the test then reports a skip).
pub fn private_ipv4() -> Option<std::net::Ipv4Addr> {
    for probe in ["10.255.255.255:9", "192.168.255.255:9", "172.31.255.255:9"] {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        if s.connect(probe).is_ok()
            && let Ok(std::net::SocketAddr::V4(a)) = s.local_addr()
            && a.ip().is_private()
        {
            return Some(*a.ip());
        }
    }
    None
}

pub struct Running {
    pub addr: SocketAddr,
    pub host: String,
    pub origin: String,
    pub hub: Arc<Hub>,
    pub codes: PairingCodes,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<tokio::task::JoinHandle<ShutdownReport>>,
}

pub async fn start(cfg: ServeConfig) -> Running {
    let tls = cfg.tls.is_some();
    let server = Server::bind(cfg).await.expect("bind");
    let port = server.local_addr().port();
    // wildcard binds are reached through 127.0.0.1 (the allowed host);
    // a specific bind address through itself
    let ip = server.local_addr().ip();
    let addr: SocketAddr = if ip.is_unspecified() {
        format!("127.0.0.1:{port}").parse().unwrap()
    } else {
        server.local_addr()
    };
    let hub = server.hub();
    let codes = server.pairing_codes().clone();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let join = tokio::spawn(server.run(async move {
        let _ = rx.await;
    }));
    let scheme = if tls { "https" } else { "http" };
    Running {
        addr,
        host: addr.to_string(),
        origin: format!("{scheme}://{addr}"),
        hub,
        codes,
        stop: Some(tx),
        join: Some(join),
    }
}

impl Running {
    pub async fn stop(mut self) -> ShutdownReport {
        let _ = self.stop.take().unwrap().send(());
        self.join.take().unwrap().await.unwrap()
    }
}

#[derive(Debug)]
pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
    /// `name=value` of a Set-Cookie header.
    pub fn cookie(&self) -> Option<String> {
        self.header("set-cookie")
            .and_then(|c| c.split(';').next())
            .map(str::to_string)
    }
}

fn parse_resp(raw: &[u8]) -> Resp {
    let text = String::from_utf8_lossy(raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Resp {
        status,
        headers,
        body: body.to_string(),
    }
}

fn build_req(method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Vec<u8> {
    let mut r = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for (k, v) in headers {
        r.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        r.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    r.push_str("\r\n");
    if let Some(b) = body {
        r.push_str(b);
    }
    r.into_bytes()
}

/// Raw HTTP/1.1 request; the caller supplies every header (including Host).
pub async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Resp {
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(&build_req(method, path, headers, body))
        .await
        .unwrap();
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut buf))
        .await
        .expect("response timeout")
        .unwrap();
    parse_resp(&buf)
}

/// GET with correct Host (and optional cookie).
pub async fn get(r: &Running, path: &str, cookie: Option<&str>) -> Resp {
    let mut h = vec![("Host", r.host.as_str())];
    if let Some(c) = cookie {
        h.push(("Cookie", c));
    }
    http(r.addr, "GET", path, &h, None).await
}

/// JSON POST with correct Host/Origin, optional cookie and CSRF.
pub async fn post(
    r: &Running,
    path: &str,
    body: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
) -> Resp {
    let mut h = vec![
        ("Host", r.host.as_str()),
        ("Origin", r.origin.as_str()),
        ("Content-Type", "application/json"),
    ];
    if let Some(c) = cookie {
        h.push(("Cookie", c));
    }
    if let Some(c) = csrf {
        h.push(("X-Simtel-CSRF", c));
    }
    http(r.addr, "POST", path, &h, Some(body)).await
}

/// Pair; returns `(cookie, csrf)`.
pub async fn pair(r: &Running, code: &str) -> (String, String) {
    let resp = post(
        r,
        "/api/v1/auth/pair",
        &serde_json::json!({"code": code}).to_string(),
        None,
        None,
    )
    .await;
    assert_eq!(resp.status, 200, "{}", resp.body);
    let csrf = resp.json()["csrf"].as_str().unwrap().to_string();
    (resp.cookie().unwrap(), csrf)
}

pub type Ws = tokio_tungstenite::WebSocketStream<TcpStream>;

pub async fn ws_connect(
    r: &Running,
    origin: Option<&str>,
    cookie: Option<&str>,
) -> Result<Ws, tungstenite::Error> {
    let url = format!("ws://{}/api/v1/stream", r.host);
    let mut req = url.into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("Origin", o.parse().unwrap());
    }
    if let Some(c) = cookie {
        req.headers_mut().insert("Cookie", c.parse().unwrap());
    }
    let tcp = TcpStream::connect(r.addr).await.unwrap();
    tokio_tungstenite::client_async(req, tcp)
        .await
        .map(|(s, _)| s)
}

/// Connect and complete the hello handshake.
pub async fn ws_hello(
    r: &Running,
    cookie: Option<&str>,
    rate: u16,
    channels: Option<Vec<&str>>,
) -> Ws {
    let mut ws = ws_connect(r, Some(&r.origin), cookie)
        .await
        .expect("ws connect");
    let hello =
        serde_json::json!({"type":"hello","protocols":[1],"rate_hz":rate,"channels":channels});
    ws.send(Message::Text(hello.to_string().into()))
        .await
        .unwrap();
    ws
}

/// What a test client observed.
#[derive(Default, Debug)]
pub struct Seen {
    pub texts: Vec<serde_json::Value>,
    pub frames: Vec<DecodedFrame>,
    pub close: Option<u16>,
    pub channel_count: u32,
    pub epoch: u32,
}

impl Seen {
    pub fn of_type(&self, t: &str) -> Vec<&serde_json::Value> {
        self.texts.iter().filter(|v| v["type"] == t).collect()
    }
}

/// Read for `dur`, decoding frames against the latest schema.
pub async fn read_for(ws: &mut Ws, dur: Duration, seen: &mut Seen) {
    read_until(ws, dur, seen, |_| false).await;
}

/// Read until `done(seen)` holds (checked after every message), the
/// socket closes, or `bound` expires. Returns whether `done` held: tests
/// wait for the event they need instead of a fixed wall-clock window.
pub async fn read_until(
    ws: &mut Ws,
    bound: Duration,
    seen: &mut Seen,
    done: impl Fn(&Seen) -> bool,
) -> bool {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        if done(seen) {
            return true;
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        match tokio::time::timeout(left, ws.next()).await {
            Err(_) | Ok(None) | Ok(Some(Err(_))) => return done(seen),
            Ok(Some(Ok(m))) => {
                if !record(m, seen) {
                    return done(seen);
                }
            }
        }
    }
}

/// Record one message; false on a close frame.
pub fn record(m: Message, seen: &mut Seen) -> bool {
    match m {
        Message::Text(t) => {
            let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
            if v["type"] == "schema" {
                seen.channel_count = v["channels"].as_array().unwrap().len() as u32;
                seen.epoch = v["epoch"].as_u64().unwrap() as u32;
            }
            if v["type"] == "state" {
                seen.epoch = v["epoch"].as_u64().unwrap() as u32;
            }
            seen.texts.push(v);
        }
        Message::Binary(b) => {
            let f = decode_frame(&b, seen.channel_count).expect("valid frame");
            seen.frames.push(f);
        }
        Message::Close(c) => {
            seen.close = c.map(|c| u16::from(c.code));
            return false;
        }
        _ => {}
    }
    true
}

/// Connect with a small client receive buffer (`SO_RCVBUF`), so that a
/// client that stops reading fills the TCP window after a few kilobytes
/// instead of the OS's auto-tuned megabytes.
pub async fn ws_connect_small_rcvbuf(r: &Running, rcvbuf: u32) -> Ws {
    let sock = tokio::net::TcpSocket::new_v4().unwrap();
    sock.set_recv_buffer_size(rcvbuf).unwrap();
    let tcp = sock.connect(r.addr).await.unwrap();
    let url = format!("ws://{}/api/v1/stream", r.host);
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("Origin", r.origin.parse().unwrap());
    tokio_tungstenite::client_async(req, tcp)
        .await
        .map(|(s, _)| s)
        .expect("ws connect")
}

/// Poll `f` every 20 ms until it returns true or `bound` expires.
pub async fn eventually(bound: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        if f() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `diagnostics[key]` as an integer.
pub fn diag(r: &Running, key: &str) -> u64 {
    r.hub.diagnostics()[key].as_u64().unwrap_or(0)
}

/// Run a future with a watchdog.
pub async fn watchdog<F: std::future::Future>(secs: u64, f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(secs), f)
        .await
        .expect("test watchdog expired")
}
