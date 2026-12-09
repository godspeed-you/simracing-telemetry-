//! Canonical trace hashing of replay output (determinism evidence, F05).

use sha2::{Digest, Sha256};
use telemetry_core::hash::to_hex;
use telemetry_core::source::{EndReason, GapReason, SourceEvent};

/// Incremental SHA-256 over a canonical binary encoding of events.
/// Headers contribute schema version, epoch, mode and session ID only.
#[derive(Debug, Default)]
pub struct TraceHasher {
    h: Sha256,
    events: u64,
    samples: u64,
}

impl TraceHasher {
    pub fn new() -> Self {
        Self::default()
    }

    fn tag(&mut self, t: u8) {
        self.h.update([t]);
    }

    fn i64(&mut self, v: i64) {
        self.h.update(v.to_le_bytes());
    }

    fn str(&mut self, s: &str) {
        self.i64(s.len() as i64);
        self.h.update(s.as_bytes());
    }

    pub fn update(&mut self, ev: &SourceEvent) {
        self.events += 1;
        match ev {
            SourceEvent::Header(h) => {
                self.tag(1);
                self.i64(i64::from(h.schema_version.major));
                self.i64(i64::from(h.schema_version.minor));
                self.i64(i64::from(h.epoch));
                self.str(&format!("{:?}", h.mode));
                self.str(h.session.id.as_str());
            }
            SourceEvent::Samples(v) => {
                self.tag(2);
                self.i64(v.len() as i64);
                for s in v {
                    self.samples += 1;
                    self.h.update(s.seq.to_le_bytes());
                    self.h.update(s.epoch.to_le_bytes());
                    self.h.update(s.channel.to_le_bytes());
                    self.i64(s.t_ns);
                    self.i64(s.source_t_ns.unwrap_or(i64::MIN));
                    self.h.update(s.value.to_bits().to_le_bytes());
                    self.h.update([s.validity as u8]);
                }
            }
            SourceEvent::Gap {
                channels,
                from_ns,
                to_ns,
                reason,
            } => {
                self.tag(3);
                match channels {
                    None => self.i64(-1),
                    Some(c) => {
                        self.i64(c.len() as i64);
                        for x in c {
                            self.i64(i64::from(*x));
                        }
                    }
                }
                self.i64(*from_ns);
                self.i64(*to_ns);
                self.tag(match reason {
                    GapReason::Injected => 0,
                    GapReason::SourceGap => 1,
                    GapReason::Overflow => 2,
                    GapReason::Disconnect => 3,
                });
            }
            SourceEvent::Disconnected { at_ns } => {
                self.tag(4);
                self.i64(*at_ns);
            }
            SourceEvent::Paused { at_ns } => {
                self.tag(5);
                self.i64(*at_ns);
            }
            SourceEvent::Resumed { at_ns } => {
                self.tag(6);
                self.i64(*at_ns);
            }
            SourceEvent::Seeked { from_ns, to_ns } => {
                self.tag(7);
                self.i64(*from_ns);
                self.i64(*to_ns);
            }
            SourceEvent::SpeedChanged { speed } => {
                self.tag(8);
                self.str(speed);
            }
            SourceEvent::Looped { iteration } => {
                self.tag(9);
                self.i64(i64::from(*iteration));
            }
            SourceEvent::Ended { reason } => {
                self.tag(10);
                match reason {
                    EndReason::Completed => self.tag(0),
                    EndReason::Cancelled => self.tag(1),
                    EndReason::Error(e) => {
                        self.tag(2);
                        self.str(e);
                    }
                }
            }
        }
    }

    pub fn events(&self) -> u64 {
        self.events
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    pub fn finish(self) -> String {
        to_hex(&self.h.finalize())
    }
}
