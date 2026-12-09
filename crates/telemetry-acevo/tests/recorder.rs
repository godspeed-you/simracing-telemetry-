//! Synthetic raw-recorder tests (no game, no real ABI).

use std::io;
use std::sync::atomic::AtomicBool;
use telemetry_acevo::raw::{FrameKind, ReadIssue, read_all};
use telemetry_acevo::recorder::{RecordLimits, Region, Ticker, record};
use telemetry_acevo::region::{
    Consistency, CounterSpec, MemRegion, RecorderConfig, RegionSource, RegionSpec,
};

const PERIOD: u64 = 10_000_000; // 100 Hz

/// Deterministic ticker that also plays the producer: on every tick it
/// advances the region counter by `steps[tick]` and writes a pattern.
struct Script {
    now: u64,
    tick: usize,
    steps: Vec<i32>,
    late_at: Option<usize>,
    region: MemRegion,
}

impl Ticker for Script {
    fn now_ns(&self) -> u64 {
        self.now
    }
    fn sleep_until(&mut self, t: u64) {
        self.now = self.now.max(t);
        if self.late_at == Some(self.tick) {
            self.now += 5 * PERIOD;
        }
        let step = self.steps.get(self.tick).copied().unwrap_or(1);
        let tick = self.tick as u8;
        self.region.write(|d| {
            let c = i32::from_le_bytes([d[0], d[1], d[2], d[3]]) + step;
            d[..4].copy_from_slice(&c.to_le_bytes());
            for b in &mut d[4..] {
                *b = tick;
            }
        });
        self.tick += 1;
    }
}

fn cfg(counter: bool) -> RecorderConfig {
    RecorderConfig {
        schema_label: "synthetic-test".into(),
        game_build: None,
        regions: vec![RegionSpec {
            id: "synthetic".into(),
            mapping_name: "Local\\simtel-synthetic".into(),
            counter: counter.then_some(CounterSpec {
                offset: 0,
                width: 4,
            }),
            max_bytes: 4096,
        }],
    }
}

fn limits(ticks: u64) -> RecordLimits {
    RecordLimits {
        max_ticks: Some(ticks),
        ..RecordLimits::default()
    }
}

#[test]
fn records_snapshots_gaps_unchanged_and_overruns() {
    let region = MemRegion::new(1024);
    let mut t = Script {
        now: 0,
        tick: 0,
        steps: vec![1, 1, 0, 3, 1, 1, 1, 1],
        late_at: Some(5),
        region: region.clone(),
    };
    let stop = AtomicBool::new(false);
    let (buf, sum) = record(
        Vec::new(),
        &cfg(true),
        &[Region { source: &region }],
        &limits(8),
        &mut t,
        &stop,
    )
    .unwrap();
    assert_eq!(sum.ticks, 8);
    assert_eq!(sum.unchanged, 1);
    assert_eq!(sum.counter_gaps, 1);
    assert_eq!(sum.overruns, 1);
    assert_eq!(sum.snapshots, 7);
    assert_eq!(sum.end_reason, "tick limit");
    let rec = read_all(&buf[..], 1 << 30).unwrap();
    assert!(rec.issue.is_none());
    assert_eq!(rec.header.regions[0].observed_size, 1024);
    assert_eq!(rec.header.schema_label, "synthetic-test");
    assert_eq!(rec.frames.len() as u64, sum.frames);
    assert_eq!(rec.frames.last().unwrap().kind, FrameKind::End);
    assert!(rec.frames.windows(2).all(|w| w[1].seq > w[0].seq));
    assert!(rec.frames.windows(2).all(|w| w[1].mono_ns >= w[0].mono_ns));
    let snaps: Vec<_> = rec
        .frames
        .iter()
        .filter(|f| f.kind == FrameKind::Snapshot)
        .collect();
    // Payload is the exact region content at snapshot time.
    assert_eq!(snaps[0].payload.len(), 1024);
    assert_eq!(&snaps[0].payload[..4], &1i32.to_le_bytes());
    assert!(snaps[0].payload[4..].iter().all(|&b| b == 0));
    assert!(snaps[1].payload[4..].iter().all(|&b| b == 1));
    assert!(
        snaps
            .iter()
            .all(|f| f.consistency == Consistency::CounterStable)
    );
    let gap = rec
        .frames
        .iter()
        .find(|f| f.kind == FrameKind::CounterGap)
        .unwrap();
    assert_eq!(gap.counter, Some(5));
    assert_eq!(gap.payload, 2i64.to_le_bytes());
}

#[test]
fn without_counter_consistency_is_unchecked() {
    let region = MemRegion::new(64);
    let mut t = Script {
        now: 0,
        tick: 0,
        steps: vec![],
        late_at: None,
        region: region.clone(),
    };
    let (buf, sum) = record(
        Vec::new(),
        &cfg(false),
        &[Region { source: &region }],
        &limits(3),
        &mut t,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(sum.snapshots, 3);
    let rec = read_all(&buf[..], 1 << 20).unwrap();
    assert!(
        rec.frames
            .iter()
            .filter(|f| f.kind == FrameKind::Snapshot)
            .all(|f| f.consistency == Consistency::Unchecked && f.counter.is_none())
    );
}

struct Broken;
impl RegionSource for Broken {
    fn size(&self) -> usize {
        16
    }
    fn copy_into(&self, _: &mut [u8]) -> io::Result<()> {
        Err(io::Error::other("mapping vanished"))
    }
    fn read_counter(&self, _: &CounterSpec) -> Option<i64> {
        None
    }
}

#[test]
fn unavailable_regions_are_recorded_explicitly() {
    let mut t = Script {
        now: 0,
        tick: 0,
        steps: vec![],
        late_at: None,
        region: MemRegion::new(16),
    };
    let (buf, sum) = record(
        Vec::new(),
        &cfg(true),
        &[Region { source: &Broken }],
        &limits(2),
        &mut t,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(sum.unavailable, 2);
    let rec = read_all(&buf[..], 1 << 20).unwrap();
    let u: Vec<_> = rec
        .frames
        .iter()
        .filter(|f| f.kind == FrameKind::Unavailable)
        .collect();
    assert_eq!(u.len(), 2);
    assert_eq!(u[0].payload, b"mapping vanished");
}

#[test]
fn truncation_and_corruption_are_reported() {
    let region = MemRegion::new(512);
    let mut t = Script {
        now: 0,
        tick: 0,
        steps: vec![],
        late_at: None,
        region: region.clone(),
    };
    let (buf, _) = record(
        Vec::new(),
        &cfg(true),
        &[Region { source: &region }],
        &limits(5),
        &mut t,
        &AtomicBool::new(false),
    )
    .unwrap();
    let full = read_all(&buf[..], 1 << 20).unwrap();
    let cut = read_all(&buf[..buf.len() - 3], 1 << 20).unwrap();
    assert!(matches!(cut.issue, Some(ReadIssue::TruncatedTail { .. })));
    assert_eq!(cut.frames.len(), full.frames.len() - 1);
    let mut bad = buf.clone();
    let n = bad.len();
    bad[n - 3] ^= 0xff; // inside the End frame payload
    let c = read_all(&bad[..], 1 << 20).unwrap();
    assert!(matches!(c.issue, Some(ReadIssue::Corrupt { .. })));
    assert!(read_all(&b"nope"[..], 1 << 20).is_err());
    assert!(read_all(&buf[..], 10).is_err());
}

#[test]
fn stop_flag_and_limits() {
    let region = MemRegion::new(64);
    let mut t = Script {
        now: 0,
        tick: 0,
        steps: vec![],
        late_at: None,
        region: region.clone(),
    };
    let (_, sum) = record(
        Vec::new(),
        &cfg(true),
        &[Region { source: &region }],
        &RecordLimits::default(),
        &mut t,
        &AtomicBool::new(true),
    )
    .unwrap();
    assert_eq!((sum.ticks, sum.end_reason.as_str()), (0, "stopped"));
    let (_, sum) = record(
        Vec::new(),
        &cfg(true),
        &[Region { source: &region }],
        &RecordLimits {
            max_bytes: 300,
            ..RecordLimits::default()
        },
        &mut t,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(sum.end_reason, "byte limit");
    let bad = RecordLimits {
        rate_hz: 0,
        ..RecordLimits::default()
    };
    assert!(
        record(
            Vec::new(),
            &cfg(true),
            &[Region { source: &region }],
            &bad,
            &mut t,
            &AtomicBool::new(false)
        )
        .is_err()
    );
}

#[cfg(windows)]
#[test]
fn windows_named_mapping_roundtrip() {
    use telemetry_acevo::recorder::RealTicker;
    use telemetry_acevo::windows::NamedMapping;
    use telemetry_acevo::windows::test_support::OwnedMapping;
    let name = format!("Local\\simtel-test-{}", std::process::id());
    assert!(NamedMapping::open(&name).is_err(), "must not exist yet");
    let owned = OwnedMapping::create(&name, 8192).unwrap();
    owned.write(0, &7i32.to_le_bytes());
    owned.write(4, b"synthetic payload");
    let m = NamedMapping::open(&name).unwrap();
    assert!(m.size() >= 8192);
    let spec = CounterSpec {
        offset: 0,
        width: 4,
    };
    assert_eq!(m.read_counter(&spec), Some(7));
    let mut c = cfg(true);
    c.regions[0].mapping_name = name.clone();
    let (buf, sum) = record(
        Vec::new(),
        &c,
        &[Region { source: &m }],
        &RecordLimits {
            max_ticks: Some(5),
            ..RecordLimits::default()
        },
        &mut RealTicker::new(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(sum.ticks, 5);
    let rec = read_all(&buf[..], 1 << 30).unwrap();
    assert!(rec.issue.is_none());
    let snap = rec
        .frames
        .iter()
        .find(|f| f.kind == FrameKind::Snapshot)
        .unwrap();
    assert_eq!(&snap.payload[4..21], b"synthetic payload");
    assert_eq!(snap.counter, Some(7));
    // Counter does not move -> later ticks are "unchanged".
    assert_eq!(sum.unchanged, 4);
}
