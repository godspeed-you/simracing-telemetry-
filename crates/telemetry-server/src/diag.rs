//! Process resource figures for diagnostics (Linux `/proc/self`; `null`
//! elsewhere).

/// `{"rss_bytes": .., "cpu_seconds": ..}` or `null` when unavailable.
pub fn process() -> serde_json::Value {
    match (rss_bytes(), cpu_seconds()) {
        (Some(r), Some(c)) => serde_json::json!({"rss_bytes": r, "cpu_seconds": c}),
        (Some(r), None) => serde_json::json!({"rss_bytes": r, "cpu_seconds": null}),
        _ => serde_json::Value::Null,
    }
}

/// Resident set size from `/proc/self/status` (`VmRSS`).
pub fn rss_bytes() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = s.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// User + system CPU time from `/proc/self/stat` (fields 14 and 15, in
/// USER_HZ = 100 ticks per second, the fixed Linux ABI value for /proc).
pub fn cpu_seconds() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The command name may contain spaces; fields start after the last ')'.
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = f.get(11)?.parse().ok()?;
    let stime: u64 = f.get(12)?.parse().ok()?;
    Some((utime + stime) as f64 / 100.0)
}
