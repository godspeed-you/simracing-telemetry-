//! Accept loop: connection cap, header-read timeout, optional TLS and
//! graceful shutdown (ADR-0004 §1).

use crate::http::PeerAddr;
use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tower::ServiceExt;

pub const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Concurrent connections per non-loopback peer address. A browser needs a
/// few HTTP connections plus one WebSocket; one LAN host must not be able to
/// take every slot (`--max-connections`).
pub const MAX_CONNECTIONS_PER_IP: usize = 16;

/// Per-IP connection counts; the entry is released when the guard drops.
#[derive(Default)]
struct PerIp(std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>);

struct IpGuard(Arc<PerIp>, std::net::IpAddr);

impl Drop for IpGuard {
    fn drop(&mut self) {
        let mut m = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

impl PerIp {
    /// Loopback peers (the owner's own machine) are not limited per IP.
    fn admit(self: &Arc<Self>, ip: std::net::IpAddr) -> Option<Option<IpGuard>> {
        if ip.is_loopback() || ip.to_canonical().is_loopback() {
            return Some(None);
        }
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(ip).or_insert(0);
        if *n >= MAX_CONNECTIONS_PER_IP {
            return None;
        }
        *n += 1;
        Some(Some(IpGuard(self.clone(), ip)))
    }
}

/// Load a PEM certificate chain and key into a rustls acceptor.
pub fn tls_acceptor(
    cert: &std::path::Path,
    key: &std::path::Path,
) -> Result<tokio_rustls::TlsAcceptor, String> {
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| format!("cannot read certificate file: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("invalid certificate PEM: {e}"))?;
    if certs.is_empty() {
        return Err("certificate file contains no certificate".into());
    }
    let key =
        PrivateKeyDer::from_pem_file(key).map_err(|e| format!("cannot read private key: {e}"))?;
    // ring provider: classical X25519/ECDHE key exchange (no post-quantum
    // hybrid, which rustls only offers through aws-lc-rs; see ADR-0004).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("TLS certificate/key rejected: {e}"))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(cfg)))
}

/// Serve until `shutdown` resolves, then drain HTTP connections for at most
/// [`DRAIN_TIMEOUT`]. WebSockets are closed by the hub.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    tls: Option<tokio_rustls::TlsAcceptor>,
    max_connections: usize,
    send_buffer: Option<usize>,
    shutdown: impl Future<Output = ()>,
) {
    let sem = Arc::new(Semaphore::new(max_connections));
    let per_ip = Arc::new(PerIp::default());
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::pin!(shutdown);
    loop {
        let permit = tokio::select! {
            p = sem.clone().acquire_owned() => match p { Ok(p) => p, Err(_) => break },
            _ = &mut shutdown => break,
        };
        let (tcp, peer) = tokio::select! {
            r = listener.accept() => match r {
                Ok(x) => x,
                Err(_) => {
                    // e.g. EMFILE: back off instead of spinning.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            _ = &mut shutdown => break,
        };
        let Some(ip_guard) = per_ip.admit(peer.ip()) else {
            // Over the per-IP cap: refuse by closing immediately.
            drop(tcp);
            continue;
        };
        let _ = tcp.set_nodelay(true);
        if let Some(n) = send_buffer {
            // Test hook (`ServeConfig::socket_send_buffer`); best effort.
            let _ = socket2::SockRef::from(&tcp).set_send_buffer_size(n);
        }
        let svc = app
            .clone()
            .map_request(move |mut r: hyper::Request<Incoming>| {
                r.extensions_mut().insert(PeerAddr(peer));
                r
            });
        let svc = TowerToHyperService::new(svc);
        let tls = tls.clone();
        let mut stop = stop_rx.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ip = ip_guard;
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .max_buf_size(64 * 1024);
            match tls {
                Some(acc) => {
                    let Ok(Ok(stream)) =
                        tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acc.accept(tcp)).await
                    else {
                        return;
                    };
                    let conn = builder
                        .serve_connection(TokioIo::new(stream), svc)
                        .with_upgrades();
                    tokio::pin!(conn);
                    tokio::select! {
                        _ = conn.as_mut() => {}
                        _ = stop.changed() => {
                            conn.as_mut().graceful_shutdown();
                            let _ = conn.await;
                        }
                    }
                }
                None => {
                    let conn = builder
                        .serve_connection(TokioIo::new(tcp), svc)
                        .with_upgrades();
                    tokio::pin!(conn);
                    tokio::select! {
                        _ = conn.as_mut() => {}
                        _ = stop.changed() => {
                            conn.as_mut().graceful_shutdown();
                            let _ = conn.await;
                        }
                    }
                }
            }
        });
    }
    drop(listener);
    let _ = stop_tx.send(true);
    // Every connection task holds a permit; all permits back = drained.
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, sem.acquire_many(max_connections as u32)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    #[test]
    fn per_ip_connection_cap_applies_to_lan_peers_only() {
        let t = Arc::new(PerIp::default());
        let lan: IpAddr = "192.168.1.30".parse().unwrap();
        let mut held: Vec<_> = (0..MAX_CONNECTIONS_PER_IP)
            .map(|_| t.admit(lan).expect("under cap"))
            .collect();
        assert!(t.admit(lan).is_none(), "cap reached");
        // Another LAN host is unaffected.
        assert!(t.admit("192.168.1.31".parse().unwrap()).is_some());
        // Releasing one connection frees a slot; releasing all clears the entry.
        held.pop();
        assert!(t.admit(lan).is_some());
        held.clear();
        assert!(!t.0.lock().unwrap().contains_key(&lan));
        // Loopback (the owner's machine, also v4-mapped) is not limited per IP.
        for ip in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let ip: IpAddr = ip.parse().unwrap();
            for _ in 0..(MAX_CONNECTIONS_PER_IP * 2) {
                assert!(matches!(t.admit(ip), Some(None)));
            }
        }
    }
}
