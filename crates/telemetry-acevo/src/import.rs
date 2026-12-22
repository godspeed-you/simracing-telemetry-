//! Raw replay: verify a raw recording and decode it with the same decoder
//! and observation policy as live acquisition (ADR-0012 §5).
//!
//! The recording is streamed frame by frame; memory is bounded by the
//! decoded samples (limited) and the interval statistics (limited).

use crate::abi::RegionId;
use crate::decode::{Compat, DECODER_VERSION, DecodeOptions, DecodeStats, Decoder, Event, Obs};
use crate::raw::{FrameKind, RawReader, ReadIssue};
use crate::region::Consistency;
use crate::session::session_meta;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{self, Read};
use telemetry_core::hash::sha256_hex;
use telemetry_core::sample::{ChannelData, RawValues, SampleValidity, Timestamps, Validity};
use telemetry_core::session::{Session, SessionId, SourceFile};

/// The file a recording was read from (provenance only).
#[derive(Clone, Debug)]
pub struct FileInfo {
    pub file_name: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct ImportLimits {
    /// Decoded samples over all sessions of one recording.
    pub max_samples: u64,
    /// Sessions (segments) per recording.
    pub max_sessions: usize,
    /// Interval samples kept per region for the statistics.
    pub max_intervals: usize,
}

impl Default for ImportLimits {
    fn default() -> Self {
        ImportLimits {
            max_samples: 200_000_000,
            max_sessions: 64,
            max_intervals: 8_000_000,
        }
    }
}

/// Longest gap between two counter advances that still counts as the
/// producer running.
const ACTIVE_GAP_NS: u64 = 250_000_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Percentiles {
    pub count: usize,
    pub p50_us: u32,
    pub p95_us: u32,
    pub p99_us: u32,
    pub max_us: u32,
}

fn percentiles(v: &mut [u32]) -> Percentiles {
    if v.is_empty() {
        return Percentiles::default();
    }
    v.sort_unstable();
    let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    Percentiles {
        count: v.len(),
        p50_us: q(0.50),
        p95_us: q(0.95),
        p99_us: q(0.99),
        max_us: v[v.len() - 1],
    }
}

/// Per-region facts of a recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RegionReport {
    pub id: String,
    pub mapping_name: String,
    /// Sizes from the header (version 1) or `RegionOpened` frames:
    /// `[observed, captured]`. Mapping view sizes, not structure sizes.
    pub sizes: Vec<[u64; 2]>,
    pub snapshots: u64,
    pub unchanged: u64,
    pub unavailable: u64,
    pub inconsistent: u64,
    /// Observations (snapshot or unchanged) per second, over the time
    /// covered by consecutive observations (unavailable periods excluded).
    pub observed_hz: f64,
    /// Observations whose bytes differ from the previous one, per second
    /// of the same time: the rate of new information actually captured.
    pub unique_hz: f64,
    pub unique: u64,
    /// Interval between successive observations.
    pub interval: Percentiles,
    /// First and last value of the frame counter, when recorded.
    pub counter_first: Option<i64>,
    pub counter_last: Option<i64>,
    /// Counter advance per second while the producer was updating (gaps
    /// between advances longer than 250 ms, i.e. paused or frozen periods,
    /// are excluded): an estimate of the producer's update rate, not of
    /// what was captured.
    pub counter_hz: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionReport {
    pub id: String,
    pub car: String,
    pub track: String,
    pub layout: String,
    pub build: String,
    pub synthetic: bool,
    /// Capture time of the first sample, seconds from the first frame.
    pub start_s: f64,
    pub duration_s: f64,
    pub channels: usize,
    pub samples: u64,
    pub invalid_samples: u64,
    pub producer_resets: u64,
}

/// Verification and decoding result of one recording.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RawReport {
    pub format_version: u16,
    pub producer: String,
    pub schema_label: String,
    pub requested_hz: u32,
    pub capture_mode: Option<String>,
    pub host_os: String,
    pub frames: u64,
    pub frame_kinds: BTreeMap<String, u64>,
    pub span_s: f64,
    /// `None`: every frame verified (checksum, structure, sequence).
    pub issue: Option<String>,
    /// Ends with an `End` frame and has no issue.
    pub complete: bool,
    pub end_reason: Option<String>,
    /// Frame sequence numbers and capture times never decrease.
    pub monotonic: bool,
    pub overruns: u64,
    pub max_late_ms: f64,
    pub recorder_gaps: u64,
    pub lost_observations: u64,
    pub regions: Vec<RegionReport>,
    /// Decoding was attempted (the regions are the three AC EVO regions).
    pub decoded: bool,
    pub compat: Option<Compat>,
    pub abi: Option<String>,
    pub decoder: String,
    pub decode_stats: Option<DecodeStats>,
    pub sessions: Vec<SessionReport>,
    pub notes: Vec<String>,
}

struct Segment {
    identity: crate::decode::NativeIdentity,
    unverified: bool,
    profile: &'static crate::abi::AbiProfile,
    descriptors: Vec<telemetry_core::channel::ChannelDescriptor>,
    /// Capture time of the first sample: the session's time origin.
    t0: Option<i64>,
    ts: Vec<Vec<i64>>,
    values: Vec<Vec<f64>>,
    validity: Vec<Option<Vec<SampleValidity>>>,
    invalid: u64,
    resets: u64,
    samples: u64,
    last_t: i64,
}

struct RegionAcc {
    rep: RegionReport,
    region: Option<RegionId>,
    prev: Vec<u8>,
    have_prev: bool,
    /// Previous observation, reset by an unavailable period.
    last_ns: Option<u64>,
    /// Time covered by consecutive observations (no unavailable periods).
    covered_ns: u64,
    pairs: u64,
    unique_pairs: u64,
    last_counter: Option<i64>,
    counter_advance: i64,
    /// Time between successive counter advances that were at most
    /// [`ACTIVE_GAP_NS`] apart (paused and frozen periods excluded).
    active_ns: u64,
    /// Capture time of the last counter advance.
    last_advance_ns: Option<u64>,
    intervals: Vec<u32>,
}

/// Verify and (when the regions are the AC EVO regions) decode a
/// recording. Returns the decoded sessions, one per connected segment
/// with a stable identity, and the report.
pub fn decode_recording<R: Read>(
    rd: &mut RawReader<R>,
    file: &FileInfo,
    opts: DecodeOptions,
    limits: &ImportLimits,
    decode: bool,
) -> io::Result<(Vec<Session>, RawReport)> {
    let version = rd.version();
    let header = rd.header().clone();
    let mut notes = Vec::new();
    let mut regs: Vec<RegionAcc> = header
        .regions
        .iter()
        .map(|r| RegionAcc {
            rep: RegionReport {
                id: r.id.clone(),
                mapping_name: r.mapping_name.clone(),
                sizes: if r.observed_size > 0 {
                    vec![[r.observed_size as u64, r.captured_size as u64]]
                } else {
                    Vec::new()
                },
                ..RegionReport::default()
            },
            region: RegionId::from_id(&r.id),
            prev: Vec::new(),
            have_prev: false,
            last_ns: None,
            covered_ns: 0,
            pairs: 0,
            unique_pairs: 0,
            last_counter: None,
            counter_advance: 0,
            active_ns: 0,
            last_advance_ns: None,
            intervals: Vec::new(),
        })
        .collect();
    let all_known = RegionId::ALL
        .iter()
        .all(|r| regs.iter().filter(|a| a.region == Some(*r)).count() == 1)
        && regs.len() == 3;
    let decode = decode && all_known;
    if !all_known {
        notes.push(
            "the recording does not contain exactly the regions physics, graphics and static: verified only, not decoded"
                .to_string(),
        );
    }
    let mut dec = Decoder::new(opts);
    let mut seen_compat: Option<Compat> = None;
    let mut seen_abi: Option<String> = None;
    let mut events = Vec::new();
    let mut segments: Vec<Segment> = Vec::new();
    let mut total_samples = 0u64;
    let mut limit_hit = false;
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let (mut frames, mut overruns, mut max_late, mut gaps, mut lost) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut first_ns, mut last_ns) = (None::<u64>, 0u64);
    let mut last_seq = None::<u64>;
    let mut monotonic = true;
    let mut end_reason = None;
    let mut issue = None;
    let u64_at = |p: &[u8], o: usize| {
        p.get(o..o + 8)
            .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    };
    loop {
        let f = match rd.next_frame()? {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(i) => {
                issue = Some(match i {
                    ReadIssue::TruncatedTail { offset } => {
                        format!("truncated tail at byte {offset}: the last frame is incomplete")
                    }
                    ReadIssue::Corrupt { offset, detail } => {
                        format!("corrupt at byte {offset}: {detail}")
                    }
                });
                break;
            }
        };
        frames += 1;
        *kinds.entry(format!("{:?}", f.kind)).or_insert(0) += 1;
        if last_seq.is_some_and(|s| f.seq <= s) || f.mono_ns < last_ns {
            monotonic = false;
        }
        last_seq = Some(f.seq);
        first_ns.get_or_insert(f.mono_ns);
        last_ns = last_ns.max(f.mono_ns);
        let ri = usize::from(f.region);
        match f.kind {
            FrameKind::End => {
                end_reason = Some(String::from_utf8_lossy(&f.payload).into_owned());
                continue;
            }
            FrameKind::Overrun => {
                overruns += 1;
                max_late = max_late.max(u64_at(&f.payload, 0).unwrap_or(0));
                continue;
            }
            FrameKind::RecorderGap => {
                gaps += 1;
                lost += u64_at(&f.payload, 0).unwrap_or(0);
                continue;
            }
            FrameKind::CounterGap => continue,
            _ => {}
        }
        let Some(a) = regs.get_mut(ri) else {
            issue = Some(format!(
                "frame {} names region {ri}, which the header does not have",
                f.seq
            ));
            break;
        };
        match f.kind {
            FrameKind::RegionOpened => {
                if let (Some(o), Some(c)) = (u64_at(&f.payload, 0), u64_at(&f.payload, 8))
                    && a.rep.sizes.len() < 64
                    && a.rep.sizes.last() != Some(&[o, c])
                {
                    a.rep.sizes.push([o, c]);
                }
                a.have_prev = false;
            }
            FrameKind::Unavailable => {
                a.rep.unavailable += 1;
                a.have_prev = false;
                a.last_ns = None;
                a.last_counter = None;
                a.last_advance_ns = None;
                if decode && let Some(r) = a.region {
                    dec.observe(r, f.mono_ns, Obs::Unavailable, &mut events);
                }
            }
            FrameKind::Snapshot | FrameKind::Unchanged => {
                let unchanged = f.kind == FrameKind::Unchanged;
                let mut unique = false;
                if unchanged {
                    a.rep.unchanged += 1;
                    if !a.have_prev {
                        // nothing to reconstruct from: cannot be decoded
                        continue;
                    }
                } else {
                    a.rep.snapshots += 1;
                    if !a.have_prev || a.prev != f.payload {
                        a.rep.unique += 1;
                        unique = true;
                    }
                    a.prev.clear();
                    a.prev.extend_from_slice(&f.payload);
                    a.have_prev = true;
                }
                if f.consistency == Consistency::Inconsistent {
                    a.rep.inconsistent += 1;
                }
                // The frame's counter if the recorder stored one, else the
                // ledger's counter field of an identified region.
                let counter = f.counter.or_else(|| {
                    let off = dec
                        .profile()
                        .zip(a.region)
                        .and_then(|(p, r)| p.region(r).counter)?;
                    let b = a.prev.get(off..off + 4)?;
                    Some(i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])))
                });
                if let Some(c) = counter {
                    a.rep.counter_first.get_or_insert(c);
                    a.rep.counter_last = Some(c);
                }
                if let Some(l) = a.last_ns {
                    let dt = f.mono_ns.saturating_sub(l);
                    a.covered_ns += dt;
                    a.pairs += 1;
                    a.unique_pairs += u64::from(unique);
                    if let (Some(p), Some(c)) = (a.last_counter, counter) {
                        // 32-bit wrapping advance; a reset counts as zero
                        let d = (c as i32).wrapping_sub(p as i32);
                        if d > 0 {
                            match a.last_advance_ns {
                                Some(la) if f.mono_ns.saturating_sub(la) <= ACTIVE_GAP_NS => {
                                    a.counter_advance += i64::from(d);
                                    a.active_ns += f.mono_ns - la;
                                }
                                _ => {}
                            }
                            a.last_advance_ns = Some(f.mono_ns);
                        }
                    }
                    if a.intervals.len() < limits.max_intervals {
                        a.intervals
                            .push(u32::try_from(dt / 1000).unwrap_or(u32::MAX));
                    }
                }
                a.last_counter = counter;
                a.last_ns = Some(f.mono_ns);
                if decode && let Some(r) = a.region {
                    dec.observe(
                        r,
                        f.mono_ns,
                        Obs::Bytes {
                            bytes: &a.prev,
                            consistent: f.consistency != Consistency::Inconsistent,
                        },
                        &mut events,
                    );
                }
            }
            _ => {}
        }
        if decode && !matches!(dec.compat(), Compat::Unknown | Compat::NoSession) {
            if seen_compat.as_ref() != Some(dec.compat()) {
                seen_compat = Some(dec.compat().clone());
            }
            if let Some(p) = dec.profile() {
                seen_abi = Some(p.id.to_string());
            }
        }
        for ev in events.drain(..) {
            match ev {
                Event::Session {
                    identity,
                    reason,
                    unverified,
                    ..
                } => {
                    let same = segments
                        .last()
                        .is_some_and(|s| s.identity == identity && s.unverified == unverified);
                    if reason == crate::decode::StartReason::ProducerReset && same {
                        if let Some(s) = segments.last_mut() {
                            s.resets += 1;
                        }
                        continue;
                    }
                    if segments.len() >= limits.max_sessions {
                        limit_hit = true;
                        continue;
                    }
                    let Some(profile) = dec.profile() else {
                        continue;
                    };
                    let descriptors = dec.descriptors();
                    let n = descriptors.len();
                    segments.push(Segment {
                        identity,
                        unverified,
                        profile,
                        descriptors,
                        t0: None,
                        ts: vec![Vec::new(); n],
                        values: vec![Vec::new(); n],
                        validity: vec![None; n],
                        invalid: 0,
                        resets: 0,
                        samples: 0,
                        last_t: 0,
                    });
                }
                Event::Samples(v) => {
                    if limit_hit || total_samples + v.len() as u64 > limits.max_samples {
                        limit_hit = true;
                        continue;
                    }
                    let Some(s) = segments.last_mut() else {
                        continue;
                    };
                    total_samples += v.len() as u64;
                    let t0 = *s.t0.get_or_insert(v.first().map_or(0, |x| x.t_ns));
                    for x in v {
                        let c = x.channel as usize;
                        if c >= s.ts.len() {
                            continue;
                        }
                        if x.validity != SampleValidity::Valid {
                            s.invalid += 1;
                            let n = s.values[c].len();
                            s.validity[c].get_or_insert_with(|| vec![SampleValidity::Valid; n]);
                        }
                        if let Some(val) = s.validity[c].as_mut() {
                            val.push(x.validity);
                        }
                        s.ts[c].push(x.t_ns - t0);
                        s.values[c].push(x.value);
                        s.samples += 1;
                        s.last_t = x.t_ns;
                    }
                }
                Event::Gap { .. } | Event::Disconnected { .. } | Event::State { .. } => {}
            }
        }
    }
    if limit_hit {
        notes.push(
            "a decoding limit (samples or sessions) was reached: the decoded sessions are incomplete".into(),
        );
    }
    let span_ns = last_ns.saturating_sub(first_ns.unwrap_or(last_ns));
    let mut region_reports = Vec::new();
    for mut a in regs {
        if a.covered_ns > 0 {
            let s = a.covered_ns as f64 / 1e9;
            a.rep.observed_hz = a.pairs as f64 / s;
            a.rep.unique_hz = a.unique_pairs as f64 / s;
            if a.active_ns > 0 {
                a.rep.counter_hz = Some(a.counter_advance as f64 / (a.active_ns as f64 / 1e9));
            }
        }
        a.rep.interval = percentiles(&mut a.intervals);
        region_reports.push(a.rep);
    }
    let mut sessions = Vec::new();
    let mut reports = Vec::new();
    for (k, mut s) in segments.into_iter().enumerate() {
        if s.samples == 0 {
            continue;
        }
        let id = if k == 0 {
            SessionId::from_source_sha256(&file.sha256)
        } else {
            SessionId::from_source_sha256(&sha256_hex(format!("{}:{k}", file.sha256).as_bytes()))
        };
        let t0 = s.t0.unwrap_or(0);
        let duration = s.last_t - t0;
        let mut meta_src = BTreeMap::new();
        meta_src.insert("acevo.capture_t0_ns".to_string(), t0.to_string());
        meta_src.insert("acevo.segment".to_string(), k.to_string());
        meta_src.insert(
            "acevo.requested_hz".to_string(),
            header.sample_rate_hz.to_string(),
        );
        meta_src.insert("acevo.raw_format_version".to_string(), version.to_string());
        meta_src.insert("acevo.producer_resets".to_string(), s.resets.to_string());
        let mut descriptors = s.descriptors;
        let mut channels = Vec::with_capacity(descriptors.len());
        for (c, d) in descriptors.iter_mut().enumerate() {
            d.sample_count = s.values[c].len() as u64;
        }
        for (c, d) in descriptors.iter().enumerate() {
            channels.push(ChannelData {
                descriptor: d.clone(),
                timestamps: Timestamps::Explicit(std::mem::take(&mut s.ts[c])),
                raw: RawValues::F64(std::mem::take(&mut s.values[c])),
                validity: match s.validity[c].take() {
                    Some(v) => Validity::PerSample(v),
                    None => Validity::AllValid,
                },
            });
        }
        let mut extra = Vec::new();
        if s.resets > 0 {
            extra.push(format!(
                "{} producer reset(s) inside this session (counter restarted; values around them may be transient)",
                s.resets
            ));
        }
        if issue.is_some() || end_reason.is_none() {
            extra.push(
                "decoded from an incomplete recording (no End frame or a damaged tail)".into(),
            );
        }
        let meta = session_meta(
            id.clone(),
            s.profile,
            &s.identity,
            s.unverified,
            descriptors,
            vec![SourceFile {
                role: "primary".into(),
                file_name: file.file_name.clone(),
                sha256: file.sha256.clone(),
                size: file.size,
                status: if issue.is_some() {
                    "partial".into()
                } else {
                    "parsed".into()
                },
            }],
            duration,
            extra,
            meta_src,
        );
        reports.push(SessionReport {
            id: id.as_str().to_string(),
            car: s.identity.car.clone(),
            track: s.identity.track.clone(),
            layout: s.identity.layout.clone(),
            build: s.identity.build.clone(),
            synthetic: s.identity.synthetic,
            start_s: t0 as f64 / 1e9,
            duration_s: duration as f64 / 1e9,
            channels: channels.len(),
            samples: s.samples,
            invalid_samples: s.invalid,
            producer_resets: s.resets,
        });
        sessions.push(Session { meta, channels });
    }
    let complete = issue.is_none() && end_reason.is_some();
    if issue.is_none() && end_reason.is_none() {
        notes.push(
            "no End frame: the recording was interrupted; all complete frames were read".into(),
        );
    }
    let report = RawReport {
        format_version: version,
        producer: header.producer.clone(),
        schema_label: header.schema_label.clone(),
        requested_hz: header.sample_rate_hz,
        capture_mode: header.capture_mode.clone(),
        host_os: header.host_os.clone(),
        frames,
        frame_kinds: kinds,
        span_s: span_ns as f64 / 1e9,
        issue,
        complete,
        end_reason,
        monotonic,
        overruns,
        max_late_ms: max_late as f64 / 1e6,
        recorder_gaps: gaps,
        lost_observations: lost,
        regions: region_reports,
        decoded: decode,
        compat: decode.then(|| seen_compat.unwrap_or_else(|| dec.compat().clone())),
        abi: seen_abi,
        decoder: DECODER_VERSION.to_string(),
        decode_stats: decode.then(|| dec.stats.clone()),
        sessions: reports,
        notes,
    };
    Ok((sessions, report))
}
