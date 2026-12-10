//! WebSocket client task: handshake, subscription, reliable-first writer
//! (`docs/PROTOCOL-002.md` §2).

use crate::auth::{Role, TokenHash};
use crate::hub::{CLOSE_SHUTDOWN, ClientHandle, Hub, RATE_HZ, RELIABLE_QUEUE};
use crate::protocol::{K_PER_FRAME, MAX_MESSAGE, PROTOCOL_VERSION, encode_frame};
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket};
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub const MAX_CLIENT_MESSAGE: usize = 64 * 1024;
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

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
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientMsg {
    Subscribe {
        #[serde(default)]
        channels: Option<Vec<String>>,
        #[serde(default)]
        rate_hz: Option<u16>,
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

async fn close(mut ws: WebSocket, code: u16, reason: &'static str) {
    let _ = tokio::time::timeout(
        WRITE_TIMEOUT,
        ws.send(Message::Close(Some(CloseFrame {
            code,
            reason: Utf8Bytes::from_static(reason),
        }))),
    )
    .await;
}

async fn error_close(mut ws: WebSocket, code: u16, err: &str, msg: &str) {
    let body = serde_json::json!({"type":"error","code":err,"message":msg,"fatal":true,"supported":[PROTOCOL_VERSION]});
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
    if !hello.protocols.contains(&u32::from(PROTOCOL_VERSION)) {
        return error_close(
            ws,
            4406,
            "unsupported_protocol",
            "this server speaks protocol 1; reload the dashboard",
        )
        .await;
    }
    let rate = hello.rate_hz.unwrap_or(60);
    if !RATE_HZ.contains(&rate) || !valid_ids(&hello.channels, hub.limits.max_channels) {
        return error_close(ws, 4400, "bad_message", "invalid rate or channel list").await;
    }
    let welcome = serde_json::json!({
        "type": "welcome",
        "protocol": PROTOCOL_VERSION,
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
    let handle = match hub.register(
        rate,
        role,
        session,
        hello.channels,
        Arc::from(welcome.to_string().as_str()),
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
        tokio::select! {
            biased;
            incoming = ws.recv() => {
                match incoming {
                    Some(Ok(Message::Text(t))) => {
                        if t.len() > MAX_CLIENT_MESSAGE {
                            return close(ws, 4400, "bad message").await;
                        }
                        match serde_json::from_str::<ClientMsg>(t.as_str()) {
                            Ok(ClientMsg::Subscribe { channels, rate_hz }) => {
                                if !valid_ids(&channels, max_ch) || rate_hz.is_some_and(|r| !RATE_HZ.contains(&r)) {
                                    return close(ws, 4400, "bad message").await;
                                }
                                if hub.subscribe(h.id, channels, rate_hz).is_err() {
                                    return close(ws, 4400, "bad message").await;
                                }
                                if let Some(r) = rate_hz {
                                    h.rate_hz = r;
                                }
                            }
                            Ok(ClientMsg::Ping { nonce }) => {
                                let t = serde_json::json!({"type":"pong","nonce":nonce,"server_us":hub.now_us()});
                                hub.send_to(h.id, Arc::from(t.to_string().as_str()));
                            }
                            Err(_) => return close(ws, 4400, "bad message").await,
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Binary(_))) => return close(ws, 4400, "bad message").await,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                }
            }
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
                    if !send(&mut ws, hub, Message::Binary(buf.clone().into())).await {
                        return;
                    }
                    h.slot.sent_frames.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}

fn closing(h: &ClientHandle) -> bool {
    h.slot.close.load(Ordering::SeqCst) != 0
}

/// Send one message. A peer whose socket stays blocked for `WRITE_TIMEOUT`
/// is a slow client that the reliable queue did not catch (the kernel
/// buffers absorbed the backlog). It is dropped without a close frame, since
/// none could be written, and counted in `write_timeouts`.
async fn send(ws: &mut WebSocket, hub: &Hub, m: Message) -> bool {
    match tokio::time::timeout(WRITE_TIMEOUT, ws.send(m)).await {
        Ok(Ok(())) => true,
        Ok(Err(_)) => false,
        Err(_) => {
            hub.stats.write_timeouts.fetch_add(1, Ordering::Relaxed);
            false
        }
    }
}
