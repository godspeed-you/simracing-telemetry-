//! Deterministic SYNTHETIC multi-lap LD/LDX sessions for tests, CI smoke
//! runs and public screenshots (`simtel synth-ld --profile laps`).
//!
//! Laps come from the research synthetic model (`telemetry_analysis::synth`)
//! on a closed synthetic track; consecutive laps are stitched at the line
//! (all laps cross it at the same speed) and re-sampled onto uniform
//! channel grids, as the LD format requires. The file is marked synthetic
//! by the writer (device `SYNTH`). Channel names and units mirror the
//! MoTeC export; `G_LAT`/`G_LON` are labelled `m/s2` but carry values in g,
//! like the observed export (inferred, `docs/research/TELEMETRY-SEMANTICS.md`).
//! `LAP_BEACON` is all zero, like the real exports.

use telemetry_analysis::synth::{
    Lap, Line, Perturbation, Sensor, Sim, Track, make_track, simulate,
};
use telemetry_core::sample::RawValues;
use telemetry_motec::writer::{WriterChannel, WriterHeader, write_ld, write_ldx};

/// What a synthetic session contains (for tests and evidence).
#[derive(Clone, Debug, PartialEq)]
pub struct SynthSession {
    pub ld: Vec<u8>,
    pub ldx: Vec<u8>,
    /// LDX marker times (ns): one per lap start plus the final lap end.
    pub markers_ns: Vec<i64>,
    /// Lap times (s) of the stitched laps.
    pub lap_times: Vec<f64>,
    /// Index of the lap that contains a respawn (fuel jump), if any.
    pub reset_lap: Option<usize>,
    pub track_length_m: f64,
}

/// Lap settings of the default `laps` profile: a clean lap, a lap with the
/// research perturbations and a different line, a slower lap, and a lap
/// with a respawn in the middle.
pub fn default_laps() -> Vec<Sim> {
    let base = Sim {
        line: Line {
            amplitude: 2.0,
            seed: 3,
        },
        sensor: Sensor::noisy(5),
        ..Sim::default()
    };
    vec![
        base.clone(),
        Sim {
            pert: Perturbation::research(),
            line: Line {
                amplitude: 3.0,
                seed: 4,
            },
            sensor: Sensor::noisy(6),
            ..Sim::default()
        },
        Sim {
            pert: Perturbation {
                corner_speed_scale: vec![(2, 0.9), (6, 0.88), (10, 0.92)],
                ..Perturbation::default()
            },
            sensor: Sensor::noisy(7),
            ..base.clone()
        },
        Sim {
            sensor: Sensor::noisy(8),
            ..base
        },
    ]
}

fn track() -> Track {
    make_track(true, 2, 12, 300.0)
}

/// Sample lap `k`'s channel at global time `t` (s) of the stitched session.
fn at(laps: &[Lap], offs: &[f64], name: &str, t: f64) -> f64 {
    let k = offs.iter().rposition(|&o| o <= t).unwrap_or(0);
    let l = &laps[k];
    let local = t - offs[k] + l.t_line0_ns as f64 * 1e-9;
    let s = l.ch(name);
    let tn = (local * 1e9).round() as i64;
    if let Some(v) = s.at(tn, 1_000_000_000) {
        return v;
    }
    // outside the lap's samples: hold the nearest one
    let i = s.t_ns.partition_point(|&x| x < tn).min(s.len() - 1);
    s.v[i]
}

/// Build the session. `reset_lap`: lap index with a respawn (fuel jump of
/// +5 L at mid-lap).
pub fn generate(sims: &[Sim], reset_lap: Option<usize>) -> SynthSession {
    let tr = track();
    let laps: Vec<Lap> = sims.iter().map(|s| simulate(&tr, s)).collect();
    let mut offs = Vec::with_capacity(laps.len());
    let mut t = laps[0].t_line0_ns as f64 * 1e-9;
    for l in &laps {
        offs.push(t);
        t += l.lap_time;
    }
    let end_line = t;
    let last = laps.last().expect("at least one lap");
    let duration = end_line
        + (last.ch("SPEED").t_ns.last().copied().unwrap_or(0) - last.t_line1_ns) as f64 * 1e-9;
    let f32s = |v: Vec<f64>| RawValues::F32(v.into_iter().map(|x| x as f32).collect());
    let grid = |hz: f64, f: &dyn Fn(f64) -> f64| -> Vec<f64> {
        let n = (duration * hz).floor() as usize;
        (0..n).map(|j| f(j as f64 / hz)).collect()
    };
    let mut ch = Vec::new();
    for (name, unit, hz) in [
        ("SPEED", "m/s", 60u16),
        ("ROTY", "rad/s", 20),
        ("G_LAT", "m/s2", 20),
        ("G_LON", "m/s2", 20),
        ("THROTTLE", "%", 60),
        ("BRAKE", "%", 60),
        ("STEERANGLE", "deg", 60),
    ] {
        let v = grid(f64::from(hz), &|t| at(&laps, &offs, name, t));
        ch.push(WriterChannel::from_raw(name, unit, hz, &f32s(v)));
    }
    let speed = |t: f64| at(&laps, &offs, "SPEED", t);
    let gear = |v: f64| (1.0 + ((v - 12.0) / 12.0).floor()).clamp(1.0, 6.0);
    ch.push(WriterChannel::from_raw(
        "GEAR",
        "no",
        20,
        &f32s(grid(20.0, &|t| gear(speed(t)))),
    ));
    ch.push(WriterChannel::from_raw(
        "RPMS",
        "1/min",
        60,
        &f32s(grid(60.0, &|t| {
            let v = speed(t);
            let g = gear(v);
            (2500.0 + 6000.0 * ((v - 12.0 * (g - 1.0)) / 18.0)).clamp(1200.0, 8200.0)
        })),
    ));
    // fuel: 0.7 L/km from a 60 L start (time-based approximation of the
    // distance), +5 L at a respawn
    let reset_t = reset_lap.map(|k| offs[k] + 0.5 * laps[k].lap_time);
    let fuel = grid(20.0, &|t| {
        let burn = 60.0 - 0.7e-3 * 45.0 * t;
        burn + if reset_t.is_some_and(|r| t >= r) {
            5.0
        } else {
            0.0
        }
    });
    ch.push(WriterChannel::from_raw("FUEL", "L", 20, &f32s(fuel)));
    ch.push(WriterChannel::from_raw(
        "LAP_BEACON",
        "",
        20,
        &f32s(grid(20.0, &|_| 0.0)),
    ));
    let hdr = WriterHeader::synthetic("Synthetic GT", "Synthetic Circuit");
    let ld = write_ld(&hdr, &ch);
    let mut markers_ns: Vec<i64> = offs.iter().map(|o| (o * 1e9).round() as i64).collect();
    markers_ns.push((end_line * 1e9).round() as i64);
    // the writer stores whole microseconds
    let us: Vec<i64> = markers_ns.iter().map(|n| n / 1000).collect();
    let markers_ns = us.iter().map(|u| u * 1000).collect();
    let n = format!("{}", laps.len());
    let ldx = write_ldx(&us, &[("Total Laps", n.as_str())]);
    SynthSession {
        ld,
        ldx,
        markers_ns,
        lap_times: laps.iter().map(|l| l.lap_time).collect(),
        reset_lap,
        track_length_m: tr.length(),
    }
}

/// The default `laps` profile (four laps, respawn in the last one).
pub fn default_session() -> SynthSession {
    generate(&default_laps(), Some(3))
}

/// A second, different session on the same circuit (other lines and noise
/// seeds, four clean laps): `simtel synth-ld --profile laps-alt`.
pub fn alt_session() -> SynthSession {
    let sims: Vec<Sim> = (0..4u64)
        .map(|k| Sim {
            line: Line {
                amplitude: 1.5 + 0.5 * k as f64,
                seed: 20 + k,
            },
            sensor: Sensor::noisy(30 + k),
            pert: if k == 2 {
                Perturbation::research()
            } else {
                Perturbation::default()
            },
            ..Sim::default()
        })
        .collect();
    generate(&sims, None)
}
