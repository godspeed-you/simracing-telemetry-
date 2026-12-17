//! Shared helpers for the synthetic gate tests (R01, R02, R06).
#![allow(dead_code)]

use std::sync::Arc;
use telemetry_analysis::Quality;
use telemetry_analysis::align::{CmpPoint, Comparator, Emit, Params, Streams, drive, fold};
use telemetry_analysis::reference::{MAX_REFERENCE_BYTES, ReferenceLap, RunInputs};
use telemetry_analysis::roles::Role;
use telemetry_analysis::series::Series;
use telemetry_analysis::synth::{Lap, Line, Perturbation, Sensor, Sim, Track, simulate};

pub fn trace_roles(l: &Lap) -> Vec<(Role, &Series)> {
    vec![
        (Role::Brake, l.ch("BRAKE")),
        (Role::Throttle, l.ch("THROTTLE")),
        (Role::Steer, l.ch("STEERANGLE")),
        (Role::GLat, l.ch("G_LAT")),
        (Role::GLon, l.ch("G_LON")),
    ]
}

pub fn build_ref(l: &Lap, p: &Params) -> Arc<ReferenceLap> {
    let tr = trace_roles(l);
    let inp = RunInputs {
        speed: Some(l.ch("SPEED")),
        yaw: Some(l.ch("ROTY")),
        gear: None,
        fuel: None,
        traces: &tr,
    };
    Arc::new(
        ReferenceLap::build(
            &inp,
            l.t_line0_ns,
            l.t_line1_ns,
            true,
            p,
            MAX_REFERENCE_BYTES,
        )
        .expect("reference"),
    )
}

/// Run the comparator over a current lap. `t1` is the end boundary (if
/// `end_valid`), events are all emitted events.
pub fn run(
    cur: &Lap,
    reference: Arc<ReferenceLap>,
    p: &Params,
    t1: Option<i64>,
    end_valid: bool,
) -> (Vec<CmpPoint>, Vec<Emit>) {
    let mut b = vec![cur.t_line0_ns];
    let t_end = t1.unwrap_or(cur.t_line1_ns);
    if end_valid {
        b.push(t_end);
    }
    let mut c = Comparator::new(p.clone(), vec![reference], b, None);
    let mut ev = Vec::new();
    let last = if end_valid { i64::MAX } else { t_end };
    drive(
        &mut c,
        Streams {
            speed: cur.ch("SPEED"),
            yaw: Some(cur.ch("ROTY")),
            gear: None,
            fuel: None,
        },
        0,
        last,
        &mut ev,
    );
    c.finish(false, &mut ev);
    let f = fold(&ev, 1).remove(0);
    (f, ev)
}

pub struct Score {
    pub rms: f64,
    pub max: f64,
    pub n: usize,
    pub coverage: f64,
}

/// Position error of the matched reference point against truth, for
/// points of the given qualities inside the current run [t0, t1].
pub fn score(
    ref_lap: &Lap,
    r: &ReferenceLap,
    cur: &Lap,
    pts: &[CmpPoint],
    qs: &[Quality],
    t0: i64,
    t1: i64,
) -> Score {
    let mut se = 0.0;
    let mut mx: f64 = 0.0;
    let mut n = 0usize;
    let mut total = 0usize;
    for p in pts.iter().filter(|p| p.t_ns > t0 && p.t_ns <= t1) {
        total += 1;
        if !qs.contains(&p.quality) {
            continue;
        }
        let Some(u) = p.u_m else { continue };
        let Ok(tau) = r.time_at(u) else { continue };
        let sr = ref_lap.s_at(tau + ref_lap.t_line0_ns as f64 * 1e-9);
        let sc = cur.s_at(p.t_ns as f64 * 1e-9);
        if let (Some(a), Some(b)) = (sr, sc) {
            let e = a - b;
            se += e * e;
            mx = mx.max(e.abs());
            n += 1;
        }
    }
    Score {
        rms: (se / n.max(1) as f64).sqrt(),
        max: mx,
        n,
        coverage: n as f64 / total.max(1) as f64,
    }
}

pub fn sim(pert: Perturbation, line: Line, sensor: Sensor, t_pre: f64, phase: f64) -> Sim {
    Sim {
        pert,
        line,
        sensor,
        t_pre,
        phase,
        ..Sim::default()
    }
}

pub fn lap(track: &Track, s: &Sim) -> Lap {
    simulate(track, s)
}

/// S07 combined realistic (reference, current) simulation settings.
pub fn s07() -> (Sim, Sim) {
    (
        Sim {
            line: Line {
                amplitude: 3.0,
                seed: 11,
            },
            sensor: Sensor::noisy(1),
            ..Sim::default()
        },
        Sim {
            pert: Perturbation::research(),
            line: Line {
                amplitude: 3.0,
                seed: 12,
            },
            t_pre: 6.1,
            phase: 0.3,
            sensor: Sensor {
                speed_scale: 0.003,
                slip_gain: 0.01,
                ..Sensor::noisy(2)
            },
            ..Sim::default()
        },
    )
}

/// Insert a stop of `dur` seconds at recording time `t` (s): every sample
/// after `t` moves later, SPEED is 0 and pedals hold their value during
/// the stop. The truth arrays move with the samples.
pub fn with_stop(mut l: Lap, t: f64, dur: f64) -> Lap {
    let (tn, dn) = ((t * 1e9) as i64, (dur * 1e9) as i64);
    for (name, s) in &mut l.channels {
        let k = s.t_ns.partition_point(|&x| x <= tn);
        let step = if s.len() > 1 {
            s.t_ns[1] - s.t_ns[0]
        } else {
            1
        };
        let mut ins_t = Vec::new();
        let mut x = s.t_ns[k - 1] + step;
        while x < s.t_ns[k] + dn {
            ins_t.push(x);
            x += step;
        }
        let fill = match *name {
            "SPEED" | "ROTY" | "G_LAT" | "G_LON" => 0.0,
            _ => s.v[k - 1],
        };
        let mut t_ns: Vec<i64> = s.t_ns[..k].to_vec();
        let mut v: Vec<f64> = s.v[..k].to_vec();
        t_ns.extend(&ins_t);
        v.extend(std::iter::repeat_n(fill, ins_t.len()));
        t_ns.extend(s.t_ns[k..].iter().map(|&x| x + dn));
        v.extend(&s.v[k..]);
        *s = Series::new(t_ns, v);
    }
    let k = l.truth_t.partition_point(|&x| x <= t);
    let s_stop = l.truth_s[k - 1];
    let mut tt: Vec<f64> = l.truth_t[..k].to_vec();
    let mut ss: Vec<f64> = l.truth_s[..k].to_vec();
    tt.push(l.truth_t[k - 1] + dur);
    ss.push(s_stop);
    tt.extend(l.truth_t[k..].iter().map(|x| x + dur));
    ss.extend(&l.truth_s[k..]);
    l.truth_t = tt;
    l.truth_s = ss;
    if l.t_line1_ns > tn {
        l.t_line1_ns += dn;
    }
    l
}

/// Constant series sampled like SPEED with an override in `[a, b]` (s).
pub fn step_series(like: &Series, base: f64, a: f64, b: f64, val: f64) -> Series {
    let v = like
        .t_ns
        .iter()
        .map(|&t| {
            let ts = t as f64 * 1e-9;
            if ts >= a && ts <= b { val } else { base }
        })
        .collect();
    Series::new(like.t_ns.clone(), v)
}

/// True elapsed-time delta at current recording time `t` (s).
pub fn true_delta(ref_lap: &Lap, cur: &Lap, t: f64) -> Option<f64> {
    let s = cur.s_at(t)?;
    let tr = ref_lap.t_at(s)?;
    Some((t - cur.t_line0_ns as f64 * 1e-9) - (tr - ref_lap.t_line0_ns as f64 * 1e-9))
}
