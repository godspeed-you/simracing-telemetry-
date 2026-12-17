//! Pairing, server-side sessions, roles and rate limits (SPEC-002 §5,
//! ADR-0004 §4, ADR-0009).
//!
//! * PIN mode (default, ADR-0009): two four-digit single-use PINs (viewer,
//!   operator) per pairing window of 5 minutes; per-client and global
//!   failure limits, global lockout until a local rearm.
//! * Code mode (high entropy): pairing codes have 128 bits from the OS
//!   CSPRNG and stay valid until the server stops. Only SHA-256 of a PIN or
//!   code is kept.
//! * Session tokens have 256 bits. The server stores `SHA-256(token)` only, and
//!   the browser gets the token in an `HttpOnly; SameSite=Strict` cookie.
//! * Every state is in memory and bounded; a restart invalidates everything.

use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub type TokenHash = [u8; 32];

/// What a browser session may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Viewer,
    Operator,
}

pub const MAX_SESSIONS: usize = 32;
pub const VIEWER_IDLE: Duration = Duration::from_secs(12 * 3600);
pub const OPERATOR_IDLE: Duration = Duration::from_secs(2 * 3600);
pub const ABSOLUTE_TTL: Duration = Duration::from_secs(24 * 3600);
const GLOBAL_FAILURES_PER_MIN: usize = 10;
const IP_TABLE_MAX: usize = 64;
const IP_FAILURES: u32 = 5;
const IP_WINDOW: Duration = Duration::from_secs(300);
const IP_LOCKOUT: Duration = Duration::from_secs(300);
const COMMANDS_PER_SEC: f64 = 20.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    BadCode,
    RateLimited,
    TooManySessions,
    RandomUnavailable,
    /// PIN mode: the pairing window has ended (rearm on the server).
    PairingExpired,
    /// PIN mode: too many failed attempts in this window (rearm on the
    /// server).
    PairingLocked,
    /// PIN mode: every PIN of this window has been used (rearm on the
    /// server).
    PairingClosed,
}

/// How browsers pair (ADR-0009).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingMode {
    /// Four-digit single-use PINs in a bounded window (default).
    Pin,
    /// 128-bit codes valid until the server stops.
    Code,
}

pub const PIN_WINDOW_DEFAULT: Duration = Duration::from_secs(5 * 60);
/// Failed PIN attempts per client address and window.
pub const PIN_CLIENT_FAILURES: u32 = 3;
/// Failed PIN attempts per window, all clients and roles: then locked.
pub const PIN_GLOBAL_FAILURES: u32 = 5;

/// State of the PIN pairing window (one lock: check, consumption and
/// failure accounting are atomic).
#[derive(Debug)]
struct PinWindow {
    viewer: Option<TokenHash>,
    operator: Option<TokenHash>,
    opened: Instant,
    window: Duration,
    failures: u32,
    per_ip: HashMap<IpAddr, u32>,
    locked: bool,
    serial: u64,
}

/// What a client may learn about pairing (never PINs or per-client data).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PairingStatus {
    pub mode: PairingMode,
    /// `open`, `expired`, `locked`, `closed` (all used) or `not_required`.
    pub state: &'static str,
    pub expires_in_s: Option<u64>,
}

/// A live session as seen by request handlers.
#[derive(Clone, Debug)]
pub struct SessionView {
    pub hash: TokenHash,
    pub role: Role,
    pub csrf: String,
    pub expires_at_unix: u64,
}

#[derive(Debug)]
struct Entry {
    role: Role,
    csrf: String,
    created: Instant,
    last_seen: Instant,
    expires_at_unix: u64,
    /// Token bucket for commands.
    tokens: f64,
    refill: Instant,
}

impl Entry {
    fn expired(&self, now: Instant) -> bool {
        let idle = match self.role {
            Role::Viewer => VIEWER_IDLE,
            Role::Operator => OPERATOR_IDLE,
        };
        now.duration_since(self.last_seen) > idle || now.duration_since(self.created) > ABSOLUTE_TTL
    }
}

#[derive(Debug, Default)]
struct Limiter {
    global: VecDeque<Instant>,
    per_ip: HashMap<IpAddr, IpState>,
}

#[derive(Debug, Clone, Copy)]
struct IpState {
    first: Instant,
    failures: u32,
    locked_until: Option<Instant>,
}

/// PINs or codes, shown only on the server terminal (and to the local
/// rearm command).
#[derive(Clone, Debug)]
pub struct PairingCodes {
    pub mode: PairingMode,
    pub viewer: Option<String>,
    pub operator: Option<String>,
    /// PIN mode: how long the PINs are valid.
    pub window: Option<Duration>,
}

impl Default for PairingCodes {
    fn default() -> Self {
        PairingCodes {
            mode: PairingMode::Code,
            viewer: None,
            operator: None,
            window: None,
        }
    }
}

#[derive(Debug)]
pub struct Auth {
    /// LAN mode: viewers must pair.
    pub pairing_required: bool,
    pub control_enabled: bool,
    pub mode: PairingMode,
    viewer_code: Option<TokenHash>,
    operator_code: Option<TokenHash>,
    pin: Mutex<PinWindow>,
    sessions: Mutex<HashMap<TokenHash, Entry>>,
    limiter: Mutex<Limiter>,
    pub pairing_failures: AtomicU64,
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N], AuthError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| AuthError::RandomUnavailable)?;
    Ok(b)
}

pub fn sha256(b: &[u8]) -> TokenHash {
    Sha256::digest(b).into()
}

pub fn hex(b: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(H[(x >> 4) as usize] as char);
        s.push(H[(x & 15) as usize] as char);
    }
    s
}

/// Constant-time equality of two hashes.
fn ct_eq(a: &TokenHash, b: &TokenHash) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// 128-bit code as 26 base32 characters in groups (`ABCD-EFGH-...`).
fn format_code(bytes: &[u8; 16]) -> String {
    let mut bits: u32 = 0;
    let mut nbits = 0;
    let mut out = String::new();
    for &b in bytes {
        bits = (bits << 8) | u32::from(b);
        nbits += 8;
        while nbits >= 5 {
            nbits -= 5;
            out.push(B32[((bits >> nbits) & 31) as usize] as char);
        }
    }
    if nbits > 0 {
        out.push(B32[((bits << (5 - nbits)) & 31) as usize] as char);
    }
    let mut grouped = String::new();
    for (i, c) in out.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            grouped.push('-');
        }
        grouped.push(c);
    }
    grouped
}

/// A uniformly distributed four-digit PIN (rejection sampling; leading
/// zeroes kept).
pub fn random_pin() -> Result<String, AuthError> {
    loop {
        let b = random_bytes::<2>()?;
        let v = u16::from_le_bytes(b);
        // 65536 - 65536 % 10000 = 60000: values below are uniform mod 10000
        if v < 60_000 {
            return Ok(format!("{:04}", v % 10_000));
        }
    }
}

/// Two distinct PINs.
fn pin_pair() -> Result<(String, String), AuthError> {
    let v = random_pin()?;
    loop {
        let o = random_pin()?;
        if o != v {
            return Ok((v, o));
        }
    }
}

/// Exactly four ASCII digits (surrounding whitespace ignored).
fn pin_input(s: &str) -> Option<&str> {
    let t = s.trim();
    (t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit())).then_some(t)
}

/// Normalize user input: ignore separators and case.
fn normalize_code(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '-' | ' ' | '\t'))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Auth {
    /// High-entropy (code mode) auth state and the codes to print.
    /// `pairing_required` is LAN mode; `control_enabled` is
    /// `--browser-control`.
    pub fn new(
        pairing_required: bool,
        control_enabled: bool,
    ) -> Result<(Auth, PairingCodes), AuthError> {
        Self::with_pairing(
            pairing_required,
            control_enabled,
            PairingMode::Code,
            PIN_WINDOW_DEFAULT,
        )
    }

    /// Auth state for a pairing mode (ADR-0009).
    pub fn with_pairing(
        pairing_required: bool,
        control_enabled: bool,
        mode: PairingMode,
        window: Duration,
    ) -> Result<(Auth, PairingCodes), AuthError> {
        let mut codes = PairingCodes {
            mode,
            ..PairingCodes::default()
        };
        let mut viewer_code = None;
        let mut operator_code = None;
        let now = Instant::now();
        let mut pin = PinWindow {
            viewer: None,
            operator: None,
            opened: now,
            window,
            failures: 0,
            per_ip: HashMap::new(),
            locked: false,
            serial: 0,
        };
        match mode {
            PairingMode::Code => {
                if pairing_required {
                    let c = format_code(&random_bytes::<16>()?);
                    viewer_code = Some(sha256(normalize_code(&c).as_bytes()));
                    codes.viewer = Some(c);
                }
                if control_enabled {
                    let c = format_code(&random_bytes::<16>()?);
                    operator_code = Some(sha256(normalize_code(&c).as_bytes()));
                    codes.operator = Some(c);
                }
            }
            PairingMode::Pin => {
                codes.window = Some(window);
                let (v, o) = pin_pair()?;
                if pairing_required {
                    pin.viewer = Some(sha256(v.as_bytes()));
                    codes.viewer = Some(v);
                }
                if control_enabled {
                    pin.operator = Some(sha256(o.as_bytes()));
                    codes.operator = Some(o);
                }
            }
        }
        Ok((
            Auth {
                pairing_required,
                control_enabled,
                mode,
                viewer_code,
                operator_code,
                pin: Mutex::new(pin),
                sessions: Mutex::new(HashMap::new()),
                limiter: Mutex::new(Limiter::default()),
                pairing_failures: AtomicU64::new(0),
            },
            codes,
        ))
    }

    /// PIN mode: new PINs, a new window, cleared failure counters and
    /// lockout; previous PINs become invalid. Existing sessions are not
    /// touched. Only reachable locally (server terminal, admin listener).
    pub fn rearm(&self) -> Result<PairingCodes, AuthError> {
        if self.mode != PairingMode::Pin {
            return Err(AuthError::BadCode);
        }
        let (v, o) = pin_pair()?;
        let mut w = self.pin.lock().unwrap_or_else(|e| e.into_inner());
        w.viewer = self.pairing_required.then(|| sha256(v.as_bytes()));
        w.operator = self.control_enabled.then(|| sha256(o.as_bytes()));
        w.opened = Instant::now();
        w.failures = 0;
        w.per_ip.clear();
        w.locked = false;
        w.serial += 1;
        Ok(PairingCodes {
            mode: PairingMode::Pin,
            viewer: self.pairing_required.then_some(v),
            operator: self.control_enabled.then_some(o),
            window: Some(w.window),
        })
    }

    /// Public pairing status (no PINs, no per-client data).
    pub fn pairing_status(&self) -> PairingStatus {
        if !self.pairing_required && !self.control_enabled {
            return PairingStatus {
                mode: self.mode,
                state: "not_required",
                expires_in_s: None,
            };
        }
        if self.mode == PairingMode::Code {
            return PairingStatus {
                mode: self.mode,
                state: "open",
                expires_in_s: None,
            };
        }
        let w = self.pin.lock().unwrap_or_else(|e| e.into_inner());
        let left = w.window.checked_sub(w.opened.elapsed());
        let state = if w.locked {
            "locked"
        } else if left.is_none() {
            "expired"
        } else if w.viewer.is_none() && w.operator.is_none() {
            "closed"
        } else {
            "open"
        };
        PairingStatus {
            mode: self.mode,
            state,
            expires_in_s: (state == "open").then(|| left.map_or(0, |d| d.as_secs())),
        }
    }

    /// The pairing window number (increments on every rearm).
    pub fn pairing_serial(&self) -> u64 {
        self.pin.lock().map(|w| w.serial).unwrap_or(0)
    }

    /// PIN mode pairing: check, consume and account in one critical
    /// section (concurrent requests cannot use a PIN twice).
    fn pair_pin(&self, input: &str, ip: IpAddr) -> Result<(String, SessionView), AuthError> {
        let now = Instant::now();
        let mut w = self.pin.lock().unwrap_or_else(|e| e.into_inner());
        if w.locked {
            return Err(AuthError::PairingLocked);
        }
        if now.duration_since(w.opened) > w.window {
            return Err(AuthError::PairingExpired);
        }
        if w.viewer.is_none() && w.operator.is_none() {
            return Err(AuthError::PairingClosed);
        }
        if w.per_ip.get(&ip).copied().unwrap_or(0) >= PIN_CLIENT_FAILURES {
            return Err(AuthError::RateLimited);
        }
        // Compare against both PINs in constant time (no early exit); a
        // malformed entry is compared too and counts as a failure.
        let h = sha256(pin_input(input).unwrap_or("x").as_bytes());
        let op = w.operator.as_ref().is_some_and(|c| ct_eq(c, &h));
        let vi = w.viewer.as_ref().is_some_and(|c| ct_eq(c, &h));
        let role = if op {
            Role::Operator
        } else if vi {
            Role::Viewer
        } else {
            self.pairing_failures.fetch_add(1, Ordering::Relaxed);
            w.failures += 1;
            if !w.per_ip.contains_key(&ip) && w.per_ip.len() >= IP_TABLE_MAX {
                // bounded table; the global counter still limits guessing
                if let Some(k) = w.per_ip.keys().next().copied() {
                    w.per_ip.remove(&k);
                }
            }
            *w.per_ip.entry(ip).or_insert(0) += 1;
            if w.failures >= PIN_GLOBAL_FAILURES {
                w.locked = true;
            }
            return Err(AuthError::BadCode);
        };
        let r = self.new_session(role, now);
        if r.is_ok() {
            // consumed only when the session exists (single use)
            match role {
                Role::Operator => w.operator = None,
                Role::Viewer => w.viewer = None,
            }
        }
        r
    }

    /// Exchange a pairing code for a session. Returns `(token, view)`.
    pub fn pair(&self, code: &str, ip: IpAddr) -> Result<(String, SessionView), AuthError> {
        if self.mode == PairingMode::Pin {
            return self.pair_pin(code, ip);
        }
        let now = Instant::now();
        // A locked-out address may not guess at all.
        self.check_ip_lock(ip, now)?;
        let h = sha256(normalize_code(code).as_bytes());
        // Compare against both codes in constant time (no early exit).
        let op = self.operator_code.as_ref().is_some_and(|c| ct_eq(c, &h));
        let vi = self.viewer_code.as_ref().is_some_and(|c| ct_eq(c, &h));
        // A correct code always pairs: the global failure budget only
        // throttles wrong guesses, so nobody on the LAN can block pairing
        // by sending wrong codes (128-bit codes make guessing infeasible).
        let role = if op {
            Role::Operator
        } else if vi {
            Role::Viewer
        } else {
            return Err(self.fail(ip, now));
        };
        self.new_session(role, now)
    }

    /// Create a session for `role` (bounded table; LRU viewer eviction).
    fn new_session(&self, role: Role, now: Instant) -> Result<(String, SessionView), AuthError> {
        let token_bytes = random_bytes::<32>()?;
        let token = hex(&token_bytes);
        let hash = sha256(token.as_bytes());
        let csrf = hex(&random_bytes::<16>()?);
        let expires_at_unix = now_unix() + ABSOLUTE_TTL.as_secs();
        let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        s.retain(|_, e| !e.expired(now));
        if s.len() >= MAX_SESSIONS {
            // Full: evict the least recently used viewer session (its open
            // WebSocket closes at the next heartbeat). Operator sessions are
            // never evicted; if all are operators, refuse.
            let lru = s
                .iter()
                .filter(|(_, e)| e.role == Role::Viewer)
                .min_by_key(|(_, e)| e.last_seen)
                .map(|(k, _)| *k);
            match lru {
                Some(k) => {
                    s.remove(&k);
                }
                None => return Err(AuthError::TooManySessions),
            }
        }
        s.insert(
            hash,
            Entry {
                role,
                csrf: csrf.clone(),
                created: now,
                last_seen: now,
                expires_at_unix,
                tokens: COMMANDS_PER_SEC,
                refill: now,
            },
        );
        Ok((
            token,
            SessionView {
                hash,
                role,
                csrf,
                expires_at_unix,
            },
        ))
    }

    fn check_ip_lock(&self, ip: IpAddr, now: Instant) -> Result<(), AuthError> {
        let l = self.limiter.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = l.per_ip.get(&ip)
            && st.locked_until.is_some_and(|u| now < u)
        {
            return Err(AuthError::RateLimited);
        }
        Ok(())
    }

    /// Account a wrong code: over the global failure budget the answer is
    /// `RateLimited`, otherwise the failure is recorded (one lock section).
    fn fail(&self, ip: IpAddr, now: Instant) -> AuthError {
        {
            let mut l = self.limiter.lock().unwrap_or_else(|e| e.into_inner());
            while l
                .global
                .front()
                .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60))
            {
                l.global.pop_front();
            }
            if l.global.len() >= GLOBAL_FAILURES_PER_MIN {
                self.pairing_failures.fetch_add(1, Ordering::Relaxed);
                return AuthError::RateLimited;
            }
        }
        self.record_failure(ip, now);
        AuthError::BadCode
    }

    fn record_failure(&self, ip: IpAddr, now: Instant) {
        self.pairing_failures.fetch_add(1, Ordering::Relaxed);
        let mut l = self.limiter.lock().unwrap_or_else(|e| e.into_inner());
        l.global.push_back(now);
        while l.global.len() > GLOBAL_FAILURES_PER_MIN {
            l.global.pop_front();
        }
        if !l.per_ip.contains_key(&ip) && l.per_ip.len() >= IP_TABLE_MAX {
            // Bounded table: evict the oldest entry.
            if let Some(oldest) = l
                .per_ip
                .iter()
                .min_by_key(|(_, s)| s.first)
                .map(|(k, _)| *k)
            {
                l.per_ip.remove(&oldest);
            }
        }
        let st = l.per_ip.entry(ip).or_insert(IpState {
            first: now,
            failures: 0,
            locked_until: None,
        });
        if now.duration_since(st.first) > IP_WINDOW {
            *st = IpState {
                first: now,
                failures: 0,
                locked_until: None,
            };
        }
        st.failures += 1;
        if st.failures >= IP_FAILURES {
            st.locked_until = Some(now + IP_LOCKOUT);
        }
    }

    /// Resolve a cookie token to a live session (refreshes idle time).
    pub fn lookup(&self, token: &str) -> Option<SessionView> {
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let hash = sha256(token.as_bytes());
        self.lookup_hash(&hash, true)
    }

    /// Check a session by hash; `touch` refreshes its idle timer.
    pub fn lookup_hash(&self, hash: &TokenHash, touch: bool) -> Option<SessionView> {
        let now = Instant::now();
        let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let e = s.get_mut(hash)?;
        if e.expired(now) {
            s.remove(hash);
            return None;
        }
        if touch {
            e.last_seen = now;
        }
        Some(SessionView {
            hash: *hash,
            role: e.role,
            csrf: e.csrf.clone(),
            expires_at_unix: e.expires_at_unix,
        })
    }

    pub fn logout(&self, hash: &TokenHash) {
        let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        s.remove(hash);
    }

    /// Remove every session except `keep`; returns how many were removed.
    pub fn revoke_all_except(&self, keep: &TokenHash) -> usize {
        let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let before = s.len();
        s.retain(|k, _| k == keep);
        before - s.len()
    }

    /// Per-session command token bucket (20/s).
    pub fn take_command_token(&self, hash: &TokenHash) -> bool {
        let now = Instant::now();
        let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.get_mut(hash) else {
            return false;
        };
        let dt = now.duration_since(e.refill).as_secs_f64();
        e.refill = now;
        e.tokens = (e.tokens + dt * COMMANDS_PER_SEC).min(COMMANDS_PER_SEC);
        if e.tokens >= 1.0 {
            e.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    pub fn session_count(&self) -> usize {
        self.sessions.lock().map(|s| s.len()).unwrap_or(0)
    }

    /// CSRF check in constant time.
    pub fn csrf_ok(view: &SessionView, header: Option<&str>) -> bool {
        match header {
            Some(h) => ct_eq(&sha256(h.as_bytes()), &sha256(view.csrf.as_bytes())),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, n])
    }

    #[test]
    fn codes_have_128_bits_and_normalize() {
        let c = format_code(&[0xff; 16]);
        assert_eq!(normalize_code(&c).len(), 26);
        assert_eq!(c.matches('-').count(), 6);
        let (a, codes) = Auth::new(true, true).unwrap();
        let v = codes.viewer.unwrap();
        let o = codes.operator.unwrap();
        assert_ne!(v, o);
        let (_, sv) = a.pair(&v.to_lowercase().replace('-', " "), ip(1)).unwrap();
        assert_eq!(sv.role, Role::Viewer);
        let (tok, so) = a.pair(&o, ip(1)).unwrap();
        assert_eq!(so.role, Role::Operator);
        assert_eq!(tok.len(), 64);
        assert_eq!(a.lookup(&tok).unwrap().role, Role::Operator);
        assert!(a.lookup("zz").is_none());
        assert!(a.lookup(&"0".repeat(64)).is_none());
    }

    #[test]
    fn local_mode_without_control_has_no_codes() {
        let (a, codes) = Auth::new(false, false).unwrap();
        assert!(codes.viewer.is_none() && codes.operator.is_none());
        assert_eq!(a.pair("", ip(1)).unwrap_err(), AuthError::BadCode);
        assert_eq!(
            a.pair("AAAAAAAAAAAAAAAAAAAAAAAAAA", ip(1)).unwrap_err(),
            AuthError::BadCode
        );
    }

    #[test]
    fn brute_force_is_limited_per_ip_and_globally() {
        let (a, codes) = Auth::new(true, false).unwrap();
        for _ in 0..IP_FAILURES {
            assert_eq!(a.pair("WRONG", ip(1)).unwrap_err(), AuthError::BadCode);
        }
        // Locked even with the right code.
        assert_eq!(
            a.pair(codes.viewer.as_deref().unwrap(), ip(1)).unwrap_err(),
            AuthError::RateLimited
        );
        for n in 2..=6 {
            let _ = a.pair("WRONG", ip(n));
        }
        // 10 failures in the last minute: further wrong guesses from any
        // address are rate limited ...
        assert_eq!(a.pair("WRONG", ip(99)).unwrap_err(), AuthError::RateLimited);
        // ... but a correct code still pairs, so flooding wrong codes cannot
        // lock the owner out (security review finding).
        assert!(a.pair(codes.viewer.as_deref().unwrap(), ip(99)).is_ok());
    }

    #[test]
    fn ip_table_is_bounded() {
        let (a, _) = Auth::new(true, false).unwrap();
        for n in 0..200u32 {
            let ipn = IpAddr::from(n.to_be_bytes());
            a.record_failure(ipn, Instant::now());
        }
        assert!(a.limiter.lock().unwrap().per_ip.len() <= IP_TABLE_MAX);
        assert!(a.limiter.lock().unwrap().global.len() <= GLOBAL_FAILURES_PER_MIN);
    }

    #[test]
    fn sessions_are_bounded_and_revocable() {
        let (a, codes) = Auth::new(true, false).unwrap();
        let v = codes.viewer.unwrap();
        let mut toks = Vec::new();
        for _ in 0..MAX_SESSIONS {
            toks.push(a.pair(&v, ip(1)).unwrap());
        }
        // Full: the least recently used viewer is evicted, the table stays bounded.
        std::thread::sleep(Duration::from_millis(2));
        for t in &toks[1..] {
            assert!(a.lookup(&t.0).is_some());
        }
        let extra = a.pair(&v, ip(1)).unwrap();
        assert!(a.lookup(&toks[0].0).is_none(), "LRU viewer evicted");
        assert_eq!(a.sessions.lock().unwrap().len(), MAX_SESSIONS);
        a.logout(&extra.1.hash);
        toks.remove(0);
        toks.insert(0, a.pair(&v, ip(1)).unwrap());
        let keep = toks[0].1.hash;
        assert_eq!(a.revoke_all_except(&keep), MAX_SESSIONS - 1);
        assert!(a.lookup(&toks[1].0).is_none());
        assert!(a.lookup(&toks[0].0).is_some());
        a.logout(&keep);
        assert!(a.lookup(&toks[0].0).is_none());
    }

    #[test]
    fn sessions_expire_by_role_idle_and_absolute_ttl() {
        let now = Instant::now();
        let e = |role| Entry {
            role,
            csrf: String::new(),
            created: now,
            last_seen: now,
            expires_at_unix: 0,
            tokens: 0.0,
            refill: now,
        };
        let s = Duration::from_secs(1);
        assert!(!e(Role::Operator).expired(now + OPERATOR_IDLE));
        assert!(e(Role::Operator).expired(now + OPERATOR_IDLE + s));
        assert!(!e(Role::Viewer).expired(now + OPERATOR_IDLE + s));
        assert!(e(Role::Viewer).expired(now + VIEWER_IDLE + s));
        // Absolute lifetime applies even to a recently used session.
        let mut busy = e(Role::Viewer);
        busy.last_seen = now + ABSOLUTE_TTL;
        assert!(busy.expired(now + ABSOLUTE_TTL + s));
        // An expired session is removed on lookup (backdated when the
        // monotonic clock allows it).
        let (a, codes) = Auth::new(true, false).unwrap();
        let (tok, v) = a.pair(codes.viewer.as_deref().unwrap(), ip(1)).unwrap();
        if let Some(old) = now.checked_sub(VIEWER_IDLE + s) {
            a.sessions
                .lock()
                .unwrap()
                .get_mut(&v.hash)
                .unwrap()
                .last_seen = old;
            assert!(a.lookup(&tok).is_none());
            assert!(a.sessions.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn operator_sessions_are_never_evicted() {
        let (a, codes) = Auth::new(true, true).unwrap();
        let o = codes.operator.unwrap();
        for _ in 0..MAX_SESSIONS {
            a.pair(&o, ip(1)).unwrap();
        }
        let v = codes.viewer.unwrap();
        assert_eq!(a.pair(&v, ip(1)).unwrap_err(), AuthError::TooManySessions);
    }

    #[test]
    fn command_bucket_limits_bursts() {
        let (a, codes) = Auth::new(false, true).unwrap();
        let (_, s) = a.pair(codes.operator.as_deref().unwrap(), ip(1)).unwrap();
        let ok = (0..100).filter(|_| a.take_command_token(&s.hash)).count();
        assert!((20..=21).contains(&ok), "{ok}");
    }

    #[test]
    fn csrf_compare() {
        let v = SessionView {
            hash: [0; 32],
            role: Role::Viewer,
            csrf: "abc".into(),
            expires_at_unix: 0,
        };
        assert!(Auth::csrf_ok(&v, Some("abc")));
        assert!(!Auth::csrf_ok(&v, Some("abd")));
        assert!(!Auth::csrf_ok(&v, None));
    }

    // ---------------------------------------------------- PIN mode (R11)

    fn pin_auth(lan: bool, control: bool, window: Duration) -> (Auth, PairingCodes) {
        Auth::with_pairing(lan, control, PairingMode::Pin, window).unwrap()
    }

    fn wrong(c: &PairingCodes) -> String {
        // a four-digit PIN that is neither of the valid ones
        (0..10_000)
            .map(|n| format!("{n:04}"))
            .find(|x| Some(x) != c.viewer.as_ref() && Some(x) != c.operator.as_ref())
            .unwrap()
    }

    #[test]
    fn pins_are_four_digits_uniform_and_distinct() {
        let mut leading_zero = 0;
        let mut first = [0u32; 10];
        for _ in 0..4000 {
            let p = random_pin().unwrap();
            assert_eq!(p.len(), 4);
            assert!(p.bytes().all(|b| b.is_ascii_digit()));
            if p.starts_with('0') {
                leading_zero += 1;
            }
            first[(p.as_bytes()[0] - b'0') as usize] += 1;
        }
        // leading zeroes occur (about 10 %), every first digit occurs
        assert!(leading_zero > 200, "{leading_zero}");
        assert!(first.iter().all(|&n| n > 200), "{first:?}");
        for _ in 0..200 {
            let (_, c) = pin_auth(true, true, PIN_WINDOW_DEFAULT);
            assert_ne!(c.viewer, c.operator);
        }
    }

    #[test]
    fn pin_selects_the_role_and_is_single_use() {
        let (a, c) = pin_auth(true, true, PIN_WINDOW_DEFAULT);
        assert_eq!(a.pairing_status().state, "open");
        let (_, s) = a.pair(c.operator.as_deref().unwrap(), ip(1)).unwrap();
        assert_eq!(s.role, Role::Operator);
        let (tok, s) = a
            .pair(&format!(" {} ", c.viewer.as_deref().unwrap()), ip(2))
            .unwrap();
        assert_eq!(s.role, Role::Viewer);
        // used PINs are invalid; all used: closed
        assert_eq!(a.pairing_status().state, "closed");
        assert_eq!(
            a.pair(c.viewer.as_deref().unwrap(), ip(3)).unwrap_err(),
            AuthError::PairingClosed
        );
        assert!(a.lookup(&tok).is_some());
    }

    #[test]
    fn leading_zero_pin_pairs() {
        // a window whose viewer PIN starts with 0 (retry until one does)
        for _ in 0..10_000 {
            let (a, c) = pin_auth(true, false, PIN_WINDOW_DEFAULT);
            let v = c.viewer.clone().unwrap();
            if v.starts_with('0') {
                assert!(
                    a.pair(v.strip_prefix('0').unwrap(), ip(1)).is_err(),
                    "three digits are not the PIN"
                );
                assert_eq!(a.pair(&v, ip(2)).unwrap().1.role, Role::Viewer);
                return;
            }
        }
        panic!("no leading-zero PIN in 10,000 windows");
    }

    #[test]
    fn concurrent_attempts_consume_a_pin_once() {
        let (a, c) = pin_auth(true, true, PIN_WINDOW_DEFAULT);
        let a = std::sync::Arc::new(a);
        let pin = c.operator.clone().unwrap();
        let ok = std::sync::Arc::new(AtomicU64::new(0));
        let hs: Vec<_> = (0..16u8)
            .map(|n| {
                let (a, pin, ok) = (a.clone(), pin.clone(), ok.clone());
                std::thread::spawn(move || {
                    if a.pair(&pin, ip(n)).is_ok() {
                        ok.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(ok.load(Ordering::SeqCst), 1, "exactly one session per PIN");
    }

    #[test]
    fn expired_window_refuses_valid_pins() {
        let (a, c) = pin_auth(true, false, Duration::from_millis(30));
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(a.pairing_status().state, "expired");
        assert_eq!(
            a.pair(c.viewer.as_deref().unwrap(), ip(1)).unwrap_err(),
            AuthError::PairingExpired
        );
    }

    #[test]
    fn per_client_limit_then_global_lockout_across_addresses() {
        let (a, c) = pin_auth(true, true, PIN_WINDOW_DEFAULT);
        let w = wrong(&c);
        for _ in 0..PIN_CLIENT_FAILURES {
            assert_eq!(a.pair(&w, ip(1)).unwrap_err(), AuthError::BadCode);
        }
        // this address may not guess any more, even with a valid PIN
        assert_eq!(
            a.pair(c.viewer.as_deref().unwrap(), ip(1)).unwrap_err(),
            AuthError::RateLimited
        );
        // distributed guessing: two more failures from new addresses lock
        // pairing for everybody (5 per window, all clients and roles)
        assert_eq!(a.pair(&w, ip(2)).unwrap_err(), AuthError::BadCode);
        assert_eq!(
            a.pair("12a4", ip(3)).unwrap_err(),
            AuthError::BadCode,
            "malformed counts"
        );
        assert_eq!(a.pairing_status().state, "locked");
        for n in 4..40 {
            assert_eq!(
                a.pair(c.viewer.as_deref().unwrap(), ip(n)).unwrap_err(),
                AuthError::PairingLocked
            );
        }
        assert_eq!(a.pairing_failures.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn rearm_issues_new_pins_and_keeps_sessions() {
        let (a, c) = pin_auth(true, true, PIN_WINDOW_DEFAULT);
        let (tok, _) = a.pair(c.viewer.as_deref().unwrap(), ip(1)).unwrap();
        let w = wrong(&c);
        for n in 0..PIN_GLOBAL_FAILURES as u8 {
            let _ = a.pair(&w, ip(10 + n));
        }
        assert_eq!(a.pairing_status().state, "locked");
        // the existing session survives the lockout
        assert!(a.lookup(&tok).is_some());
        let serial = a.pairing_serial();
        let c2 = a.rearm().unwrap();
        assert_eq!(a.pairing_serial(), serial + 1);
        assert_eq!(a.pairing_status().state, "open");
        // previous PINs are invalid (unless the new draw repeats one)
        let old_op = c.operator.clone().unwrap();
        if Some(&old_op) != c2.operator.as_ref() && Some(&old_op) != c2.viewer.as_ref() {
            assert_eq!(a.pair(&old_op, ip(50)).unwrap_err(), AuthError::BadCode);
        }
        assert_eq!(
            a.pair(c2.operator.as_deref().unwrap(), ip(51))
                .unwrap()
                .1
                .role,
            Role::Operator
        );
        assert!(a.lookup(&tok).is_some(), "sessions survive the rearm");
    }

    #[test]
    fn rearm_is_pin_mode_only_and_status_hides_pins() {
        let (a, _) = Auth::new(true, true).unwrap();
        assert!(a.rearm().is_err());
        assert_eq!(a.pairing_status().mode, PairingMode::Code);
        let (p, c) = pin_auth(false, true, PIN_WINDOW_DEFAULT);
        assert!(c.viewer.is_none(), "loopback viewers do not pair");
        let st = serde_json::to_string(&p.pairing_status()).unwrap();
        assert!(!st.contains(c.operator.as_deref().unwrap()));
        let (n, c) = pin_auth(false, false, PIN_WINDOW_DEFAULT);
        assert!(c.viewer.is_none() && c.operator.is_none());
        assert_eq!(n.pairing_status().state, "not_required");
    }
}
