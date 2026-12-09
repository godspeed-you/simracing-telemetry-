//! Deterministic synthetic LD/LDX fixtures.
//!
//! Generated only with integer arithmetic and IEEE basic operations (no
//! transcendental functions), so output bytes are identical on every
//! platform; tests pin their SHA-256. Channel names are prefixed `Synth`
//! and make no claim about the channel set of any real simulator export.

use crate::writer::{WriterChannel, WriterHeader, write_ld, write_ldx};
use telemetry_core::sample::RawValues;

/// Fixture parameters.
#[derive(Clone, Copy, Debug)]
pub struct SynthProfile {
    pub duration_s: u32,
    pub lap_s: u32,
    pub seed: u64,
}

impl SynthProfile {
    /// Small fixture for unit/integration tests (~75 KiB).
    pub const SMALL: SynthProfile = SynthProfile {
        duration_s: 12,
        lap_s: 5,
        seed: 1,
    };
    /// Benchmark fixture sized like the larger real BMW recordings
    /// (7.7-10 MB per docs/DATA-INPUTS.md); ~10 MB.
    pub const REPRESENTATIVE: SynthProfile = SynthProfile {
        duration_s: 1500,
        lap_s: 120,
        seed: 7,
    };
}

/// Deterministic xorshift64* PRNG.
#[derive(Clone, Debug)]
pub struct XorShift(u64);

impl XorShift {
    pub fn new(seed: u64) -> Self {
        XorShift(seed.max(1))
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    /// Uniform in [-1, 1).
    pub fn noise(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// Smooth periodic wave in [-1, 1] from integer phase (parabolic segments,
/// no transcendental functions). `i` sample index, `period` samples.
fn wave(i: u64, period: u64) -> f64 {
    let period = period.max(2);
    let p = (i % period) as f64 / period as f64; // [0,1)
    // Two parabolic half-waves approximating a sine.
    if p < 0.5 {
        let x = p * 4.0 - 1.0; // [-1,1)
        1.0 - x * x
    } else {
        let x = (p - 0.5) * 4.0 - 1.0;
        x * x - 1.0
    }
}

fn series<F: FnMut(u64) -> f64>(n: u64, mut f: F) -> Vec<f64> {
    (0..n).map(&mut f).collect()
}

/// `(ld bytes, ldx bytes)` for the given profile.
pub fn generate(p: SynthProfile) -> (Vec<u8>, Vec<u8>) {
    let mut rng = XorShift::new(p.seed);
    let d = u64::from(p.duration_s);
    let lap = u64::from(p.lap_s.max(1));
    let mut ch = Vec::new();

    let f32s = |v: Vec<f64>| RawValues::F32(v.into_iter().map(|x| x as f32).collect());

    // 100 Hz vehicle channels.
    let n100 = d * 100;
    let speed = series(n100, |i| {
        150.0 + 80.0 * wave(i, lap * 100 / 3) + rng.noise() * 0.5
    });
    ch.push(WriterChannel::from_raw(
        "Synth Speed",
        "km/h",
        100,
        &f32s(speed),
    ));
    let rpm: Vec<i32> = (0..n100)
        .map(|i| 5000 + (2500.0 * wave(i, 400)) as i32)
        .collect();
    ch.push(WriterChannel::from_raw(
        "Synth RPM",
        "rpm",
        100,
        &RawValues::I32(rpm),
    ));
    // Throttle %: raw 0..1000, scale 10 -> 0..100 %.
    let thr: Vec<i16> = (0..n100)
        .map(|i| (500.0 + 500.0 * wave(i, lap * 100 / 3)) as i16)
        .collect();
    ch.push(
        WriterChannel::from_raw("Synth Throttle", "%", 100, &RawValues::I16(thr))
            .with_conversion(0, 1, 10, 0),
    );
    // Brake % as binary16: 0.0 or 100.0 (0x5640) or 50.0 (0x5240).
    let brk: Vec<u16> = (0..n100)
        .map(|i| match (i / 50) % 6 {
            0 => 0x5640,
            1 => 0x5240,
            _ => 0x0000,
        })
        .collect();
    ch.push(WriterChannel::from_raw(
        "Synth Brake",
        "%",
        100,
        &RawValues::F16(brk),
    ));
    let steer = series(n100, |i| 90.0 * wave(i, 700));
    ch.push(WriterChannel::from_raw(
        "Synth Steer",
        "deg",
        100,
        &f32s(steer),
    ));
    let glat = series(n100, |i| 1.8 * wave(i, 700) + rng.noise() * 0.05);
    ch.push(WriterChannel::from_raw(
        "Synth G Lat",
        "G",
        100,
        &f32s(glat),
    ));
    let glon = series(n100, |i| 1.2 * wave(i + 50, lap * 100 / 3));
    ch.push(WriterChannel::from_raw(
        "Synth G Long",
        "G",
        100,
        &f32s(glon),
    ));

    // 20 Hz gear with empty unit (unit must stay unknown).
    let gear: Vec<i16> = (0..d * 20).map(|i| 1 + ((i / 40) % 6) as i16).collect();
    ch.push(WriterChannel::from_raw(
        "Synth Gear",
        "",
        20,
        &RawValues::I16(gear),
    ));

    // 10 Hz tyre channels.
    for (k, w) in ["FL", "FR", "RL", "RR"].iter().enumerate() {
        let t = series(d * 10, |i| 80.0 + 5.0 * wave(i + k as u64 * 7, 300));
        ch.push(WriterChannel::from_raw(
            &format!("Synth Tyre Temp {w}"),
            "C",
            10,
            &f32s(t),
        ));
    }
    for (k, w) in ["FL", "FR", "RL", "RR"].iter().enumerate() {
        let t = series(d * 10, |i| 27.5 + 0.5 * wave(i + k as u64 * 11, 500));
        ch.push(WriterChannel::from_raw(
            &format!("Synth Tyre Press {w}"),
            "psi",
            10,
            &f32s(t),
        ));
    }
    // 200 Hz suspension travel: raw in 0.1 mm (dec_places 1).
    for (k, w) in ["FL", "FR", "RL", "RR"].iter().enumerate() {
        let t: Vec<i16> = (0..d * 200)
            .map(|i| (300.0 + 150.0 * wave(i + k as u64 * 13, 90)) as i16)
            .collect();
        ch.push(
            WriterChannel::from_raw(&format!("Synth Susp {w}"), "mm", 200, &RawValues::I16(t))
                .with_conversion(0, 1, 1, 1),
        );
    }
    // 50 Hz lap distance (sawtooth, resets each lap).
    let dist = series(d * 50, |i| {
        ((i % (lap * 50)) as f64) * 4000.0 / (lap * 50) as f64
    });
    ch.push(WriterChannel::from_raw(
        "Synth Lap Distance",
        "m",
        50,
        &f32s(dist),
    ));
    // 333 Hz channel: non-integer sample period in ns.
    let fast = series(d * 333, |i| wave(i, 333));
    ch.push(WriterChannel::from_raw(
        "Synth Fast 333Hz",
        "m/s2",
        333,
        &f32s(fast),
    ));
    // Ambiguous conversion (shift != 0 and mul != 1), unknown unit.
    let amb: Vec<i16> = (0..d * 10).map(|i| (i % 100) as i16).collect();
    ch.push(
        WriterChannel::from_raw("Synth Ambiguous Conv", "units", 10, &RawValues::I16(amb))
            .with_conversion(5, 2, 1, 0),
    );
    // Ambiguous datatype family 0x00.
    let mut beacon = WriterChannel::from_raw(
        "Synth Beacon",
        "",
        1,
        &RawValues::I32((0..d).map(|i| i as i32).collect()),
    );
    beacon.dtype_a = 0;
    ch.push(beacon);
    // Unsupported datatype (8, 8).
    ch.push(WriterChannel::from_raw(
        "Synth Unsupported F64",
        "m",
        10,
        &RawValues::F64((0..d * 10).map(|i| i as f64).collect()),
    ));

    let ld = write_ld(
        &WriterHeader::synthetic("Synthetic Car", "Synthetic Venue"),
        &ch,
    );
    let markers: Vec<i64> = (1..)
        .map(|k| k * i64::from(p.lap_s.max(1)) * 1_000_000)
        .take_while(|t| *t < i64::from(p.duration_s) * 1_000_000)
        .collect();
    let laps = markers.len().to_string();
    let ldx = write_ldx(&markers, &[("Total Laps", &laps)]);
    (ld, ldx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_is_bounded_and_periodic() {
        for i in 0..1000 {
            let w = wave(i, 97);
            assert!((-1.0..=1.0).contains(&w));
            assert_eq!(w, wave(i + 97, 97));
        }
    }

    #[test]
    fn generation_is_deterministic() {
        assert_eq!(generate(SynthProfile::SMALL), generate(SynthProfile::SMALL));
    }
}
