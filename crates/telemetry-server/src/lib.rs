//! SPEC-002 telemetry server: HTTP + WebSocket on one port, a shared replay
//! hub with bounded per-client fan-out, local/LAN security and the embedded
//! dashboard. Design: ADR-0004; wire format: `docs/PROTOCOL-002.md`.
//!
//! The server only reads the store (read-only handles, no write lock), plays
//! at most one replay, and never claims a live simulator source.

pub mod admin;
mod api2;
pub mod assets;
pub mod auth;
pub mod catalog;
pub mod cmpworker;
pub mod comparison;
pub mod config;
pub mod diag;
mod http;
pub mod hub;
pub mod memory;
mod net;
pub mod protocol;
pub mod roles;
pub mod track;
mod ws;

pub use config::{AddrClass, ConfigError, HostPolicy, ServeConfig, TlsFiles};
/// Incoming-message budget per WebSocket connection (tokens, tokens/s).
pub use ws::{IN_BURST, IN_RATE};

use auth::{Auth, PairingCodes};
use catalog::Catalog;
use hub::{Hub, HubLimits};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use telemetry_storage::StoreError;
use tokio::net::TcpListener;

/// Startup failures (the CLI maps these to exit code 2).
#[derive(Debug)]
pub enum ServeError {
    Config(ConfigError),
    NoStore,
    Store(String),
    Tls(String),
    Bind(std::io::Error),
    Startup(String),
}

impl std::fmt::Display for ServeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServeError::Config(e) => write!(f, "{e}"),
            ServeError::NoStore => f.write_str(
                "no telemetry store found; import a recording first (`simtel import FILE.ld`) or pass --store",
            ),
            ServeError::Store(e) => write!(f, "cannot open store: {e}"),
            ServeError::Tls(e) => write!(f, "TLS: {e}"),
            ServeError::Bind(e) => write!(f, "cannot bind: {e}"),
            ServeError::Startup(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ServeError {}

/// What happened at shutdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShutdownReport {
    /// The replay engine and pump stopped within the bound.
    pub replay_stopped: bool,
    /// WebSocket clients still registered after the drain deadline.
    pub clients_left: usize,
}

/// A bound, ready-to-run server.
/// The loopback admin listener of PIN mode (ADR-0009 §4).
struct AdminEndpoint {
    listener: TcpListener,
    admin: Arc<admin::Admin>,
    file: std::path::PathBuf,
    token: String,
}

pub struct Server {
    listener: TcpListener,
    app: Arc<http::App>,
    tls: Option<tokio_rustls::TlsAcceptor>,
    codes: PairingCodes,
    admin: Option<AdminEndpoint>,
    warnings: Vec<String>,
    max_connections: usize,
    socket_send_buffer: Option<usize>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("addr", &self.local_addr())
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Validate, open the store read-only, bind the port and apply
    /// `--session/--autoplay`. Must run inside a Tokio runtime.
    pub async fn bind(cfg: ServeConfig) -> Result<Server, ServeError> {
        config::validate(&cfg).map_err(ServeError::Config)?;
        let catalog = match Catalog::open(&cfg.store) {
            Ok(c) => Arc::new(c),
            Err(StoreError::NoStore(_)) => return Err(ServeError::NoStore),
            Err(e) => return Err(ServeError::Store(e.to_string())),
        };
        let tls = match &cfg.tls {
            Some(t) => Some(net::tls_acceptor(&t.cert, &t.key).map_err(ServeError::Tls)?),
            None => None,
        };
        let mode = config::pairing_mode(&cfg);
        let (auth, codes) =
            Auth::with_pairing(cfg.lan, cfg.browser_control, mode, cfg.pairing_window)
                .map_err(|_| ServeError::Startup("OS random source unavailable".into()))?;
        let auth = Arc::new(auth);
        let hub = Hub::new(
            catalog.clone(),
            auth.clone(),
            HubLimits {
                max_clients: cfg.max_clients,
                max_channels: cfg.max_channels,
                max_session_samples: cfg.max_session_samples,
                write_timeout: cfg.write_timeout,
                synthetic_field: cfg.synthetic_field,
            },
        );
        hub.set_initial_speed(cfg.initial_speed);
        let listener = TcpListener::bind(cfg.bind)
            .await
            .map_err(ServeError::Bind)?;
        let port = listener.local_addr().map_err(ServeError::Bind)?.port();
        let policy = HostPolicy::new(&cfg, port);
        let mut warnings = Vec::new();
        if cfg.lan && cfg.tls.is_none() {
            warnings.push(
                "LAN mode over plain HTTP: PINs, pairing codes, session cookies and telemetry are NOT encrypted. \
                 Use only on a trusted home network, or configure --tls-cert/--tls-key."
                    .into(),
            );
        }
        if matches!(
            config::classify(cfg.bind.ip()),
            config::AddrClass::Public | config::AddrClass::Shared | config::AddrClass::LinkLocal
        ) {
            warnings.push(format!(
                "listening on non-private address {} (--allow-non-private-bind); make sure a firewall \
                 restricts who can reach this port",
                cfg.bind.ip()
            ));
        }
        if cfg.bind.ip().is_unspecified() {
            warnings.push(
                "listening on ALL interfaces (--allow-wildcard-bind); only the --allowed-host names are accepted"
                    .into(),
            );
        }
        // PIN mode: local rearming through a loopback admin listener
        let mut admin = None;
        if mode == auth::PairingMode::Pin && cfg.local_admin && (cfg.lan || cfg.browser_control) {
            let started = async {
                let l = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                    .await
                    .ok()?;
                let addr = l.local_addr().ok()?;
                let (a, token) = admin::Admin::new(auth.clone(), addr)?;
                let f = admin::AdminFile {
                    format: admin::ADMIN_FORMAT.into(),
                    addr: addr.to_string(),
                    token: token.clone(),
                    pid: std::process::id(),
                };
                let file = admin::write_file(&cfg.store, &f).ok()?;
                Some(AdminEndpoint {
                    listener: l,
                    admin: a,
                    file,
                    token,
                })
            };
            match started.await {
                Some(e) => admin = Some(e),
                None => warnings.push(
                    "local pairing rearm unavailable (cannot create the owner-only admin file in the \
                     store); use the server terminal to start pairing again"
                        .into(),
                ),
            }
        }
        if let Some(id) = &cfg.initial_session {
            hub.startup_select(id, cfg.autoplay)
                .await
                .map_err(ServeError::Startup)?;
        }
        let app = Arc::new(http::App {
            hub,
            auth,
            catalog,
            policy,
            tls: cfg.tls.is_some(),
            lan: cfg.lan,
            max_clients: cfg.max_clients,
            cookie: http::cookie_name_for(cfg.tls.is_some(), port),
            v2: Default::default(),
        });
        Ok(Server {
            listener,
            app,
            tls,
            codes,
            admin,
            warnings,
            max_connections: cfg.max_connections,
            socket_send_buffer: cfg.socket_send_buffer,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.listener
            .local_addr()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], 0)))
    }

    pub fn urls(&self) -> Vec<String> {
        self.app.policy.urls()
    }

    /// Codes to show once on the server's own terminal.
    pub fn pairing_codes(&self) -> &PairingCodes {
        &self.codes
    }

    /// The auth state (pairing status, rearm from the server terminal).
    pub fn auth(&self) -> Arc<Auth> {
        self.app.auth.clone()
    }

    /// Where the local admin file was written (PIN mode).
    pub fn admin_file(&self) -> Option<&std::path::Path> {
        self.admin.as_ref().map(|a| a.file.as_path())
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn hub(&self) -> Arc<Hub> {
        self.app.hub.clone()
    }

    /// Attach the live source before [`Server::run`] (ADR-0014). The
    /// server then serves that source instead of stored replays.
    pub fn attach_live(
        &self,
        src: Box<dyn telemetry_core::source::LiveSource>,
    ) -> Result<(), ServeError> {
        self.app
            .hub
            .attach_live(src)
            .map_err(|e| ServeError::Startup(format!("cannot attach the live source: {e}")))
    }

    /// Whether the binary embeds the dashboard build.
    pub fn has_dashboard() -> bool {
        assets::HAS_WEB
    }

    /// Serve until `shutdown` resolves; then stop the replay (out of band),
    /// close WebSockets and drain connections, each with a bounded wait.
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> ShutdownReport {
        let hub = self.app.hub.clone();
        let ticker_hub = hub.clone();
        let ticker = tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_nanos(1_000_000_000 / 60));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut n: u64 = 0;
            loop {
                iv.tick().await;
                n = n.wrapping_add(1);
                ticker_hub.tick(n);
            }
        });
        let router = http::router(self.app.clone());
        let (admin_stop, admin_rx) = tokio::sync::watch::channel(false);
        let mut admin_file = None;
        let admin_join = match self.admin {
            Some(a) => {
                admin_file = Some((a.file.clone(), a.token.clone()));
                let mut rx = admin_rx.clone();
                Some(tokio::spawn(net::serve(
                    a.listener,
                    admin::router(a.admin),
                    None,
                    8,
                    None,
                    async move {
                        let _ = rx.changed().await;
                    },
                )))
            }
            None => None,
        };
        net::serve(
            self.listener,
            router,
            self.tls,
            self.max_connections,
            self.socket_send_buffer,
            shutdown,
        )
        .await;
        let _ = admin_stop.send(true);
        if let Some(j) = admin_join {
            let _ = tokio::time::timeout(Duration::from_secs(2), j).await;
        }
        if let Some((f, t)) = admin_file {
            admin::remove_file(&f, &t);
        }
        let replay_stopped = hub.shutdown().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while hub.client_count() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        ticker.abort();
        ShutdownReport {
            replay_stopped,
            clients_left: hub.client_count(),
        }
    }
}
