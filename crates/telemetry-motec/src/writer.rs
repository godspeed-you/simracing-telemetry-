//! Minimal LD writer for **synthetic test fixtures**.
//!
//! Files produced here follow the same community-documented layout the
//! reader uses. They exist to exercise the reader, storage and replay with
//! known values. They are *not* claimed to be loadable by MoTeC i2 and are
//! always marked synthetic in the header (device type `SYNTH`, comment
//! starting with `SYNTHETIC TEST DATA`).

use crate::ld::{HEADER_MARKER, HEADER_SIZE};
use telemetry_core::channel::ScalarType;
use telemetry_core::sample::RawValues;

pub const SYNTHETIC_DEVICE: &str = "SYNTH";
pub const SYNTHETIC_COMMENT: &str = "SYNTHETIC TEST DATA";

const EVENT_SIZE: usize = 64 + 64 + 1024 + 2;
const VENUE_SIZE: usize = 64 + 1034 + 2;
const VEHICLE_SIZE: usize = 64 + 128 + 4 + 32 + 32;
/// Channel record size written (reader follows pointers, so any size >= 84 works).
pub const CHANNEL_RECORD_SIZE: usize = 124;

#[derive(Clone, Debug)]
pub struct WriterHeader {
    pub device_type: String,
    pub device_serial: u32,
    pub device_version: u16,
    pub date: String,
    pub time: String,
    pub driver: String,
    pub vehicle_id: String,
    pub venue: String,
    pub short_comment: String,
    pub event_name: String,
    pub session: String,
    pub event_comment: String,
}

impl WriterHeader {
    /// Header marked as synthetic.
    pub fn synthetic(vehicle: &str, venue: &str) -> Self {
        WriterHeader {
            device_type: SYNTHETIC_DEVICE.into(),
            device_serial: 0,
            device_version: 1,
            date: "01/01/2000".into(),
            time: "00:00:00".into(),
            driver: String::new(),
            vehicle_id: vehicle.into(),
            venue: venue.into(),
            short_comment: format!("{SYNTHETIC_COMMENT} - not a recording"),
            event_name: "Synthetic".into(),
            session: "Synthetic".into(),
            event_comment: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WriterChannel {
    pub name: String,
    pub short_name: String,
    pub unit: String,
    pub rate_hz: u16,
    pub dtype_a: u16,
    pub dtype_size: u16,
    pub shift: i16,
    pub mul: i16,
    pub scale: i16,
    pub dec_places: i16,
    /// Little-endian sample bytes.
    pub data: Vec<u8>,
    /// Declared sample count; defaults to `data.len() / dtype_size`.
    pub declared_count: Option<u32>,
}

impl WriterChannel {
    /// Channel from typed raw values with identity-like conversion.
    pub fn from_raw(name: &str, unit: &str, rate_hz: u16, raw: &RawValues) -> Self {
        let (a, s) = match raw.scalar_type() {
            ScalarType::I16 => (3, 2),
            ScalarType::I32 => (3, 4),
            ScalarType::F16 => (7, 2),
            ScalarType::F32 => (7, 4),
            ScalarType::F64 => (8, 8),
        };
        let mut data = Vec::new();
        raw.encode_le(0, raw.len(), &mut data);
        WriterChannel {
            name: name.into(),
            short_name: String::new(),
            unit: unit.into(),
            rate_hz,
            dtype_a: a,
            dtype_size: s,
            shift: 0,
            mul: 1,
            scale: 1,
            dec_places: 0,
            data,
            declared_count: None,
        }
    }

    pub fn with_conversion(mut self, shift: i16, mul: i16, scale: i16, dec: i16) -> Self {
        self.shift = shift;
        self.mul = mul;
        self.scale = scale;
        self.dec_places = dec;
        self
    }
}

fn put_str(buf: &mut [u8], off: usize, len: usize, s: &str) {
    let b = s.as_bytes();
    let n = b.len().min(len.saturating_sub(1));
    buf[off..off + n].copy_from_slice(&b[..n]);
}

fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// Serialize an LD file. Panics only if the layout exceeds 4 GiB.
pub fn write_ld(h: &WriterHeader, chans: &[WriterChannel]) -> Vec<u8> {
    let event_ptr = HEADER_SIZE;
    let venue_ptr = event_ptr + EVENT_SIZE;
    let vehicle_ptr = venue_ptr + VENUE_SIZE;
    let meta_ptr = vehicle_ptr + VEHICLE_SIZE;
    let data_ptr = meta_ptr + chans.len() * CHANNEL_RECORD_SIZE;
    let data_len: usize = chans.iter().map(|c| c.data.len()).sum();
    let mut b = vec![0u8; data_ptr + data_len];
    let p32 = |v: usize| u32::try_from(v).expect("LD layout exceeds 4 GiB");

    put_u32(&mut b, 0, HEADER_MARKER);
    put_u32(
        &mut b,
        0x08,
        if chans.is_empty() { 0 } else { p32(meta_ptr) },
    );
    put_u32(&mut b, 0x0C, p32(data_ptr));
    put_u32(&mut b, 0x24, p32(event_ptr));
    put_u32(&mut b, 0x46, h.device_serial);
    put_str(&mut b, 0x4A, 8, &h.device_type);
    put_u16(&mut b, 0x52, h.device_version);
    put_u32(&mut b, 0x56, p32(chans.len()));
    put_str(&mut b, 0x5E, 16, &h.date);
    put_str(&mut b, 0x7E, 16, &h.time);
    put_str(&mut b, 0x9E, 64, &h.driver);
    put_str(&mut b, 0xDE, 64, &h.vehicle_id);
    put_str(&mut b, 0x15E, 64, &h.venue);
    put_str(&mut b, 0x624, 64, &h.short_comment);

    put_str(&mut b, event_ptr, 64, &h.event_name);
    put_str(&mut b, event_ptr + 64, 64, &h.session);
    put_str(&mut b, event_ptr + 128, 1024, &h.event_comment);
    put_u16(&mut b, event_ptr + 1152, venue_ptr as u16);
    put_str(&mut b, venue_ptr, 64, &h.venue);
    put_u16(&mut b, venue_ptr + 1098, vehicle_ptr as u16);
    put_str(&mut b, vehicle_ptr, 64, &h.vehicle_id);

    let mut dptr = data_ptr;
    for (i, c) in chans.iter().enumerate() {
        let o = meta_ptr + i * CHANNEL_RECORD_SIZE;
        let prev = if i == 0 { 0 } else { o - CHANNEL_RECORD_SIZE };
        let next = if i + 1 == chans.len() {
            0
        } else {
            o + CHANNEL_RECORD_SIZE
        };
        put_u32(&mut b, o, p32(prev));
        put_u32(&mut b, o + 4, p32(next));
        put_u32(&mut b, o + 8, p32(dptr));
        let n = c
            .declared_count
            .unwrap_or_else(|| p32(c.data.len() / usize::from(c.dtype_size.max(1))));
        put_u32(&mut b, o + 12, n);
        put_u16(&mut b, o + 16, i as u16);
        put_u16(&mut b, o + 18, c.dtype_a);
        put_u16(&mut b, o + 20, c.dtype_size);
        put_u16(&mut b, o + 22, c.rate_hz);
        put_u16(&mut b, o + 24, c.shift as u16);
        put_u16(&mut b, o + 26, c.mul as u16);
        put_u16(&mut b, o + 28, c.scale as u16);
        put_u16(&mut b, o + 30, c.dec_places as u16);
        put_str(&mut b, o + 32, 32, &c.name);
        put_str(&mut b, o + 64, 8, &c.short_name);
        put_str(&mut b, o + 72, 12, &c.unit);
        b[dptr..dptr + c.data.len()].copy_from_slice(&c.data);
        dptr += c.data.len();
    }
    b
}

/// LDX sidecar with beacon markers at the given times (microseconds, as
/// used by this synthetic writer; the real-world unit is unverified).
pub fn write_ldx(marker_times_us: &[i64], details: &[(&str, &str)]) -> Vec<u8> {
    let mut s = String::from(
        "<?xml version=\"1.0\"?>\n<LDXFile Locale=\"C\" DefaultLocale=\"C\" Version=\"1.6\">\n <Layers>\n  <Layer>\n   <MarkerBlock>\n    <MarkerGroup Name=\"Beacons\" Index=\"3\">\n",
    );
    for (i, t) in marker_times_us.iter().enumerate() {
        s.push_str(&format!(
            "     <Marker Version=\"100\" ClassName=\"BCN\" Name=\"Manual.{}\" Flags=\"77\" Time=\"{}.000\"/>\n",
            i + 1,
            t
        ));
    }
    s.push_str("    </MarkerGroup>\n   </MarkerBlock>\n  </Layer>\n  <Details>\n");
    for (k, v) in details {
        s.push_str(&format!("   <String Id=\"{k}\" Value=\"{v}\"/>\n"));
    }
    s.push_str("  </Details>\n </Layers>\n</LDXFile>\n");
    s.into_bytes()
}
