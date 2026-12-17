//! glibc allocator settings for the long-running server process.
//!
//! With default settings glibc keeps freed memory in per-thread arenas and
//! raises its mmap threshold after large frees, so the large, short-lived
//! buffers of reference preparation and comparison rebuilds (blocking
//! workers) stay resident: the 30-minute serve soak grew from 150 MiB after
//! warm-up to 236 MiB. A fixed 128 KiB mmap threshold, two arenas and a trim
//! after each comparison reload keep it bounded
//! (docs/evidence/SPEC-003B.md §3.5). Settings the operator passes through
//! the documented glibc environment variables win.
//!
//! Other targets (Windows, musl, macOS) keep their allocator unchanged; both
//! functions are no-ops there.

/// Apply the allocator parameters. Call once, before the runtime starts.
pub fn tune_process() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::env::var_os;
        // SAFETY (both calls): mallopt takes two integers, only changes
        // allocator parameters and may be called at any time; a 0 return
        // (value rejected) leaves the default, which is acceptable.
        if var_os("MALLOC_MMAP_THRESHOLD_").is_none() {
            #[allow(unsafe_code)]
            let _ = unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024) };
        }
        if var_os("MALLOC_ARENA_MAX").is_none() {
            #[allow(unsafe_code)]
            let _ = unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
        }
    }
}

/// Return free allocator pages to the operating system. Call on a blocking
/// worker after large transient work, never under the hub lock.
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
