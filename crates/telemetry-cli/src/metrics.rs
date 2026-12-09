//! Process resource metrics (Linux `/proc`; other platforms report none).
//!
//! CPU time is read from `/proc/self/stat` (utime + stime, in clock ticks)
//! assuming `USER_HZ = 100`, the fixed value on Linux x86_64/aarch64. Peak
//! RSS is `VmHWM` from `/proc/self/status`.

use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default)]
pub struct Snapshot {
    pub cpu_ticks: Option<u64>,
    pub rss_kib: Option<u64>,
    pub hwm_kib: Option<u64>,
}

fn status_field(status: &str, key: &str) -> Option<u64> {
    status
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
}

impl Snapshot {
    pub fn take() -> Self {
        let stat = std::fs::read_to_string("/proc/self/stat").ok();
        let cpu = stat.as_deref().and_then(|s| {
            // Fields after the ")" of the command name.
            let rest = &s[s.rfind(')')? + 2..];
            let f: Vec<&str> = rest.split_whitespace().collect();
            let ut: u64 = f.get(11)?.parse().ok()?;
            let st: u64 = f.get(12)?.parse().ok()?;
            Some(ut + st)
        });
        let status = std::fs::read_to_string("/proc/self/status").ok();
        Snapshot {
            cpu_ticks: cpu,
            rss_kib: status.as_deref().and_then(|s| status_field(s, "VmRSS:")),
            hwm_kib: status.as_deref().and_then(|s| status_field(s, "VmHWM:")),
        }
    }
}

pub fn delta_json(a: &Snapshot, b: &Snapshot, wall: Duration) -> Value {
    let cpu_s = match (a.cpu_ticks, b.cpu_ticks) {
        (Some(x), Some(y)) => Some(y.saturating_sub(x) as f64 / 100.0),
        _ => None,
    };
    json!({
        "cpu_s": cpu_s,
        "cpu_percent_of_one_core": cpu_s.map(|c| if wall.as_secs_f64() > 0.0 { 100.0 * c / wall.as_secs_f64() } else { 0.0 }),
        "rss_mib_end": b.rss_kib.map(|k| k as f64 / 1024.0),
        "peak_rss_mib": b.hwm_kib.map(|k| k as f64 / 1024.0),
        "source": if b.cpu_ticks.is_some() { "/proc (USER_HZ=100)" } else { "unavailable on this platform" },
    })
}
