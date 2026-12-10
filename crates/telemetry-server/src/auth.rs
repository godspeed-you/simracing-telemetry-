//! Pairing codes, server-side sessions, roles and rate limits
//! (SPEC-002 §5, ADR-0004 §4).
//!
//! * Pairing codes have 128 bits from the OS CSPRNG. Only their SHA-256 is kept.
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

/// Codes generated at startup, shown once on the server terminal.
#[derive(Clone, Debug, Default)]
pub struct PairingCodes {
    pub viewer: Option<String>,
    pub operator: Option<String>,
}

#[derive(Debug)]
pub struct Auth {
    /// LAN mode: viewers must pair.
    pub pairing_required: bool,
    pub control_enabled: bool,
    viewer_code: Option<TokenHash>,
    operator_code: Option<TokenHash>,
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
    /// Create the auth state and the codes to print. `pairing_required` is LAN
    /// mode; `control_enabled` is `--browser-control`.
    pub fn new(
        pairing_required: bool,
        control_enabled: bool,
    ) -> Result<(Auth, PairingCodes), AuthError> {
        let mut codes = PairingCodes::default();
        let mut viewer_code = None;
        let mut operator_code = None;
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
        Ok((
            Auth {
                pairing_required,
                control_enabled,
                viewer_code,
                operator_code,
                sessions: Mutex::new(HashMap::new()),
                limiter: Mutex::new(Limiter::default()),
                pairing_failures: AtomicU64::new(0),
            },
            codes,
        ))
    }

    /// Exchange a pairing code for a session. Returns `(token, view)`.
    pub fn pair(&self, code: &str, ip: IpAddr) -> Result<(String, SessionView), AuthError> {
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
}
