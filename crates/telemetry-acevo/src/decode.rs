//! Versioned decoder: region observations to canonical samples (ADR-0012).
//!
//! The decoder is a pure state machine over the observation sequence. Live
//! acquisition and raw replay feed it the same observations and therefore
//! get the same samples, states and discontinuities. It has no I/O, no
//! clock and no platform dependency.

use crate::abi::{AbiProfile, Confidence, Field, PROFILES, RegionId, Repr};
use serde::Serialize;
use telemetry_core::channel::{
    Cadence, CanonicalMapping, ChannelDescriptor, ChannelStatus, Provenance, QualityFlag,
    ScalarType, Scope, SourceConversion,
};
use telemetry_core::sample::SampleValidity;
use telemetry_core::source::{GapReason, LiveState, Sample};
use telemetry_core::units::{Affine, Unit, UnitResolution, resolve_source_unit};

/// Decoder version, stored with every decoded session. Bump on any change
/// of the channel table or the observation policy.
pub const DECODER_VERSION: &str = "acevo-decoder-2";
/// No new physics observation for this long while readable: stale.
pub const STALE_NS: u64 = 500_000_000;
/// How long a session start waits for a readable car model text. After
/// that the session starts with an unknown car: a session must not depend
/// on one text field of the graphics region.
pub const CAR_WAIT_NS: u64 = 2_000_000_000;

/// Unit of a decoded channel.
#[derive(Clone, Copy, Debug)]
enum UnitDef {
    /// A unit string of the core unit table.
    Table(&'static str),
    /// A unit the core table has no string for (label, unit, scale to SI).
    Custom(&'static str, Unit, f64),
    /// No SI interpretation: shown raw with this label.
    Raw(&'static str),
}

/// One decoded channel: a ledger field element and how it is presented.
#[derive(Clone, Copy, Debug)]
pub struct ChannelDef {
    pub id: &'static str,
    pub name: &'static str,
    /// Ledger key.
    pub field: &'static str,
    /// Element of an array field.
    pub index: usize,
    /// Added to the stored value (gear index to canonical gear).
    offset: f64,
    unit: UnitDef,
    pub canonical: Option<&'static str>,
    scope: Scope,
    /// Inclusive valid range of the stored value; outside is `Invalid`.
    range: (f64, f64),
}

#[allow(clippy::too_many_arguments)]
const fn ch(
    id: &'static str,
    name: &'static str,
    field: &'static str,
    index: usize,
    unit: UnitDef,
    canonical: Option<&'static str>,
    scope: Scope,
    range: (f64, f64),
) -> ChannelDef {
    ChannelDef {
        id,
        name,
        field,
        index,
        offset: 0.0,
        unit,
        canonical,
        scope,
        range,
    }
}

use Scope::{Vehicle, WheelFl, WheelFr, WheelRl, WheelRr};
use UnitDef::{Custom, Raw, Table};

const RATIO: UnitDef = Custom("ratio", Unit::Ratio, 1.0);
const FLAG: UnitDef = Custom("bool", Unit::Boolean, 1.0);
const PEDAL: (f64, f64) = (-0.001, 1.001);

/// Channel table of `acevo-decoder-2`. A channel is produced only while
/// its field's confidence class allows decoding (ADR-0012 §3).
static CHANNELS: &[ChannelDef] = &[
    ch(
        "acevo.speed",
        "Speed",
        "physics.speed_kmh",
        0,
        Table("km/h"),
        Some("vehicle.speed"),
        Vehicle,
        (0.0, 1000.0),
    ),
    ch(
        "acevo.rpm",
        "Engine speed",
        "physics.rpm",
        0,
        Table("rpm"),
        Some("engine.rpm"),
        Vehicle,
        (0.0, 50_000.0),
    ),
    ChannelDef {
        offset: -1.0,
        ..ch(
            "acevo.gear",
            "Gear",
            "physics.gear",
            0,
            Custom("gear", Unit::Integer, 1.0),
            Some("gearbox.gear"),
            Vehicle,
            (0.0, 20.0),
        )
    },
    ch(
        "acevo.throttle",
        "Throttle",
        "physics.throttle",
        0,
        RATIO,
        Some("input.throttle"),
        Vehicle,
        PEDAL,
    ),
    ch(
        "acevo.brake",
        "Brake",
        "physics.brake",
        0,
        RATIO,
        Some("input.brake"),
        Vehicle,
        PEDAL,
    ),
    ch(
        "acevo.steer_input",
        "Steering input (normalized)",
        "physics.steer",
        0,
        Raw("normalized"),
        None,
        Vehicle,
        (-100.0, 100.0),
    ),
    ch(
        "acevo.g_lat",
        "Lateral acceleration",
        "physics.acc_lat",
        0,
        Table("G"),
        Some("accel.lateral"),
        Vehicle,
        (-50.0, 50.0),
    ),
    ch(
        "acevo.g_vert",
        "Vertical acceleration",
        "physics.acc_vert",
        0,
        Table("G"),
        Some("accel.vertical"),
        Vehicle,
        (-50.0, 50.0),
    ),
    ch(
        "acevo.g_lon",
        "Longitudinal acceleration",
        "physics.acc_lon",
        0,
        Table("G"),
        Some("accel.longitudinal"),
        Vehicle,
        (-50.0, 50.0),
    ),
    ch(
        "acevo.tyre_pressure_fl",
        "Tyre pressure FL",
        "physics.tyre_pressure",
        0,
        Table("psi"),
        Some("wheel.fl.pressure"),
        WheelFl,
        (1.0, 200.0),
    ),
    ch(
        "acevo.tyre_pressure_fr",
        "Tyre pressure FR",
        "physics.tyre_pressure",
        1,
        Table("psi"),
        Some("wheel.fr.pressure"),
        WheelFr,
        (1.0, 200.0),
    ),
    ch(
        "acevo.tyre_pressure_rl",
        "Tyre pressure RL",
        "physics.tyre_pressure",
        2,
        Table("psi"),
        Some("wheel.rl.pressure"),
        WheelRl,
        (1.0, 200.0),
    ),
    ch(
        "acevo.tyre_pressure_rr",
        "Tyre pressure RR",
        "physics.tyre_pressure",
        3,
        Table("psi"),
        Some("wheel.rr.pressure"),
        WheelRr,
        (1.0, 200.0),
    ),
    ch(
        "acevo.susp_travel_fl",
        "Suspension travel FL",
        "physics.suspension_travel",
        0,
        Table("m"),
        Some("wheel.fl.travel"),
        WheelFl,
        (-2.0, 2.0),
    ),
    ch(
        "acevo.susp_travel_fr",
        "Suspension travel FR",
        "physics.suspension_travel",
        1,
        Table("m"),
        Some("wheel.fr.travel"),
        WheelFr,
        (-2.0, 2.0),
    ),
    ch(
        "acevo.susp_travel_rl",
        "Suspension travel RL",
        "physics.suspension_travel",
        2,
        Table("m"),
        Some("wheel.rl.travel"),
        WheelRl,
        (-2.0, 2.0),
    ),
    ch(
        "acevo.susp_travel_rr",
        "Suspension travel RR",
        "physics.suspension_travel",
        3,
        Table("m"),
        Some("wheel.rr.travel"),
        WheelRr,
        (-2.0, 2.0),
    ),
    // From the electronics block of the graphics region: the physics copy
    // ramps through zero at respawns, this one does not.
    ch(
        "acevo.brake_bias",
        "Brake bias (front)",
        "graphics.electronics_brake_bias",
        0,
        RATIO,
        Some("setup.brake_bias"),
        Vehicle,
        (0.01, 0.99),
    ),
    ch(
        "acevo.fuel",
        "Fuel",
        "physics.fuel",
        0,
        Table("L"),
        Some("fuel.remaining"),
        Vehicle,
        (0.0, 1000.0),
    ),
    ch(
        "acevo.tc_active",
        "TC intervening",
        "physics.tc_active",
        0,
        FLAG,
        Some("assist.tc_active"),
        Vehicle,
        PEDAL,
    ),
    ch(
        "acevo.abs_active",
        "ABS intervening",
        "physics.abs_active",
        0,
        FLAG,
        Some("assist.abs_active"),
        Vehicle,
        PEDAL,
    ),
    ch(
        "acevo.slip_ratio_fl",
        "Slip ratio FL",
        "physics.slip_ratio",
        0,
        RATIO,
        Some("wheel.fl.slip_ratio"),
        WheelFl,
        (-100.0, 100.0),
    ),
    ch(
        "acevo.slip_ratio_fr",
        "Slip ratio FR",
        "physics.slip_ratio",
        1,
        RATIO,
        Some("wheel.fr.slip_ratio"),
        WheelFr,
        (-100.0, 100.0),
    ),
    ch(
        "acevo.slip_ratio_rl",
        "Slip ratio RL",
        "physics.slip_ratio",
        2,
        RATIO,
        Some("wheel.rl.slip_ratio"),
        WheelRl,
        (-100.0, 100.0),
    ),
    ch(
        "acevo.slip_ratio_rr",
        "Slip ratio RR",
        "physics.slip_ratio",
        3,
        RATIO,
        Some("wheel.rr.slip_ratio"),
        WheelRr,
        (-100.0, 100.0),
    ),
    ch(
        "acevo.tyre_air_temp_fl",
        "Tyre air temperature FL",
        "physics.tyre_air_temp",
        0,
        Table("°C"),
        None,
        WheelFl,
        (-50.0, 300.0),
    ),
    ch(
        "acevo.tyre_air_temp_fr",
        "Tyre air temperature FR",
        "physics.tyre_air_temp",
        1,
        Table("°C"),
        None,
        WheelFr,
        (-50.0, 300.0),
    ),
    ch(
        "acevo.tyre_air_temp_rl",
        "Tyre air temperature RL",
        "physics.tyre_air_temp",
        2,
        Table("°C"),
        None,
        WheelRl,
        (-50.0, 300.0),
    ),
    ch(
        "acevo.tyre_air_temp_rr",
        "Tyre air temperature RR",
        "physics.tyre_air_temp",
        3,
        Table("°C"),
        None,
        WheelRr,
        (-50.0, 300.0),
    ),
];

/// Compatibility of the observed producer (ADR-0012 §4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Compat {
    /// The static region has not been read yet.
    Unknown,
    /// The static region is readable but empty: no session loaded.
    NoSession,
    Supported {
        interface: String,
        build: String,
    },
    /// Known interface version, game build outside the tested list.
    UntestedBuild {
        interface: String,
        build: String,
    },
    Unsupported {
        reason: String,
    },
}

impl Compat {
    /// Short label for status displays and recordings.
    pub fn label(&self) -> &'static str {
        match self {
            Compat::Unknown => "unknown",
            Compat::NoSession => "no_session",
            Compat::Supported { .. } => "supported",
            Compat::UntestedBuild { .. } => "untested_build",
            Compat::Unsupported { .. } => "unsupported",
        }
    }
}

/// Session identity read from the regions. Never contains personal fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct NativeIdentity {
    pub interface: String,
    pub build: String,
    pub car: String,
    pub track: String,
    pub layout: String,
    /// The producer is the project's synthetic fixture generator.
    pub synthetic: bool,
}

/// Why a new epoch started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StartReason {
    Connected,
    IdentityChanged,
    ProducerReset,
}

/// Decoder output.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A new epoch begins; samples that follow belong to it.
    Session {
        epoch: u32,
        t_ns: i64,
        identity: NativeIdentity,
        reason: StartReason,
        /// Every channel of this epoch is unverified (untested build or
        /// provisional ledger).
        unverified: bool,
    },
    Samples(Vec<Sample>),
    Gap {
        from_ns: i64,
        to_ns: i64,
        reason: GapReason,
    },
    /// The physics region went away while a session was open.
    Disconnected {
        at_ns: i64,
    },
    State {
        state: LiveState,
        detail: String,
        at_ns: i64,
    },
}

/// One observation of a region.
#[derive(Clone, Copy, Debug)]
pub enum Obs<'a> {
    Bytes {
        bytes: &'a [u8],
        /// False when the update counter moved during every copy attempt.
        consistent: bool,
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DecodeOptions {
    /// Decode a known interface version of an untested game build; every
    /// channel is then unverified (ADR-0012 §4).
    pub accept_untested_build: bool,
}

/// Counters; all bounded integers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DecodeStats {
    /// Observations with bytes, per region (physics, graphics, static).
    pub observations: [u64; 3],
    /// Observations that differ from the previous one of the region.
    pub unique: [u64; 3],
    pub duplicates: [u64; 3],
    pub unavailable: [u64; 3],
    /// Shorter than the ledger extent.
    pub short: [u64; 3],
    /// Flagged inconsistent by the reader: recorded, not decoded.
    pub inconsistent: [u64; 3],
    /// Physics observations that are zero behind the counter.
    pub zero_filled: u64,
    /// Producer updates not observed (counter advanced by more than one).
    pub skipped_updates: u64,
    /// Bytes changed while the counter stayed the same (not decoded).
    pub same_counter_changed: u64,
    pub producer_resets: u64,
    pub sessions: u64,
    pub samples: u64,
    pub invalid_samples: u64,
    pub stale_periods: u64,
}

struct ChanRt {
    def: &'static ChannelDef,
    field: &'static Field,
    offset: usize,
    verified: bool,
}

fn region_ix(r: RegionId) -> usize {
    r as usize
}

fn all_zero(b: &[u8]) -> bool {
    b.iter().all(|&x| x == 0)
}

/// Fixed-size NUL-padded text. `None` unless every byte before the first
/// NUL is printable ASCII and at least one byte precedes it.
fn read_text(bytes: &[u8], f: &Field) -> Option<String> {
    let b = bytes.get(f.offset..f.end())?;
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let t = &b[..end];
    if t.is_empty() || !t.iter().all(|&c| (0x20..0x7f).contains(&c)) {
        return None;
    }
    Some(String::from_utf8_lossy(t).trim().to_string())
}

fn read_i32(bytes: &[u8], off: usize) -> Option<i32> {
    let b = bytes.get(off..off.checked_add(4)?)?;
    Some(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Stored numeric value of a field element, widened to f64.
fn read_num(bytes: &[u8], off: usize, repr: Repr) -> Option<f64> {
    let b = bytes.get(off..off.checked_add(repr.width())?)?;
    Some(match repr {
        Repr::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        Repr::I32 => f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        Repr::U32 => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        Repr::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
        Repr::U8 => f64::from(b[0]),
        Repr::Bool8 => f64::from(u8::from(b[0] != 0)),
        Repr::Char | Repr::U64Pair => return None,
    })
}

/// The decoder state machine.
pub struct Decoder {
    opts: DecodeOptions,
    profiles: &'static [&'static AbiProfile],
    profile: Option<&'static AbiProfile>,
    compat: Compat,
    chans: Vec<ChanRt>,
    origin_ns: Option<u64>,
    epoch: u32,
    seq: u64,
    /// Previous bytes per region (duplicate detection).
    last: [Vec<u8>; 3],
    /// A valid (long enough, non-empty) observation is held per region.
    have: [bool; 3],
    identity: NativeIdentity,
    open: Option<NativeIdentity>,
    last_counter: Option<i32>,
    last_new_ns: Option<u64>,
    last_sample_t: Option<i64>,
    /// Since when everything but the car model text has been ready.
    car_wait_from: Option<u64>,
    state: LiveState,
    detail: String,
    ever_seen: bool,
    pub stats: DecodeStats,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder")
            .field("compat", &self.compat)
            .field("state", &self.state)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    pub fn new(opts: DecodeOptions) -> Decoder {
        Decoder::with_profiles(opts, PROFILES)
    }

    /// A decoder over an explicit ledger list (tests).
    pub fn with_profiles(opts: DecodeOptions, profiles: &'static [&'static AbiProfile]) -> Decoder {
        Decoder {
            opts,
            profiles,
            profile: None,
            compat: Compat::Unknown,
            chans: Vec::new(),
            origin_ns: None,
            epoch: 0,
            seq: 0,
            last: Default::default(),
            have: [false; 3],
            identity: NativeIdentity::default(),
            open: None,
            last_counter: None,
            last_new_ns: None,
            last_sample_t: None,
            car_wait_from: None,
            state: LiveState::Waiting,
            detail: "no region observed yet".into(),
            ever_seen: false,
            stats: DecodeStats::default(),
        }
    }

    pub fn compat(&self) -> &Compat {
        &self.compat
    }

    pub fn state(&self) -> (LiveState, &str) {
        (self.state, &self.detail)
    }

    /// The ledger in use, once the static region identified one.
    pub fn profile(&self) -> Option<&'static AbiProfile> {
        self.profile
    }

    fn decodable(&self) -> bool {
        match self.compat {
            Compat::Supported { .. } => true,
            Compat::UntestedBuild { .. } => self.opts.accept_untested_build,
            _ => false,
        }
    }

    /// Whether every channel of the current session is unverified.
    fn unverified(&self) -> bool {
        matches!(self.compat, Compat::UntestedBuild { .. })
            || self.profile.is_some_and(|p| p.status == "provisional")
    }

    fn resolve_channels(&mut self) {
        self.chans.clear();
        let Some(p) = self.profile else { return };
        let unverified = self.unverified();
        for def in CHANNELS {
            let Some(field) = p.field(def.field) else {
                continue;
            };
            if !field.confidence.decodable() || field.personal || def.index >= field.count {
                continue;
            }
            self.chans.push(ChanRt {
                def,
                field,
                offset: field.offset + def.index * field.repr.width(),
                verified: !unverified && field.confidence.verified(),
            });
        }
    }

    /// Descriptors of the channels of the current session, in channel
    /// index order. Empty until a ledger is identified.
    pub fn descriptors(&self) -> Vec<ChannelDescriptor> {
        let abi = self.profile.map_or("", |p| p.id);
        self.chans
            .iter()
            .enumerate()
            .map(|(i, c)| descriptor(i as u32, c, abi))
            .collect()
    }

    fn set_state(&mut self, state: LiveState, detail: &str, at_ns: i64, out: &mut Vec<Event>) {
        if self.state != state || self.detail != detail {
            self.state = state;
            self.detail = detail.to_string();
            out.push(Event::State {
                state,
                detail: detail.to_string(),
                at_ns,
            });
        }
    }

    /// Identify the producer from a static observation.
    fn identify(&mut self, bytes: &[u8]) {
        let before = self.profile.map(|p| p.id);
        self.profile = None;
        self.compat = if all_zero(bytes) {
            Compat::NoSession
        } else {
            let mut found = Compat::Unsupported {
                reason: "the static region carries no interface version this build knows".into(),
            };
            for p in self.profiles {
                let (Some(fv), Some(fb)) =
                    (p.field("static.sm_version"), p.field("static.game_version"))
                else {
                    continue;
                };
                let Some(v) = read_text(bytes, fv) else {
                    continue;
                };
                if v != p.interface_version {
                    found = Compat::Unsupported {
                        reason: format!("interface version {v:?} is not in the ledger"),
                    };
                    continue;
                }
                if bytes.len() < p.region(RegionId::Static).extent {
                    found = Compat::Unsupported {
                        reason: "the static region is shorter than the ledger extent".into(),
                    };
                    break;
                }
                let Some(build) = read_text(bytes, fb) else {
                    found = Compat::Unsupported {
                        reason: "the game build string is missing or malformed".into(),
                    };
                    break;
                };
                self.profile = Some(p);
                found = if p.tested_builds.contains(&build.as_str()) {
                    Compat::Supported {
                        interface: v,
                        build,
                    }
                } else {
                    Compat::UntestedBuild {
                        interface: v,
                        build,
                    }
                };
                break;
            }
            found
        };
        if let (
            Some(p),
            Compat::Supported { interface, build } | Compat::UntestedBuild { interface, build },
        ) = (self.profile, &self.compat)
        {
            let text = |k: &str| {
                p.field(k)
                    .filter(|f| f.confidence.decodable())
                    .and_then(|f| read_text(bytes, f))
                    .unwrap_or_default()
            };
            self.identity.interface = interface.clone();
            self.identity.build = build.clone();
            self.identity.track = text("static.track");
            self.identity.layout = text("static.track_configuration");
        }
        if before != self.profile.map(|p| p.id) || self.chans.is_empty() {
            self.resolve_channels();
        }
    }

    fn extent(&self, r: RegionId) -> usize {
        // Before identification only the static region is interpreted.
        self.profile.map_or(0, |p| p.region(r).extent)
    }

    /// Feed one observation; events are appended to `out`.
    pub fn observe(&mut self, region: RegionId, mono_ns: u64, obs: Obs<'_>, out: &mut Vec<Event>) {
        let origin = *self.origin_ns.get_or_insert(mono_ns);
        let t = i64::try_from(mono_ns.saturating_sub(origin)).unwrap_or(i64::MAX);
        let r = region_ix(region);
        match obs {
            Obs::Unavailable => {
                self.stats.unavailable[r] += 1;
                self.have[r] = false;
                self.last[r].clear();
                if region == RegionId::Static {
                    self.compat = Compat::Unknown;
                    self.profile = None;
                }
                if self.open.is_some() {
                    // Any region going away ends the session: identity and
                    // data can no longer be attributed.
                    self.close(t, out);
                }
                let (s, d) = if self.ever_seen {
                    (
                        LiveState::Disconnected,
                        "the simulator's shared memory is gone",
                    )
                } else {
                    (LiveState::Waiting, "waiting for the simulator")
                };
                if !self.have.iter().any(|h| *h) {
                    self.set_state(s, d, t, out);
                }
            }
            Obs::Bytes { bytes, consistent } => {
                self.ever_seen = true;
                self.stats.observations[r] += 1;
                if !consistent {
                    self.stats.inconsistent[r] += 1;
                } else {
                    let duplicate = self.last[r] == bytes;
                    if duplicate {
                        self.stats.duplicates[r] += 1;
                    } else {
                        self.stats.unique[r] += 1;
                        self.last[r].clear();
                        self.last[r].extend_from_slice(bytes);
                    }
                    let mut fresh = None;
                    match region {
                        RegionId::Static => {
                            if !duplicate {
                                self.identify(bytes);
                            }
                            self.have[r] = self.profile.is_some();
                        }
                        RegionId::Graphics => {
                            self.graphics(bytes, duplicate);
                            if !duplicate && self.have[r] {
                                fresh = Some(false);
                            }
                        }
                        RegionId::Physics => fresh = self.physics(bytes, duplicate, mono_ns),
                    }
                    // Session transitions come first, so the observation
                    // that opens a session is already part of it.
                    if self.session(mono_ns, t, out)
                        && let Some(reset) = fresh
                    {
                        if reset {
                            self.start(t, StartReason::ProducerReset, out);
                        }
                        self.emit_samples(region, bytes, t, out);
                    }
                }
                self.live_state(mono_ns, t, out);
            }
        }
    }

    fn graphics(&mut self, bytes: &[u8], duplicate: bool) {
        let r = region_ix(RegionId::Graphics);
        let ext = self.extent(RegionId::Graphics);
        if ext == 0 || bytes.len() < ext {
            if ext != 0 {
                self.stats.short[r] += 1;
            }
            self.have[r] = false;
            return;
        }
        if duplicate && self.have[r] {
            return;
        }
        let car = self
            .profile
            .and_then(|p| p.field("graphics.car_model"))
            .filter(|f| f.confidence.decodable())
            .and_then(|f| read_text(bytes, f));
        // An all-zero graphics region means "no session"; an unreadable
        // car model text alone does not (the car is then unknown).
        self.have[r] = !all_zero(&bytes[..ext]);
        let c = car.unwrap_or_default();
        self.identity.synthetic = c.starts_with("SYNTHETIC");
        self.identity.car = c;
    }

    /// Validate a physics observation and follow its counter. Returns
    /// `Some(producer_reset)` when it carries new data to decode.
    fn physics(&mut self, bytes: &[u8], duplicate: bool, mono_ns: u64) -> Option<bool> {
        let r = region_ix(RegionId::Physics);
        let Some(p) = self.profile else {
            self.have[r] = false;
            return None;
        };
        let ext = p.region(RegionId::Physics).extent;
        if bytes.len() < ext {
            self.stats.short[r] += 1;
            self.have[r] = false;
            return None;
        }
        let coff = p.region(RegionId::Physics).counter;
        let body_from = coff.map_or(0, |c| c + 4);
        if all_zero(&bytes[body_from..ext]) {
            if !duplicate {
                self.stats.zero_filled += 1;
            }
            self.have[r] = false;
            return None;
        }
        self.have[r] = true;
        if duplicate {
            return None;
        }
        let counter = coff.and_then(|c| read_i32(bytes, c));
        let mut reset = false;
        if let (Some(prev), Some(c)) = (self.last_counter, counter) {
            // Wrapping difference: a wrap of the 32-bit counter is +1.
            let d = c.wrapping_sub(prev);
            if d == 0 {
                // Bytes changed while the producer did not step: observed
                // only around respawns (zero or ramping values). Not a
                // producer update: counted, never decoded.
                self.stats.same_counter_changed += 1;
                return None;
            } else if d > 1 {
                self.stats.skipped_updates += (d - 1) as u64;
            } else if d < 0 {
                self.stats.producer_resets += 1;
                reset = true;
            }
        }
        self.last_counter = counter;
        self.last_new_ns = Some(mono_ns);
        Some(reset)
    }

    /// Samples of the channels of `region` from one new observation of
    /// it, with that observation's capture time.
    fn emit_samples(&mut self, region: RegionId, bytes: &[u8], t: i64, out: &mut Vec<Event>) {
        let physics = region == RegionId::Physics;
        if physics
            && self.state == LiveState::Stale
            && let Some(from) = self.last_sample_t
        {
            out.push(Event::Gap {
                from_ns: from,
                to_ns: t,
                reason: GapReason::SourceGap,
            });
        }
        let mut v = Vec::with_capacity(self.chans.len());
        for (i, c) in self.chans.iter().enumerate() {
            if c.field.region != region {
                continue;
            }
            let raw = read_num(bytes, c.offset, c.field.repr);
            let (value, validity) = match raw {
                Some(x) if x.is_finite() && x >= c.def.range.0 && x <= c.def.range.1 => {
                    (x + c.def.offset, SampleValidity::Valid)
                }
                _ => {
                    self.stats.invalid_samples += 1;
                    (f64::NAN, SampleValidity::Invalid)
                }
            };
            v.push(Sample {
                seq: self.seq,
                epoch: self.epoch,
                channel: i as u32,
                t_ns: t,
                source_t_ns: None,
                value,
                validity,
            });
            self.seq += 1;
        }
        if v.is_empty() {
            return;
        }
        self.stats.samples += v.len() as u64;
        if physics {
            self.last_sample_t = Some(t);
        }
        out.push(Event::Samples(v));
    }

    fn start(&mut self, t: i64, reason: StartReason, out: &mut Vec<Event>) {
        self.epoch = self.epoch.wrapping_add(1);
        self.stats.sessions += 1;
        self.open = Some(self.identity.clone());
        self.last_sample_t = None;
        out.push(Event::Session {
            epoch: self.epoch,
            t_ns: t,
            identity: self.identity.clone(),
            reason,
            unverified: self.unverified(),
        });
    }

    fn close(&mut self, t: i64, out: &mut Vec<Event>) {
        if self.open.take().is_some() {
            out.push(Event::Disconnected { at_ns: t });
        }
        self.last_counter = None;
        self.last_new_ns = None;
    }

    /// Why nothing may be decoded right now, if so.
    fn refusal(&self) -> Option<(LiveState, String)> {
        match &self.compat {
            Compat::Unsupported { reason } => Some((LiveState::Unsupported, reason.clone())),
            Compat::UntestedBuild { build, .. } if !self.opts.accept_untested_build => Some((
                LiveState::Unsupported,
                format!(
                    "game build {build} is not in the tested list of the ledger (pass --accept-untested-build to decode it as unverified)"
                ),
            )),
            Compat::Unknown | Compat::NoSession => Some((
                LiveState::Waiting,
                "the simulator is running without a loaded session".into(),
            )),
            _ => None,
        }
    }

    /// Session transitions after an observation. Returns whether a
    /// session is open.
    fn session(&mut self, mono_ns: u64, t: i64, out: &mut Vec<Event>) -> bool {
        if self.refusal().is_some() {
            self.close(t, out);
            self.car_wait_from = None;
            return false;
        }
        let ready = self.decodable() && self.have.iter().all(|h| *h);
        if !ready {
            self.car_wait_from = None;
            return self.open.is_some();
        }
        match &self.open {
            None => {
                // Give the car model text a moment to appear, then start
                // without it rather than never.
                let since = *self.car_wait_from.get_or_insert(mono_ns);
                if !self.identity.car.is_empty() || mono_ns.saturating_sub(since) >= CAR_WAIT_NS {
                    self.start(t, StartReason::Connected, out);
                }
            }
            Some(id) if *id != self.identity => {
                // A car text that only disappears is not a new session.
                let lost_car_only = self.identity.car.is_empty()
                    && NativeIdentity {
                        car: String::new(),
                        synthetic: false,
                        ..id.clone()
                    } == NativeIdentity {
                        synthetic: false,
                        ..self.identity.clone()
                    };
                if !lost_car_only {
                    self.start(t, StartReason::IdentityChanged, out);
                }
            }
            Some(_) => {}
        }
        self.open.is_some()
    }

    /// The source state after an observation.
    fn live_state(&mut self, mono_ns: u64, t: i64, out: &mut Vec<Event>) {
        if let Some((state, detail)) = self.refusal() {
            self.set_state(state, &detail, t, out);
            return;
        }
        if self.open.is_none() {
            self.set_state(
                LiveState::Waiting,
                "the simulator is running without a loaded session",
                t,
                out,
            );
            return;
        }
        let stale = self
            .last_new_ns
            .is_none_or(|n| mono_ns.saturating_sub(n) > STALE_NS);
        if stale {
            if self.state != LiveState::Stale {
                self.stats.stale_periods += 1;
            }
            self.set_state(
                LiveState::Stale,
                "no new physics data (paused, in a menu, or the simulator stopped updating)",
                t,
                out,
            );
        } else {
            self.set_state(
                LiveState::Live,
                "pause and replay are not distinguished yet (session-status field unvalidated)",
                t,
                out,
            );
        }
    }
}

fn descriptor(index: u32, c: &ChanRt, abi: &str) -> ChannelDescriptor {
    let (source_unit, unit) = match c.def.unit {
        Table(s) => (s, resolve_source_unit(s)),
        Custom(label, unit, scale) => (
            label,
            Some(UnitResolution {
                unit,
                to_si: Affine { scale, offset: 0.0 },
                table_version: DECODER_VERSION.to_string(),
                caveat: None,
            }),
        ),
        Raw(label) => (label, None),
    };
    let rule = format!("{}:{}", c.def.field, c.def.index);
    let mut quality = Vec::new();
    if unit.is_none() {
        quality.push(QualityFlag::UnitUnknown);
    }
    if let Some(u) = &unit
        && let Some(note) = &u.caveat
    {
        quality.push(QualityFlag::UnitCaveat { note: note.clone() });
    }
    if c.def.canonical.is_some() && !c.verified {
        quality.push(QualityFlag::MappingUnverified { rule: rule.clone() });
    }
    if !c.field.uncertainty.is_empty() {
        quality.push(QualityFlag::Note {
            note: format!("open: {}", c.field.uncertainty),
        });
    }
    let mut source_fields = serde_json::Map::new();
    source_fields.insert("ledger_key".into(), c.def.field.into());
    source_fields.insert(
        "confidence".into(),
        serde_json::to_value(c.field.confidence).unwrap_or_default(),
    );
    ChannelDescriptor {
        index,
        id: c.def.id.to_string(),
        display_name: c.def.name.to_string(),
        source_name: if c.field.count > 1 {
            format!("{}[{}]", c.def.field, c.def.index)
        } else {
            c.def.field.to_string()
        },
        source_short_name: String::new(),
        source_unit: source_unit.to_string(),
        unit,
        scalar_type: Some(ScalarType::F64),
        conversion: SourceConversion::Identity,
        scope: c.def.scope,
        cadence: Cadence::Irregular,
        provenance: Provenance::Measured {
            source: "acevo-shm".into(),
        },
        status: ChannelStatus::Available,
        canonical: c.def.canonical.map(|id| CanonicalMapping {
            canonical_id: id.to_string(),
            rule_id: rule,
            mapping_version: format!("{abi} {DECODER_VERSION}"),
            verified: c.verified,
        }),
        quality,
        sample_count: 0,
        source_fields,
    }
}

/// The channel table, for the ledger report.
pub fn channel_table() -> &'static [ChannelDef] {
    CHANNELS
}

/// Rows of the channel support matrix for a ledger: channel id, name,
/// ledger key, unit label, canonical id, confidence, produced.
pub fn support_matrix(p: &AbiProfile) -> Vec<serde_json::Value> {
    CHANNELS
        .iter()
        .map(|c| {
            let f = p.field(c.field);
            let conf = f.map(|f| f.confidence);
            serde_json::json!({
                "id": c.id,
                "name": c.name,
                "field": c.field,
                "index": c.index,
                "unit": match c.unit { Table(s) | Custom(s, ..) | Raw(s) => s },
                "canonical": c.canonical,
                "confidence": conf,
                "produced": conf.is_some_and(Confidence::decodable),
                "verified": conf.is_some_and(Confidence::verified) && p.status != "provisional",
            })
        })
        .collect()
}
