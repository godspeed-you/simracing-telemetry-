//! Vehicle positions and the position frame (protocol v2 extension
//! `track-1`, binary message type 3; `docs/PROTOCOL-003.md` §7).

/// Most vehicles per frame.
pub const MAX_VEHICLES: usize = 60;
pub const POS_VERSION: u8 = 2;
pub const MSG_POSITIONS: u8 = 3;
pub const POS_HEADER_LEN: usize = 36;
pub const POS_VEHICLE_LEN: usize = 24;
pub const MAX_POS_FRAME: usize = POS_HEADER_LEN + MAX_VEHICLES * POS_VEHICLE_LEN;
/// Frame flag: first frame after a discontinuity of the whole stream
/// (epoch, session, geometry); clients drop trails and interpolation.
pub const FRAME_RESET: u16 = 1;

/// Quality of a position (never "verified" for current sources).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum PosQuality {
    Unavailable = 0,
    /// Generated test data.
    Synthetic = 1,
    /// Native simulator data whose semantics are not validated.
    Unverified = 2,
    /// Independently verified.
    Verified = 3,
}

/// One vehicle at the frame time. Missing values are `None`, never zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehiclePosition {
    pub id: u8,
    /// Map coordinates (m, geometry coordinate system); `None`: unavailable.
    pub xy: Option<[f32; 2]>,
    /// rad, convention of the coordinate system.
    pub heading: Option<f32>,
    /// Normalized track progress 0..1 (drawn only with a validated mapping).
    pub progress: Option<f32>,
    pub race_pos: Option<u8>,
    pub in_pit: Option<bool>,
    /// Age of the newest source sample at the frame time.
    pub age_ms: u32,
    pub stale: bool,
    /// Do not connect to this vehicle's previous position.
    pub discontinuity: bool,
    pub quality: PosQuality,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PositionFrame {
    pub epoch: u32,
    pub geometry_tag: u32,
    pub seq: u64,
    pub t_ns: i64,
    pub reset: bool,
    /// Index into `vehicles` of the own vehicle.
    pub own: Option<usize>,
    pub vehicles: Vec<VehiclePosition>,
}

/// First four bytes of a hex content id as the frame's geometry tag.
pub fn geometry_tag(content_id: &str) -> u32 {
    u32::from_str_radix(content_id.get(..8).unwrap_or("0"), 16).unwrap_or(0)
}

const F_VALID: u8 = 1;
const F_STALE: u8 = 2;
const F_DISC: u8 = 4;
const F_HEADING: u8 = 8;
const F_PROGRESS: u8 = 16;
const F_RACEPOS: u8 = 32;
const F_PIT_KNOWN: u8 = 64;
const F_IN_PIT: u8 = 128;

/// Encode into `out` (cleared). At most `MAX_VEHICLES` are written.
pub fn encode(f: &PositionFrame, out: &mut Vec<u8>) -> usize {
    out.clear();
    let n = f.vehicles.len().min(MAX_VEHICLES);
    let len = POS_HEADER_LEN + n * POS_VEHICLE_LEN;
    out.reserve(len);
    out.push(POS_VERSION);
    out.push(MSG_POSITIONS);
    out.extend_from_slice(&(if f.reset { FRAME_RESET } else { 0 }).to_le_bytes());
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&f.epoch.to_le_bytes());
    out.extend_from_slice(&f.geometry_tag.to_le_bytes());
    out.extend_from_slice(&f.seq.to_le_bytes());
    out.extend_from_slice(&f.t_ns.to_le_bytes());
    out.push(n as u8);
    out.push(f.own.filter(|&o| o < n).map_or(255, |o| o as u8));
    out.extend_from_slice(&0u16.to_le_bytes());
    for v in &f.vehicles[..n] {
        let mut fl = 0u8;
        if v.xy.is_some() {
            fl |= F_VALID;
        }
        if v.stale {
            fl |= F_STALE;
        }
        if v.discontinuity {
            fl |= F_DISC;
        }
        if v.heading.is_some() {
            fl |= F_HEADING;
        }
        if v.progress.is_some() {
            fl |= F_PROGRESS;
        }
        if v.race_pos.is_some() {
            fl |= F_RACEPOS;
        }
        if let Some(p) = v.in_pit {
            fl |= F_PIT_KNOWN;
            if p {
                fl |= F_IN_PIT;
            }
        }
        out.push(v.id);
        out.push(fl);
        out.push(v.race_pos.unwrap_or(0));
        out.push(v.quality as u8);
        let [x, y] = v.xy.unwrap_or([f32::NAN, f32::NAN]);
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out.extend_from_slice(&v.heading.unwrap_or(f32::NAN).to_le_bytes());
        out.extend_from_slice(&v.progress.unwrap_or(f32::NAN).to_le_bytes());
        out.extend_from_slice(&v.age_ms.to_le_bytes());
    }
    debug_assert_eq!(out.len(), len);
    len
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Short,
    Version,
    Type,
    Flags,
    Length,
    TooMany,
    Own,
    Reserved,
    Quality,
    Invalid,
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn f32le(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Strict decoder (mirrors `web/src/lib/track/posframe.ts`).
pub fn decode(b: &[u8]) -> Result<PositionFrame, DecodeError> {
    if b.len() < POS_HEADER_LEN {
        return Err(DecodeError::Short);
    }
    if b.len() > MAX_POS_FRAME {
        return Err(DecodeError::Length);
    }
    if b[0] != POS_VERSION {
        return Err(DecodeError::Version);
    }
    if b[1] != MSG_POSITIONS {
        return Err(DecodeError::Type);
    }
    let flags = u16::from_le_bytes([b[2], b[3]]);
    if flags & !FRAME_RESET != 0 {
        return Err(DecodeError::Flags);
    }
    let n = b[32] as usize;
    if n > MAX_VEHICLES {
        return Err(DecodeError::TooMany);
    }
    if u32le(b, 4) as usize != b.len() || b.len() != POS_HEADER_LEN + n * POS_VEHICLE_LEN {
        return Err(DecodeError::Length);
    }
    let own = match b[33] {
        255 => None,
        o if (o as usize) < n => Some(o as usize),
        _ => return Err(DecodeError::Own),
    };
    if b[34] != 0 || b[35] != 0 {
        return Err(DecodeError::Reserved);
    }
    let mut vehicles = Vec::with_capacity(n);
    for k in 0..n {
        let o = POS_HEADER_LEN + k * POS_VEHICLE_LEN;
        let fl = b[o + 1];
        let quality = match b[o + 3] {
            0 => PosQuality::Unavailable,
            1 => PosQuality::Synthetic,
            2 => PosQuality::Unverified,
            3 => PosQuality::Verified,
            _ => return Err(DecodeError::Quality),
        };
        let (x, y) = (f32le(b, o + 4), f32le(b, o + 8));
        let xy = if fl & F_VALID != 0 {
            if !x.is_finite() || !y.is_finite() {
                return Err(DecodeError::Invalid);
            }
            Some([x, y])
        } else {
            None
        };
        let opt = |bit: u8, v: f32| -> Result<Option<f32>, DecodeError> {
            if fl & bit == 0 {
                Ok(None)
            } else if v.is_finite() {
                Ok(Some(v))
            } else {
                Err(DecodeError::Invalid)
            }
        };
        vehicles.push(VehiclePosition {
            id: b[o],
            xy,
            heading: opt(F_HEADING, f32le(b, o + 12))?,
            progress: opt(F_PROGRESS, f32le(b, o + 16))?,
            race_pos: (fl & F_RACEPOS != 0).then_some(b[o + 2]),
            in_pit: (fl & F_PIT_KNOWN != 0).then_some(fl & F_IN_PIT != 0),
            age_ms: u32le(b, o + 20),
            stale: fl & F_STALE != 0,
            discontinuity: fl & F_DISC != 0,
            quality,
        });
    }
    Ok(PositionFrame {
        epoch: u32le(b, 8),
        geometry_tag: u32le(b, 12),
        seq: u64::from_le_bytes(b[16..24].try_into().map_err(|_| DecodeError::Short)?),
        t_ns: i64::from_le_bytes(b[24..32].try_into().map_err(|_| DecodeError::Short)?),
        reset: flags & FRAME_RESET != 0,
        own,
        vehicles,
    })
}
