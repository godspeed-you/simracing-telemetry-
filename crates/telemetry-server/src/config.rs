//! Server configuration and the Host/Origin policy derived from it
//! (SPEC-002 §5, ADR-0004 §4).

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

/// Display rates a client may request.
pub const RATES_HZ: [u16; 2] = [60, 30];
/// Replay speeds offered to browsers (SPEC-002 F203).
pub const SPEEDS: [f64; 6] = [0.25, 0.5, 1.0, 2.0, 5.0, 10.0];

/// PEM certificate chain and private key for built-in TLS.
#[derive(Clone, Debug)]
pub struct TlsFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
}

/// Everything `simtel serve` can configure.
#[derive(Clone, Debug)]
pub struct ServeConfig {
    pub bind: SocketAddr,
    /// Explicit LAN mode: non-loopback bind, pairing required.
    pub lan: bool,
    /// Permit `0.0.0.0` / `::` (LAN mode only, needs `allowed_hosts`).
    pub allow_wildcard_bind: bool,
    /// Additional `host[:port]` names accepted in `Host`/`Origin`.
    pub allowed_hosts: Vec<String>,
    /// Allow replay commands from browsers holding the operator role.
    pub browser_control: bool,
    pub store: PathBuf,
    pub max_clients: usize,
    pub max_channels: usize,
    pub max_connections: usize,
    pub max_session_samples: u64,
    pub tls: Option<TlsFiles>,
    /// Session selected at startup (in-process owner control).
    pub initial_session: Option<String>,
    pub autoplay: bool,
    pub initial_speed: f64,
}

impl ServeConfig {
    pub fn new(store: PathBuf) -> Self {
        ServeConfig {
            bind: SocketAddr::from(([127, 0, 0, 1], 8080)),
            lan: false,
            allow_wildcard_bind: false,
            allowed_hosts: Vec::new(),
            browser_control: false,
            store,
            max_clients: 8,
            max_channels: 256,
            max_connections: 64,
            max_session_samples: 200_000_000,
            tls: None,
            initial_session: None,
            autoplay: false,
            initial_speed: 1.0,
        }
    }
}

/// Configuration errors (reported by the CLI with exit code 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    NonLoopbackWithoutLan(IpAddr),
    LanOnLoopback,
    WildcardNotAllowed,
    WildcardNeedsAllowedHosts,
    BadAllowedHost(String),
    Limit(&'static str),
    BadSpeed,
    AutoplayWithoutSession,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::NonLoopbackWithoutLan(ip) => write!(
                f,
                "binding to non-loopback address {ip} requires --lan (explicit LAN mode with pairing)"
            ),
            ConfigError::LanOnLoopback => f.write_str(
                "--lan needs a LAN interface address in --bind (e.g. --bind 192.168.1.20:8080); loopback is local mode",
            ),
            ConfigError::WildcardNotAllowed => f.write_str(
                "binding to all interfaces is refused; give a specific LAN address or add --allow-wildcard-bind with --allowed-host",
            ),
            ConfigError::WildcardNeedsAllowedHosts => {
                f.write_str("--allow-wildcard-bind requires at least one --allowed-host")
            }
            ConfigError::BadAllowedHost(h) => write!(
                f,
                "invalid --allowed-host {h:?}: use a host name, IPv4 address or [IPv6] address, optionally with :port"
            ),
            ConfigError::Limit(what) => write!(f, "{what} is out of range"),
            ConfigError::BadSpeed => f.write_str("--speed must be one of 0.25, 0.5, 1, 2, 5, 10"),
            ConfigError::AutoplayWithoutSession => f.write_str("--autoplay requires --session"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Validate everything that does not depend on the actual bound port.
pub fn validate(cfg: &ServeConfig) -> Result<(), ConfigError> {
    let ip = cfg.bind.ip();
    if !cfg.lan {
        if !ip.is_loopback() {
            return Err(ConfigError::NonLoopbackWithoutLan(ip));
        }
    } else {
        if ip.is_loopback() {
            return Err(ConfigError::LanOnLoopback);
        }
        if ip.is_unspecified() {
            if !cfg.allow_wildcard_bind {
                return Err(ConfigError::WildcardNotAllowed);
            }
            if cfg.allowed_hosts.is_empty() {
                return Err(ConfigError::WildcardNeedsAllowedHosts);
            }
        }
    }
    if cfg.allow_wildcard_bind && !cfg.lan {
        return Err(ConfigError::WildcardNotAllowed);
    }
    for h in &cfg.allowed_hosts {
        parse_allowed_host(h).ok_or_else(|| ConfigError::BadAllowedHost(h.clone()))?;
    }
    if !(1..=64).contains(&cfg.max_clients) {
        return Err(ConfigError::Limit("--max-clients (1..=64)"));
    }
    if !(1..=256).contains(&cfg.max_channels) {
        return Err(ConfigError::Limit("--max-channels (1..=256)"));
    }
    if !(4..=1024).contains(&cfg.max_connections) {
        return Err(ConfigError::Limit("--max-connections (4..=1024)"));
    }
    if !(1..=1_000_000_000).contains(&cfg.max_session_samples) {
        return Err(ConfigError::Limit("--max-session-samples (1..=1000000000)"));
    }
    if !SPEEDS.contains(&cfg.initial_speed) {
        return Err(ConfigError::BadSpeed);
    }
    if cfg.autoplay && cfg.initial_session.is_none() {
        return Err(ConfigError::AutoplayWithoutSession);
    }
    Ok(())
}

/// `(host, port)` of an `--allowed-host` value; host lower-cased, IPv6 in brackets.
fn parse_allowed_host(s: &str) -> Option<(String, Option<u16>)> {
    let s = s.trim();
    if s.is_empty() || s.len() > 253 {
        return None;
    }
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let end = rest.find(']')?;
        let ip: std::net::Ipv6Addr = rest[..end].parse().ok()?;
        let after = &rest[end + 1..];
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().ok().filter(|&p| p != 0)?),
            None if after.is_empty() => None,
            None => return None,
        };
        (format!("[{ip}]"), port)
    } else {
        let (h, p) = match s.rsplit_once(':') {
            Some((h, p)) => (h, Some(p.parse::<u16>().ok().filter(|&p| p != 0)?)),
            None => (s, None),
        };
        let ok = !h.is_empty()
            && h.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && !label.starts_with('-')
                    && !label.ends_with('-')
            });
        if !ok {
            return None;
        }
        (h.to_ascii_lowercase(), p)
    };
    Some((host, port))
}

/// Exact `Host` and `Origin` values accepted by the server.
#[derive(Clone, Debug)]
pub struct HostPolicy {
    hosts: BTreeSet<String>,
    origins: BTreeSet<String>,
    pub scheme: &'static str,
}

impl HostPolicy {
    /// Build from a validated config and the port actually bound.
    pub fn new(cfg: &ServeConfig, port: u16) -> Self {
        let tls = cfg.tls.is_some();
        let scheme = if tls { "https" } else { "http" };
        let default_port = if tls { 443 } else { 80 };
        let mut names: Vec<(String, u16)> = Vec::new();
        let ip = cfg.bind.ip();
        if !ip.is_unspecified() {
            let h = match ip {
                IpAddr::V4(v4) => v4.to_string(),
                IpAddr::V6(v6) => format!("[{v6}]"),
            };
            names.push((h, port));
        }
        if ip == IpAddr::from([127, 0, 0, 1]) || ip == IpAddr::from(std::net::Ipv6Addr::LOCALHOST) {
            names.push(("localhost".into(), port));
        }
        for h in &cfg.allowed_hosts {
            if let Some((host, p)) = parse_allowed_host(h) {
                names.push((host, p.unwrap_or(port)));
            }
        }
        let mut hosts = BTreeSet::new();
        let mut origins = BTreeSet::new();
        for (h, p) in names {
            hosts.insert(format!("{h}:{p}"));
            origins.insert(format!("{scheme}://{h}:{p}"));
            if p == default_port {
                // Browsers omit the default port in both headers.
                hosts.insert(h.clone());
                origins.insert(format!("{scheme}://{h}"));
            }
        }
        HostPolicy {
            hosts,
            origins,
            scheme,
        }
    }

    /// Exact, case-insensitive match of the `Host` header value.
    pub fn host_allowed(&self, host: &str) -> bool {
        self.hosts.contains(&host.to_ascii_lowercase())
    }

    /// Exact match of the `Origin` header value (scheme, host and port).
    pub fn origin_allowed(&self, origin: &str) -> bool {
        self.origins.contains(&origin.to_ascii_lowercase())
    }

    /// URLs to print at startup.
    pub fn urls(&self) -> Vec<String> {
        self.origins.iter().map(|o| format!("{o}/")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(bind: &str) -> ServeConfig {
        let mut c = ServeConfig::new(PathBuf::from("/tmp/none"));
        c.bind = bind.parse().unwrap();
        c
    }

    #[test]
    fn default_is_loopback_local_mode() {
        let c = ServeConfig::new(PathBuf::from("x"));
        assert!(c.bind.ip().is_loopback());
        assert!(!c.lan && !c.browser_control);
        assert_eq!(c.bind.port(), 8080);
        validate(&c).unwrap();
    }

    #[test]
    fn lan_rules() {
        assert_eq!(
            validate(&cfg("192.168.1.5:8080")),
            Err(ConfigError::NonLoopbackWithoutLan(
                "192.168.1.5".parse().unwrap()
            ))
        );
        let mut c = cfg("0.0.0.0:8080");
        c.lan = true;
        assert_eq!(validate(&c), Err(ConfigError::WildcardNotAllowed));
        c.allow_wildcard_bind = true;
        assert_eq!(validate(&c), Err(ConfigError::WildcardNeedsAllowedHosts));
        c.allowed_hosts.push("rig.local".into());
        validate(&c).unwrap();
        let mut c = cfg("127.0.0.1:8080");
        c.lan = true;
        assert_eq!(validate(&c), Err(ConfigError::LanOnLoopback));
        let mut c = cfg("127.0.0.1:8080");
        c.allow_wildcard_bind = true;
        assert_eq!(validate(&c), Err(ConfigError::WildcardNotAllowed));
    }

    #[test]
    fn allowed_host_syntax() {
        for good in [
            "rig.local",
            "Rig.Local:9000",
            "10.0.0.2",
            "[fe80::1]:8080",
            "[::1]",
        ] {
            assert!(parse_allowed_host(good).is_some(), "{good}");
        }
        for bad in [
            "", "a b", "http://x", "x:0", "x:99999", "-x", "x/y", "[zz]", "[::1]x", "x..y",
        ] {
            assert!(parse_allowed_host(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn host_policy_is_exact() {
        let c = cfg("127.0.0.1:0");
        let p = HostPolicy::new(&c, 4321);
        assert!(p.host_allowed("127.0.0.1:4321"));
        assert!(p.host_allowed("LOCALHOST:4321"));
        assert!(!p.host_allowed("127.0.0.1"));
        assert!(!p.host_allowed("127.0.0.1:4322"));
        assert!(!p.host_allowed("evil.example:4321"));
        assert!(p.origin_allowed("http://localhost:4321"));
        assert!(!p.origin_allowed("https://localhost:4321"));
        assert!(!p.origin_allowed("http://localhost:4321/"));
        assert!(!p.origin_allowed("null"));
        let mut c = cfg("192.168.1.5:80");
        c.lan = true;
        c.allowed_hosts.push("rig.local".into());
        let p = HostPolicy::new(&c, 80);
        assert!(p.host_allowed("192.168.1.5"));
        assert!(p.host_allowed("rig.local:80"));
        assert!(p.origin_allowed("http://rig.local"));
        assert!(!p.host_allowed("localhost:80"));
    }
}
