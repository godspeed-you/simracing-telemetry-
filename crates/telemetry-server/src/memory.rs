//! Process allocator configuration of `simtel serve` (ADR-0011, CR-016).
//!
//! With default settings glibc keeps freed memory in per-thread arenas and
//! raises its mmap threshold after large frees, so the large, short-lived
//! buffers of reference preparation and comparison rebuilds stayed
//! resident: the 30-minute serve soak grew from 150 MiB after warm-up to
//! 236 MiB. A fixed 128 KiB mmap threshold, two arenas and a trim after
//! comparison work keep it bounded (docs/evidence/SPEC-003B.md §3.5).
//!
//! Contract:
//! * Only `simtel serve` calls [`tune_process`], as its first action,
//!   before the async runtime and its thread pools exist.
//! * A parameter the operator configured through `MALLOC_MMAP_THRESHOLD_`,
//!   `MALLOC_ARENA_MAX` or `GLIBC_TUNABLES` (`glibc.malloc.mmap_threshold`,
//!   `glibc.malloc.arena_max`) is left alone.
//! * `mallopt` returns 1 on success and 0 when glibc rejects the value; the
//!   outcome per parameter is kept ([`config`]) and reported in the
//!   diagnostics. A rejection leaves glibc's default in effect (correct,
//!   only less memory-efficient).
//! * [`release_free`] runs only on the comparison worker or a blocking
//!   worker, never under the hub lock and never on an async worker.
//! * Other targets (Windows, musl, macOS) keep their allocator; both
//!   functions are no-ops there. Allocator settings do not change any
//!   computed value or replay trace.

use std::sync::OnceLock;

/// Outcome of one allocator parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    /// Set by `simtel serve`.
    Applied,
    /// Configured by the operator (environment or `GLIBC_TUNABLES`); left
    /// untouched.
    OperatorOverride,
    /// glibc rejected the value; its default stays in effect.
    Rejected,
    /// Not a Linux/glibc target: nothing is tuned.
    UnsupportedTarget,
    /// `tune_process` was not called (library use, other commands).
    NotConfigured,
}

/// What [`tune_process`] did, for diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AllocatorConfig {
    pub target: &'static str,
    pub mmap_threshold: Setting,
    pub arena_max: Setting,
}

static CONFIG: OnceLock<AllocatorConfig> = OnceLock::new();

const TARGET: &str = if cfg!(all(target_os = "linux", target_env = "gnu")) {
    "linux-glibc"
} else {
    "system-default"
};

/// Whether `GLIBC_TUNABLES` (`name=value:name=value`) sets `name`.
pub fn tunable_set(tunables: Option<&str>, name: &str) -> bool {
    tunables.is_some_and(|t| {
        t.split(':')
            .any(|kv| kv.split('=').next().map(str::trim) == Some(name))
    })
}

/// Whether the operator configured a parameter through its environment
/// variable or the corresponding tunable.
pub fn operator_configured(env_var_set: bool, tunables: Option<&str>, tunable: &str) -> bool {
    env_var_set || tunable_set(tunables, tunable)
}

/// Apply the allocator parameters once (later calls return the first
/// result). Call before the runtime starts its threads.
pub fn tune_process() -> AllocatorConfig {
    *CONFIG.get_or_init(apply)
}

/// The configuration in effect (`NotConfigured` before [`tune_process`]).
pub fn config() -> AllocatorConfig {
    CONFIG.get().copied().unwrap_or(AllocatorConfig {
        target: TARGET,
        mmap_threshold: Setting::NotConfigured,
        arena_max: Setting::NotConfigured,
    })
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn apply() -> AllocatorConfig {
    use std::env::var_os;
    let tunables = std::env::var("GLIBC_TUNABLES").ok();
    let t = tunables.as_deref();
    // SAFETY (both calls): mallopt takes two integers, only changes
    // allocator parameters and may be called at any time; its return value
    // (1 = applied, 0 = rejected) is recorded.
    let mmap_threshold = if operator_configured(
        var_os("MALLOC_MMAP_THRESHOLD_").is_some(),
        t,
        "glibc.malloc.mmap_threshold",
    ) {
        Setting::OperatorOverride
    } else {
        #[allow(unsafe_code)]
        let rc = unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024) };
        if rc == 1 {
            Setting::Applied
        } else {
            Setting::Rejected
        }
    };
    let arena_max = if operator_configured(
        var_os("MALLOC_ARENA_MAX").is_some(),
        t,
        "glibc.malloc.arena_max",
    ) {
        Setting::OperatorOverride
    } else {
        #[allow(unsafe_code)]
        let rc = unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
        if rc == 1 {
            Setting::Applied
        } else {
            Setting::Rejected
        }
    };
    AllocatorConfig {
        target: TARGET,
        mmap_threshold,
        arena_max,
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn apply() -> AllocatorConfig {
    AllocatorConfig {
        target: TARGET,
        mmap_threshold: Setting::UnsupportedTarget,
        arena_max: Setting::UnsupportedTarget,
    }
}

/// Return free allocator pages to the operating system. Call on the
/// comparison worker or a blocking worker after large transient work,
/// never under the hub lock. Its result (whether anything was released) is
/// informational and ignored.
pub fn release_free() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: malloc_trim takes an integer, locks the arenas itself and
        // only releases memory that is not allocated; it is thread-safe and
        // has no effect on live allocations.
        #[allow(unsafe_code)]
        let _ = unsafe { libc::malloc_trim(0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunables_are_parsed_by_name() {
        let t = Some("glibc.malloc.arena_max=4:glibc.malloc.tcache_count=0");
        assert!(tunable_set(t, "glibc.malloc.arena_max"));
        assert!(!tunable_set(t, "glibc.malloc.mmap_threshold"));
        assert!(!tunable_set(None, "glibc.malloc.arena_max"));
        assert!(!tunable_set(
            Some("glibc.malloc.arena_max_x=1"),
            "glibc.malloc.arena_max"
        ));
        assert!(tunable_set(
            Some("glibc.malloc.mmap_threshold=65536"),
            "glibc.malloc.mmap_threshold"
        ));
    }

    #[test]
    fn operator_settings_take_precedence() {
        assert!(operator_configured(true, None, "glibc.malloc.arena_max"));
        assert!(operator_configured(
            false,
            Some("glibc.malloc.arena_max=8"),
            "glibc.malloc.arena_max"
        ));
        assert!(!operator_configured(
            false,
            Some("glibc.malloc.top_pad=0"),
            "glibc.malloc.arena_max"
        ));
    }

    #[test]
    fn not_configured_until_tuned() {
        // the test process never calls tune_process
        let c = config();
        assert_eq!(c.mmap_threshold, Setting::NotConfigured);
        assert_eq!(c.arena_max, Setting::NotConfigured);
        release_free(); // harmless anywhere
    }
}
