//! WebSocket client task: handshake, subscription, reliable-first writer
//! (`docs/PROTOCOL-002.md` §2).

use crate::auth::{Role, TokenHash};
use crate::comparison::encode_cmp;
use crate::hub::{CLOSE_SHUTDOWN, ClientHandle, Hub, RATE_HZ, RELIABLE_QUEUE};
use crate::protocol::{
    K_PER_FRAME, MAX_MESSAGE, PROTOCOL_VERSION, SUPPORTED_PROTOCOLS, encode_frame,
};
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket};
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub const MAX_CLIENT_MESSAGE: usize = 64 * 1024;
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Bound for the best-effort close/error frames written on the way out.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Incoming-message budget of one connection (CR-011), in tokens.
///
/// Every client message costs at least one token, larger ones one token
/// per started 4 KiB, a `subscribe` at least four (it rebuilds the schema
/// and snapshot under the hub lock). The dashboard sends a ping every 5 s
/// and a subscribe only when its channel set changes, far below the rate.
pub const IN_BURST: f64 = 32.0;
/// Refill rate of the incoming budget, tokens per second.
pub const IN_RATE: f64 = 16.0;
const COST_SUBSCRIBE: f64 = 4.0;

/// Token bucket for incoming messages. When it runs dry the connection
/// stops *reading* until it has refilled: TCP flow control pushes back on
/// the sender, nothing is dropped or reordered and no close code is needed.
#[derive(Debug)]
pub struct Budget {
    tokens: f64,
    at: tokio::time::Instant,
}

impl Budget {
    pub fn new(now: tokio::time::Instant) -> Self {
        Budget {
            tokens: IN_BURST,
            at: now,
        }
    }

    /// Charge `cost`; returns when reading may resume if the budget is
    /// now exhausted.
    pub fn charge(&mut self, cost: f64, now: tokio::time::Instant) -> Option<tokio::time::Instant> {
        let dt = now.saturating_duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + dt * IN_RATE).min(IN_BURST) - cost;
        self.at = now;
        (self.tokens < 0.0).then(|| now + Duration::from_secs_f64(-self.tokens / IN_RATE))
    }
}

/// Token cost of one text message of `len` bytes.
fn cost(len: usize, subscribe: bool) -> f64 {
    let size = len.div_ceil(4096).max(1) as f64;
    if subscribe {
        size.max(COST_SUBSCRIBE)
    } else {
        size
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    #[serde(rename = "type")]
    kind: String,
    protocols: Vec<u32>,
    #[serde(default)]
    rate_hz: Option<u16>,
    #[serde(default)]
    channels: Option<Vec<String>>,
    /// Protocol 2 only: receive the comparison stream (ADR-0007).
    #[serde(default)]
    comparison: Option<bool>,
    /// Protocol 2 only: receive vehicle positions (ADR-0010, `track-1`).
    #[serde(default)]
    positions: Option<bool>,
    /// 10 or 20 (default 20).
    #[serde(default)]
    positions_hz: Option<u16>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientMsg {
    Subscribe {
        #[serde(default)]
        channels: Option<Vec<String>>,
        #[serde(default)]
        rate_hz: Option<u16>,
        #[serde(default)]
        comparison: Option<bool>,
        #[serde(default)]
        positions: Option<bool>,
        #[serde(default)]
        positions_hz: Option<u16>,
    },
    Ping {
        nonce: u32,
    },
}

fn valid_ids(ids: &Option<Vec<String>>, max: usize) -> bool {
    ids.as_ref().is_none_or(|v| {
        v.len() <= max
            && v.iter()
                .all(|s| (1..=128).contains(&s.len()) && !s.chars().any(char::is_control))
    })
}

/// How long a closing connection keeps reading for the peer's Close reply.
/// Below the 2 s shutdown drain, so shutdown stays bounded.
const CLOSE_LINGER: Duration = Duration::from_secs(1);

async fn close(mut ws: WebSocket, code: u16, reason: &'static str) {
    let sent = tokio::time::timeout(
        WRITE_TIMEOUT,
        ws.send(Message::Close(Some(CloseFrame {
            code,
            reason: Utf8Bytes::from_static(reason),
        }))),
    )
    .await;
    if !matches!(sent, Ok(Ok(()))) {
        return;
    }
    // Closing handshake (RFC 6455 §7.1.1): read and discard until the
    // peer's Close reply or end of stream, bounded by CLOSE_LINGER. Closing
    // the socket while client data is still unread makes the OS send a TCP
    // reset, and a reset can discard the Close frame (and its code) before
    // the peer reads it, notably on Windows. A throttled connection (CR-011)
    // always has unread data.
    let _ = tokio::time::timeout(CLOSE_LINGER, async {
        while let Some(Ok(m)) = ws.recv().await {
            if matches!(m, Message::Close(_)) {
                break;
            }
        }
    })
    .await;
}

async fn error_close(mut ws: WebSocket, code: u16, err: &str, msg: &str) {
    let body = serde_json::json!({"type":"error","code":err,"message":msg,"fatal":true,"supported":SUPPORTED_PROTOCOLS});
    let _ = tokio::time::timeout(
        WRITE_TIMEOUT,
        ws.send(Message::Text(body.to_string().into())),
    )
    .await;
    let reason: &'static str = match code {
        4406 => "unsupported protocol",
        4429 => "too many clients",
        _ => "bad message",
    };
    close(ws, code, reason).await;
}

/// Run one client connection to completion.
pub async fn run(
    mut ws: WebSocket,
    hub: Arc<Hub>,
    role: Role,
    session: Option<TokenHash>,
    build_id: &'static str,
) {
    // 1. hello
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, ws.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) if t.len() <= MAX_CLIENT_MESSAGE => {
            serde_json::from_str::<Hello>(t.as_str()).ok()
        }
        _ => None,
    };
    let Some(hello) = hello.filter(|h| h.kind == "hello") else {
        return error_close(ws, 4400, "bad_message", "expected hello").await;
    };
    // Highest common version (ADR-0007 §1).
    let Some(protocol) = SUPPORTED_PROTOCOLS
        .iter()
        .copied()
        .find(|v| hello.protocols.contains(&u32::from(*v)))
    else {
        return error_close(
            ws,
            4406,
            "unsupported_protocol",
            "this server speaks protocols 2 and 1; reload the dashboard",
        )
        .await;
    };
    if hello.comparison.is_some() && protocol < 2 {
        return error_close(ws, 4400, "bad_message", "comparison needs protocol 2").await;
    }
    if (hello.positions.is_some() || hello.positions_hz.is_some()) && protocol < 2 {
        return error_close(ws, 4400, "bad_message", "positions need protocol 2").await;
    }
    let pos_hz = hello.positions_hz.unwrap_or(20);
    if crate::hub::pos_rate_index(pos_hz).is_none() {
        return error_close(ws, 4400, "bad_message", "positions_hz must be 10 or 20").await;
    }
    let positions = hello.positions.unwrap_or(false).then_some(pos_hz);
    let comparison = hello.comparison.unwrap_or(false);
    let rate = hello.rate_hz.unwrap_or(60);
    if !RATE_HZ.contains(&rate) || !valid_ids(&hello.channels, hub.limits.max_channels) {
        return error_close(ws, 4400, "bad_message", "invalid rate or channel list").await;
    }
    let mut welcome = serde_json::json!({
        "type": "welcome",
        "protocol": protocol,
        "build_id": build_id,
        "role": role,
        "rate_hz": rate,
        "heartbeat_ms": 1000,
        "limits": {
            "max_channels": hub.limits.max_channels,
            "max_points_per_block": K_PER_FRAME,
            "frame_queue": crate::hub::FRAME_SLOT,
            "reliable_queue": RELIABLE_QUEUE,
        },
    });
    if protocol >= 2 {
        welcome["comparison"] = serde_json::json!(comparison);
        welcome["limits"]["max_references"] = serde_json::json!(crate::comparison::MAX_SLOTS);
        welcome["limits"]["max_points_per_slot_block"] =
            serde_json::json!(crate::comparison::K_CMP);
        welcome["positions"] = serde_json::json!(positions);
        welcome["limits"]["max_vehicles"] =
            serde_json::json!(telemetry_track::position::MAX_VEHICLES);
    }
    let _ = PROTOCOL_VERSION;
    let handle = match hub.register(
        rate,
        role,
        session,
        hello.channels,
        Arc::from(welcome.to_string().as_str()),
        protocol,
        comparison,
        positions,
    ) {
        Ok(h) => h,
        Err(_) => {
            return error_close(
                ws,
                4429,
                "too_many_clients",
                "the server's client limit is reached",
            )
            .await;
        }
    };
    let id = handle.id;
    serve(ws, &hub, handle).await;
    hub.unregister(id);
}

async fn serve(mut ws: WebSocket, hub: &Arc<Hub>, mut h: ClientHandle) {
    let mut buf = Vec::with_capacity(16 * 1024);
    let max_ch = hub.limits.max_channels;
    let mut budget = Budget::new(tokio::time::Instant::now());
    // Set while the incoming budget is exhausted: reading is paused.
    let mut resume: Option<tokio::time::Instant> = None;
    loop {
        let code = h.slot.close.load(Ordering::SeqCst);
        if code != 0 {
            let reason = match code {
                4408 => "slow client, resync",
                4401 => "session ended",
                CLOSE_SHUTDOWN => "server shutdown",
                _ => "closed",
            };
            return close(ws, code, reason).await;
        }
        let reading = resume.is_none();
        // Outgoing work first (CR-011). It is produced only by the 60 Hz
        // tick and the bounded reliable queue, so it cannot starve reading;
        // the reverse order let a client that kept sending starve its own
        // writer until the reliable queue overflowed.
        tokio::select! {
            biased;
            msg = h.rx.recv() => {
                let Some(t) = msg else { return };
                if closing(&h) {
                    continue;
                }
                if !send(&mut ws, hub, Message::Text(Utf8Bytes::from(t.as_ref()))).await {
                    return;
                }
            }
            _ = h.slot.notify.notified() => {
                // Read the epoch before draining: a frame is sent only if
                // its epoch's state/schema was already drained before it.
                let epoch = hub.epoch();
                // Reliable messages first: they may announce a new epoch.
                while let Ok(t) = h.rx.try_recv() {
                    if closing(&h) {
                        break;
                    }
                    if !send(&mut ws, hub, Message::Text(Utf8Bytes::from(t.as_ref()))).await {
                        return;
                    }
                }
                let subs = hub.subscribed(h.id);
                while let Some(f) = h.slot.pop_frame() {
                    // A killed client (slow, revoked, shutdown) closes now
                    // instead of flushing its backlog first.
                    if closing(&h) {
                        break;
                    }
                    if f.epoch != epoch {
                        continue;
                    }
                    let n = encode_frame(&f, &subs, &mut buf);
                    debug_assert!(n <= MAX_MESSAGE);
                    // v2 telemetry frames: identical layout, version byte 2
                    buf[0] = h.protocol;
                    if !send(&mut ws, hub, Message::Binary(buf.clone().into())).await {
                        return;
                    }
                    h.slot.sent_frames.fetch_add(1, Ordering::Relaxed);
                }
                while let Some(f) = h.slot.pop_cmp_frame() {
                    if closing(&h) {
                        break;
                    }
                    if f.epoch != epoch {
                        continue;
                    }
                    let n = encode_cmp(&f, &mut buf);
                    debug_assert!(n <= MAX_MESSAGE);
                    if !send(&mut ws, hub, Message::Binary(buf.clone().into())).await {
                        return;
                    }
                    h.slot.sent_frames.fetch_add(1, Ordering::Relaxed);
                }
                if let Some(p) = h.slot.pop_pos() {
                    // positions of an older epoch are never sent after the
                    // new state (frame epoch at bytes 8..12)
                    let fe = p.get(8..12).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                    if !closing(&h) && fe == Some(epoch) {
                        if !send(&mut ws, hub, Message::Binary(p.to_vec().into())).await {
                            return;
                        }
                        h.slot.sent_frames.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            () = tokio::time::sleep_until(resume.unwrap_or_else(tokio::time::Instant::now)), if !reading => {
                resume = None;
            }
            incoming = ws.recv(), if reading => {
                let charge = match incoming {
                    Some(Ok(Message::Text(t))) => {
                        if t.len() > MAX_CLIENT_MESSAGE {
                            return close(ws, 4400, "bad message").await;
                        }
                        match serde_json::from_str::<ClientMsg>(t.as_str()) {
                            Ok(ClientMsg::Subscribe { channels, rate_hz, comparison, positions, positions_hz }) => {
                                let pos_bad = (positions.is_some() || positions_hz.is_some()) && h.protocol < 2
                                    || positions_hz.is_some_and(|p| crate::hub::pos_rate_index(p).is_none());
                                if !valid_ids(&channels, max_ch) || rate_hz.is_some_and(|r| !RATE_HZ.contains(&r)) || (comparison.is_some() && h.protocol < 2) || pos_bad {
                                    return close(ws, 4400, "bad message").await;
                                }
                                let optin = positions.map(|on| crate::hub::PosOptin { on, hz: positions_hz.unwrap_or(20) });
                                if hub.subscribe(h.id, channels, rate_hz, comparison, optin).is_err() {
                                    return close(ws, 4400, "bad message").await;
                                }
                                if let Some(r) = rate_hz {
                                    h.rate_hz = r;
                                }
                                cost(t.len(), true)
                            }
                            Ok(ClientMsg::Ping { nonce }) => {
                                let t2 = serde_json::json!({"type":"pong","nonce":nonce,"server_us":hub.now_us()});
                                hub.send_to(h.id, Arc::from(t2.to_string().as_str()));
                                cost(t.len(), false)
                            }
                            Err(_) => return close(ws, 4400, "bad message").await,
                        }
                    }
                    // Control frames are answered by the transport; they
                    // still count against the budget.
                    Some(Ok(Message::Ping(p) | Message::Pong(p))) => cost(p.len(), false),
                    Some(Ok(Message::Binary(_))) => return close(ws, 4400, "bad message").await,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                };
                let now = tokio::time::Instant::now();
                if let Some(at) = budget.charge(charge, now) {
                    hub.stats.incoming_throttled.fetch_add(1, Ordering::Relaxed);
                    resume = Some(at);
                }
            }
        }
    }
}

fn closing(h: &ClientHandle) -> bool {
    h.slot.close.load(Ordering::SeqCst) != 0
}

/// Send one message. A peer whose socket stays blocked for the write
/// timeout (`HubLimits::write_timeout`, 5 s by default) is a slow client that
/// the reliable queue did not catch (the kernel buffers absorbed the
/// backlog). It is dropped without a close frame, since none could be
/// written, and counted in `write_timeouts`.
async fn send(ws: &mut WebSocket, hub: &Hub, m: Message) -> bool {
    match tokio::time::timeout(hub.limits.write_timeout, ws.send(m)).await {
        Ok(Ok(())) => true,
        Ok(Err(_)) => false,
        Err(_) => {
            hub.stats.write_timeouts.fetch_add(1, Ordering::Relaxed);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_cost() {
        assert_eq!(cost(30, false), 1.0);
        assert_eq!(cost(30, true), COST_SUBSCRIBE);
        assert_eq!(cost(4096, false), 1.0);
        assert_eq!(cost(4097, false), 2.0);
        assert_eq!(cost(MAX_CLIENT_MESSAGE, true), 16.0);
    }

    #[test]
    fn budget_bounds_sustained_rate() {
        let t0 = tokio::time::Instant::now();
        let mut b = Budget::new(t0);
        // The burst passes without a pause ...
        for _ in 0..32 {
            assert!(b.charge(1.0, t0).is_none());
        }
        // ... the next message pauses reading for exactly one token's time.
        let at = b.charge(1.0, t0).expect("exhausted");
        assert_eq!(at - t0, Duration::from_secs_f64(1.0 / IN_RATE));
        // Simulate a client that sends as fast as it is allowed to for 10 s:
        // it is admitted IN_BURST + 10 s * IN_RATE tokens, no more.
        let mut b = Budget::new(t0);
        let mut now = t0;
        let mut n = 0u32;
        while now < t0 + Duration::from_secs(10) {
            n += 1;
            if let Some(at) = b.charge(1.0, now) {
                now = at;
            }
        }
        let bound = IN_BURST + 10.0 * IN_RATE;
        assert!(f64::from(n) <= bound + 1.0, "{n} > {bound}");
        assert!(f64::from(n) >= bound - 1.0, "{n} < {bound}");
        // Idle time refills only up to the burst.
        let mut b = Budget::new(t0);
        let later = t0 + Duration::from_secs(3600);
        for _ in 0..32 {
            assert!(b.charge(1.0, later).is_none());
        }
        assert!(b.charge(1.0, later).is_some());
    }
}
