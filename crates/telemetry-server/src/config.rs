//! Server configuration and the Host/Origin policy derived from it
//! (SPEC-002 §5, ADR-0004 §4).

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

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
    /// Permit a LAN-mode bind to a unicast address that is not a private
    /// LAN address (public, shared/CGNAT or link-local; see [`classify`]).
    pub allow_non_private_bind: bool,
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
    /// How long one WebSocket write may block before the client is dropped
    /// and counted in `write_timeouts` (default 5 s; not on the CLI).
    #[doc(hidden)]
    pub write_timeout: Duration,
    /// Per-connection `SO_SNDBUF` request; `None` keeps the OS default.
    /// A test hook that bounds kernel buffering (not on the CLI).
    #[doc(hidden)]
    pub socket_send_buffer: Option<usize>,
    /// Pairing mode (ADR-0009); `None`: PINs for loopback and private LAN
    /// binds, high-entropy codes for wildcard and non-private binds.
    pub pairing: Option<crate::auth::PairingMode>,
    /// How long a set of PINs is valid (1..=30 min).
    pub pairing_window: Duration,
    /// PIN mode: a loopback admin listener for local rearming, announced in
    /// `<store>/serve-admin.json` (owner-only file).
    pub local_admin: bool,
    /// Total vehicles of the synthetic test field on synthetic sessions with
    /// synthetic geometry (development and benchmarks; 0 = off, max 60).
    pub synthetic_field: usize,
}

/// The pairing mode in effect for `cfg` (ADR-0009 §1).
pub fn pairing_mode(cfg: &ServeConfig) -> crate::auth::PairingMode {
    use crate::auth::PairingMode;
    cfg.pairing.unwrap_or(if pin_allowed(cfg) {
        PairingMode::Pin
    } else {
        PairingMode::Code
    })
}

/// PINs are for loopback and private LAN binds only.
fn pin_allowed(cfg: &ServeConfig) -> bool {
    matches!(
        classify(cfg.bind.ip()),
        AddrClass::Loopback | AddrClass::Private
    )
}

impl ServeConfig {
    pub fn new(store: PathBuf) -> Self {
        ServeConfig {
            bind: SocketAddr::from(([127, 0, 0, 1], 8080)),
            lan: false,
            allow_wildcard_bind: false,
            allow_non_private_bind: false,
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
            write_timeout: Duration::from_secs(5),
            socket_send_buffer: None,
            pairing: None,
            pairing_window: crate::auth::PIN_WINDOW_DEFAULT,
            local_admin: true,
            synthetic_field: 0,
        }
    }
}

/// Configuration errors (reported by the CLI with exit code 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    NonLoopbackWithoutLan(IpAddr),
    LanOnLoopback,
    /// LAN mode on a unicast address outside the private ranges without
    /// `--allow-non-private-bind`.
    NonPrivateBind(IpAddr, AddrClass),
    /// Addresses that are never a valid listen address for this server.
    UnusableBind(IpAddr, AddrClass),
    NonPrivateOverrideWithoutLan,
    WildcardNotAllowed,
    WildcardNeedsAllowedHosts,
    BadAllowedHost(String),
    Limit(&'static str),
    BadSpeed,
    AutoplayWithoutSession,
    /// `--pairing pin` on a wildcard or non-private bind.
    PinNeedsPrivateBind,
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
            ConfigError::NonPrivateBind(ip, class) => write!(
                f,
                "{ip} is a {} address, not a private LAN address (RFC 1918 IPv4 or fc00::/7 IPv6); \
                 binding to it can expose the server beyond the home network. \
                 Add --allow-non-private-bind only if that is intended and a firewall restricts access",
                class.describe()
            ),
            ConfigError::UnusableBind(ip, class) => write!(
                f,
                "{ip} is a {} address and cannot be used as a listen address{}",
                class.describe(),
                if *class == AddrClass::Ipv4Mapped {
                    "; use the plain IPv4 form"
                } else {
                    ""
                }
            ),
            ConfigError::NonPrivateOverrideWithoutLan => {
                f.write_str("--allow-non-private-bind is only meaningful together with --lan")
            }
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
            ConfigError::PinNeedsPrivateBind => f.write_str(
                "four-digit PIN pairing is only for loopback and private LAN addresses; \
                 wildcard and non-private binds need --pairing code (high-entropy codes)",
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

/// What a listen address is, for the bind policy (ADR-0004 §4, CR-005).
///
/// The classification is purely syntactic and platform independent; it
/// says nothing about which interfaces exist or what a firewall permits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrClass {
    /// 127.0.0.0/8, ::1 — local mode.
    Loopback,
    /// 0.0.0.0, :: — all interfaces (wildcard rules apply).
    Unspecified,
    /// RFC 1918 (10/8, 172.16/12, 192.168/16) and IPv6 ULA fc00::/7.
    Private,
    /// 169.254/16 and fe80::/10: on-link only, but not a deliberate LAN
    /// address; needs the non-private override.
    LinkLocal,
    /// 100.64/10 (RFC 6598 shared/CGNAT space): reachable by other
    /// subscribers of the provider; needs the non-private override.
    Shared,
    /// Every other unicast address: treated as public.
    Public,
    /// Multicast (224/4, ff00::/8).
    Multicast,
    /// 255.255.255.255.
    Broadcast,
    /// 192.0.2/24, 198.51.100/24, 203.0.113/24, 2001:db8::/32.
    Documentation,
    /// 198.18/15 (RFC 2544).
    Benchmarking,
    /// 0/8 (other than 0.0.0.0), 192.0.0/24, 240/4, ::/96 (IPv4-compatible),
    /// 64:ff9b::/96 and 64:ff9b:1::/48 (NAT64), 100::/64 (discard),
    /// fec0::/10 (deprecated site-local).
    Reserved,
    /// ::ffff:0:0/96 — refused so that the policy cannot depend on the
    /// platform's dual-stack socket behaviour; use the IPv4 form.
    Ipv4Mapped,
}

impl AddrClass {
    fn describe(self) -> &'static str {
        match self {
            AddrClass::Loopback => "loopback",
            AddrClass::Unspecified => "wildcard (all interfaces)",
            AddrClass::Private => "private LAN",
            AddrClass::LinkLocal => "link-local",
            AddrClass::Shared => "shared address space (CGNAT, RFC 6598)",
            AddrClass::Public => "public (globally routable)",
            AddrClass::Multicast => "multicast",
            AddrClass::Broadcast => "broadcast",
            AddrClass::Documentation => "documentation-only",
            AddrClass::Benchmarking => "benchmarking-only",
            AddrClass::Reserved => "reserved or special-purpose",
            AddrClass::Ipv4Mapped => "IPv4-mapped IPv6",
        }
    }
}

/// Classify a listen address (see [`AddrClass`]).
pub fn classify(ip: IpAddr) -> AddrClass {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(ip: Ipv4Addr) -> AddrClass {
    let [a, b, c, _] = ip.octets();
    if ip.is_unspecified() {
        AddrClass::Unspecified
    } else if a == 127 {
        AddrClass::Loopback
    } else if ip.is_broadcast() {
        AddrClass::Broadcast
    } else if (224..=239).contains(&a) {
        AddrClass::Multicast
    } else if a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) {
        AddrClass::Private
    } else if a == 169 && b == 254 {
        AddrClass::LinkLocal
    } else if a == 100 && (64..=127).contains(&b) {
        AddrClass::Shared
    } else if (a == 192 && b == 0 && c == 2)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
    {
        AddrClass::Documentation
    } else if a == 198 && (b == 18 || b == 19) {
        AddrClass::Benchmarking
    } else if a == 0 || a >= 240 || (a == 192 && b == 0 && c == 0) {
        AddrClass::Reserved
    } else {
        AddrClass::Public
    }
}

fn classify_v6(ip: Ipv6Addr) -> AddrClass {
    let s = ip.segments();
    if ip.is_unspecified() {
        AddrClass::Unspecified
    } else if ip.is_loopback() {
        AddrClass::Loopback
    } else if s[..5] == [0, 0, 0, 0, 0] && s[5] == 0xffff {
        AddrClass::Ipv4Mapped
    } else if s[..6] == [0, 0, 0, 0, 0, 0] {
        AddrClass::Reserved // IPv4-compatible (deprecated)
    } else if s[0] & 0xff00 == 0xff00 {
        AddrClass::Multicast
    } else if s[0] & 0xfe00 == 0xfc00 {
        AddrClass::Private
    } else if s[0] & 0xffc0 == 0xfe80 {
        AddrClass::LinkLocal
    } else if s[0] & 0xffc0 == 0xfec0 {
        AddrClass::Reserved
    } else if s[0] == 0x2001 && s[1] == 0x0db8 {
        AddrClass::Documentation
    } else if (s[0] == 0x0064 && s[1] == 0xff9b && (s[2..6] == [0, 0, 0, 0] || s[2] == 1))
        || (s[0] == 0x0100 && s[1..4] == [0, 0, 0])
    {
        AddrClass::Reserved
    } else {
        AddrClass::Public
    }
}

/// Validate everything that does not depend on the actual bound port.
pub fn validate(cfg: &ServeConfig) -> Result<(), ConfigError> {
    let ip = cfg.bind.ip();
    let class = classify(ip);
    match class {
        AddrClass::Multicast
        | AddrClass::Broadcast
        | AddrClass::Documentation
        | AddrClass::Benchmarking
        | AddrClass::Reserved
        | AddrClass::Ipv4Mapped => return Err(ConfigError::UnusableBind(ip, class)),
        _ => {}
    }
    if !cfg.lan {
        if class != AddrClass::Loopback {
            return Err(ConfigError::NonLoopbackWithoutLan(ip));
        }
        if cfg.allow_non_private_bind {
            return Err(ConfigError::NonPrivateOverrideWithoutLan);
        }
    } else {
        match class {
            AddrClass::Loopback => return Err(ConfigError::LanOnLoopback),
            AddrClass::Unspecified => {
                if !cfg.allow_wildcard_bind {
                    return Err(ConfigError::WildcardNotAllowed);
                }
                if cfg.allowed_hosts.is_empty() {
                    return Err(ConfigError::WildcardNeedsAllowedHosts);
                }
            }
            AddrClass::Private => {}
            AddrClass::LinkLocal | AddrClass::Shared | AddrClass::Public => {
                if !cfg.allow_non_private_bind {
                    return Err(ConfigError::NonPrivateBind(ip, class));
                }
            }
            other => return Err(ConfigError::UnusableBind(ip, other)),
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
    if !(Duration::from_millis(100)..=Duration::from_secs(60)).contains(&cfg.write_timeout) {
        return Err(ConfigError::Limit("write timeout (0.1..=60 s)"));
    }
    if cfg
        .socket_send_buffer
        .is_some_and(|n| !(1024..=16 << 20).contains(&n))
    {
        return Err(ConfigError::Limit("socket send buffer (1 KiB..=16 MiB)"));
    }
    if !SPEEDS.contains(&cfg.initial_speed) {
        return Err(ConfigError::BadSpeed);
    }
    if cfg.autoplay && cfg.initial_session.is_none() {
        return Err(ConfigError::AutoplayWithoutSession);
    }
    if cfg.pairing == Some(crate::auth::PairingMode::Pin) && !pin_allowed(cfg) {
        return Err(ConfigError::PinNeedsPrivateBind);
    }
    if cfg.synthetic_field > telemetry_track::position::MAX_VEHICLES {
        return Err(ConfigError::Limit("--synthetic-field (0..=60)"));
    }
    if !(Duration::from_secs(60)..=Duration::from_secs(30 * 60)).contains(&cfg.pairing_window) {
        return Err(ConfigError::Limit("--pairing-window (1..=30 minutes)"));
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

    fn lan(bind: &str) -> ServeConfig {
        let mut c = cfg(bind);
        c.lan = true;
        c
    }

    #[test]
    fn address_classes() {
        use AddrClass::*;
        let table: &[(&str, AddrClass)] = &[
            ("127.0.0.1", Loopback),
            ("127.255.0.9", Loopback),
            ("::1", Loopback),
            ("0.0.0.0", Unspecified),
            ("::", Unspecified),
            ("10.0.0.1", Private),
            ("10.255.255.254", Private),
            ("172.16.0.1", Private),
            ("172.31.255.1", Private),
            ("172.15.0.1", Public),
            ("172.32.0.1", Public),
            ("192.168.1.20", Private),
            ("192.169.0.1", Public),
            ("fd12:3456:789a::5", Private),
            ("fc00::1", Private),
            ("169.254.10.1", LinkLocal),
            ("fe80::1", LinkLocal),
            ("febf::1", LinkLocal),
            ("100.64.0.1", Shared),
            ("100.127.255.254", Shared),
            ("100.63.0.1", Public),
            ("100.128.0.1", Public),
            ("8.8.8.8", Public),
            ("2a00:1450::1", Public),
            ("2002:c000:204::1", Public),
            ("224.0.0.1", Multicast),
            ("239.255.255.250", Multicast),
            ("ff02::1", Multicast),
            ("255.255.255.255", Broadcast),
            ("192.0.2.5", Documentation),
            ("198.51.100.5", Documentation),
            ("203.0.113.5", Documentation),
            ("2001:db8::5", Documentation),
            ("198.18.0.1", Benchmarking),
            ("198.19.255.1", Benchmarking),
            ("0.1.2.3", Reserved),
            ("192.0.0.8", Reserved),
            ("240.0.0.1", Reserved),
            ("::1.2.3.4", Reserved),
            ("64:ff9b::808:808", Reserved),
            ("64:ff9b:1::1", Reserved),
            ("100::1", Reserved),
            ("fec0::1", Reserved),
            ("::ffff:192.168.1.20", Ipv4Mapped),
            ("::ffff:127.0.0.1", Ipv4Mapped),
            ("::ffff:8.8.8.8", Ipv4Mapped),
        ];
        for (ip, want) in table {
            assert_eq!(classify(ip.parse().unwrap()), *want, "{ip}");
        }
    }

    #[test]
    fn lan_bind_policy_by_class() {
        // Private LAN addresses work in LAN mode without any override.
        for ip in [
            "192.168.1.20:8080",
            "10.1.2.3:0",
            "172.20.0.4:80",
            "[fd00::20]:8080",
        ] {
            validate(&lan(ip)).unwrap_or_else(|e| panic!("{ip}: {e}"));
            // ...but never without --lan.
            assert!(
                matches!(
                    validate(&cfg(ip)),
                    Err(ConfigError::NonLoopbackWithoutLan(_))
                ),
                "{ip}"
            );
        }
        // Public, CGNAT and link-local need the separately named override.
        for ip in [
            "8.8.8.8:8080",
            "[2a00:1450::1]:8080",
            "100.64.1.1:8080",
            "169.254.3.4:8080",
            "[fe80::1]:8080",
        ] {
            let mut c = lan(ip);
            assert!(
                matches!(validate(&c), Err(ConfigError::NonPrivateBind(..))),
                "{ip}"
            );
            c.allow_non_private_bind = true;
            validate(&c).unwrap_or_else(|e| panic!("{ip}: {e}"));
            // The override never replaces --lan.
            c.lan = false;
            assert!(
                matches!(validate(&c), Err(ConfigError::NonLoopbackWithoutLan(_))),
                "{ip}"
            );
        }
        // Special-purpose addresses are refused in every mode, override or not.
        for ip in [
            "224.0.0.1:8080",
            "255.255.255.255:8080",
            "192.0.2.1:8080",
            "198.18.0.1:8080",
            "240.0.0.1:8080",
            "[ff02::1]:8080",
            "[2001:db8::1]:8080",
            "[::ffff:192.168.1.20]:8080",
            "[::ffff:127.0.0.1]:8080",
        ] {
            for (lan_mode, over) in [(false, false), (true, false), (true, true)] {
                let mut c = cfg(ip);
                c.lan = lan_mode;
                c.allow_non_private_bind = over;
                assert!(
                    matches!(validate(&c), Err(ConfigError::UnusableBind(..))),
                    "{ip} lan={lan_mode} override={over}"
                );
            }
        }
        // The override is not a local-mode or loopback switch.
        let mut c = cfg("127.0.0.1:8080");
        c.allow_non_private_bind = true;
        assert_eq!(validate(&c), Err(ConfigError::NonPrivateOverrideWithoutLan));
        // Wildcard still needs its own authorization and allowed hosts; the
        // non-private override does not stand in for either.
        let mut c = lan("[::]:8080");
        c.allow_non_private_bind = true;
        assert_eq!(validate(&c), Err(ConfigError::WildcardNotAllowed));
        c.allow_wildcard_bind = true;
        assert_eq!(validate(&c), Err(ConfigError::WildcardNeedsAllowedHosts));
        c.allowed_hosts.push("rig.local".into());
        validate(&c).unwrap();
    }

    #[test]
    fn host_policy_unchanged_by_bind_class() {
        // Host/Origin checks stay exact for private and overridden binds.
        let p = HostPolicy::new(&lan("192.168.1.20:8080"), 8080);
        assert!(p.host_allowed("192.168.1.20:8080"));
        assert!(!p.host_allowed("localhost:8080"));
        assert!(!p.origin_allowed("http://evil.example:8080"));
        let mut c = lan("[2a00:1450::1]:8080");
        c.allow_non_private_bind = true;
        let p = HostPolicy::new(&c, 8080);
        assert!(p.host_allowed("[2a00:1450::1]:8080"));
        assert!(!p.host_allowed("evil.example:8080"));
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
