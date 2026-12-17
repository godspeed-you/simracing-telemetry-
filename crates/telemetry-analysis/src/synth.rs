//! Deterministic synthetic laps with exact ground truth.
//!
//! A Rust port of the SPEC-003A research model (`research/simref/synth.py`)
//! used by tests, held-out scenarios and synthetic screenshots. It is a
//! test bench, not a vehicle simulation: flat tracks from straights,
//! clothoids and arcs, a quasi-steady speed profile, first-order pedals and
//! simple sensor errors. Random numbers come from a local xoshiro256**
//! generator, so tracks differ from the Python model for equal seeds; the
//! structure, parameters and scenario definitions are the same. Nothing
//! here is real data.

use crate::series::Series;

pub const G: f64 = 9.80665;
/// Centreline grid (m).
pub const DS: f64 = 0.5;
/// Truth time grid (Hz).
pub const FINE_HZ: f64 = 1000.0;

/// xoshiro256** seeded by splitmix64 (public-domain algorithms).
#[derive(Clone, Debug)]
pub struct Rng {
    s: [u64; 4],
    spare: Option<f64>,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        Rng {
            s: [next(), next(), next(), next()],
            spare: None,
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let r = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        r
    }

    /// Uniform in [0, 1).
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f64()
    }

    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 {
        if let Some(z) = self.spare.take() {
            return z;
        }
        let u1 = self.f64().max(1e-300);
        let u2 = self.f64();
        let r = (-2.0 * u1.ln()).sqrt();
        let th = 2.0 * std::f64::consts::PI * u2;
        self.spare = Some(r * th.sin());
        r * th.cos()
    }
}

/// Track segment: straight (length) or arc (angle rad, radius m) with
/// clothoid entry/exit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    S(f64),
    C(f64, f64),
}

#[derive(Clone, Debug)]
pub struct Track {
    pub name: String,
    pub closed: bool,
    pub s: Vec<f64>,
    pub kappa: Vec<f64>,
    /// (s_apex, sign) of the designed corners.
    pub corners: Vec<(f64, i32)>,
}

impl Track {
    pub fn length(&self) -> f64 {
        *self.s.last().unwrap_or(&0.0)
    }

    /// Track from explicit segments (open unless the caller closes it).
    pub fn from_segments(name: &str, segs: &[Seg]) -> Track {
        let (kappa, corners) = build(segs);
        let s = (0..kappa.len()).map(|i| i as f64 * DS).collect();
        Track {
            name: name.into(),
            closed: false,
            s,
            kappa,
            corners,
        }
    }
}

fn build(segs: &[Seg]) -> (Vec<f64>, Vec<(f64, i32)>) {
    let mut ks: Vec<f64> = Vec::new();
    let mut apex = Vec::new();
    for seg in segs {
        match *seg {
            Seg::S(a) => {
                let n = ((a / DS).round() as usize).max(1);
                ks.extend(std::iter::repeat_n(0.0, n));
            }
            Seg::C(ang, r) => {
                let k0 = ang.signum() / r;
                let arc = ang.abs() * r;
                let mut tl = (0.25 * arc).max(15.0);
                let mut lc = ang.abs() / k0.abs() - tl;
                if lc < DS {
                    tl = ang.abs() / k0.abs();
                    lc = 0.0;
                }
                let nr = ((tl / DS).round() as usize).max(2);
                let nc = (lc / DS).round() as usize;
                let ramp: Vec<f64> = (0..nr).map(|i| k0 * i as f64 / nr as f64).collect();
                let mut seg: Vec<f64> = ramp.clone();
                seg.extend(std::iter::repeat_n(k0, nc));
                let mut rev = ramp.clone();
                rev.reverse();
                rev.pop();
                seg.extend(rev);
                seg.push(0.0);
                let sum: f64 = seg.iter().sum::<f64>() * DS;
                let scale = ang / sum;
                seg.iter_mut().for_each(|x| *x *= scale);
                let pos = ks.len() as f64 * DS;
                apex.push((pos + seg.len() as f64 * DS / 2.0, ang.signum() as i32));
                ks.extend(seg);
            }
        }
    }
    (ks, apex)
}

/// Centreline of `track` on its `DS` grid: `(x, y, heading)` in metres and
/// radians (counter-clockwise from +x), starting at the origin heading +x.
pub fn centreline(track: &Track) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    integrate(&track.kappa)
}

fn integrate(kappa: &[f64]) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let n = kappa.len();
    let mut psi = vec![0.0; n];
    let mut x = vec![0.0; n];
    let mut y = vec![0.0; n];
    for i in 1..n {
        psi[i] = psi[i - 1] + kappa[i - 1] * DS;
        x[i] = x[i - 1] + psi[i - 1].cos() * DS;
        y[i] = y[i - 1] + psi[i - 1].sin() * DS;
    }
    (x, y, psi)
}

/// Closed clockwise track (heading change −2π, closed exactly) or an open
/// point-to-point track.
pub fn make_track(closed: bool, seed: u64, n_corners: usize, straight_mean: f64) -> Track {
    let mut rng = Rng::new(seed);
    for _ in 0..500 {
        let mut angles: Vec<f64> = (0..n_corners)
            .map(|_| {
                let sign = if rng.f64() < 0.75 { -1.0 } else { 1.0 };
                rng.uniform(25f64.to_radians(), 120f64.to_radians()) * sign
            })
            .collect();
        let radii: Vec<f64> = (0..n_corners).map(|_| rng.uniform(25.0, 220.0)).collect();
        let mut straights: Vec<f64> = (0..n_corners)
            .map(|_| rng.uniform(0.4, 1.6) * straight_mean)
            .collect();
        if closed {
            let sum: f64 = angles.iter().sum();
            if sum >= 0.0 {
                continue;
            }
            let k = -2.0 * std::f64::consts::PI / sum;
            angles.iter_mut().for_each(|a| *a *= k);
            if angles.iter().any(|a| a.abs() > 170f64.to_radians()) {
                continue;
            }
        }
        let segs = |st: &[f64]| -> Vec<Seg> {
            (0..n_corners)
                .flat_map(|i| [Seg::S(st[i]), Seg::C(angles[i], radii[i])])
                .collect()
        };
        if !closed {
            let mut sg = segs(&straights);
            sg.push(Seg::S(straight_mean));
            let mut t = Track::from_segments(&format!("p2p-{seed}"), &sg);
            t.closed = false;
            return t;
        }
        let (kappa, _) = build(&segs(&straights));
        let (x, y, psi) = integrate(&kappa);
        let n = kappa.len();
        let err = [
            x[n - 1] + psi[n - 1].cos() * DS,
            y[n - 1] + psi[n - 1].sin() * DS,
        ];
        // start index of every straight
        let mut starts = Vec::new();
        let mut p = 0usize;
        for i in 0..n_corners {
            starts.push(p);
            p += build(&[Seg::S(straights[i])]).0.len();
            p += build(&[Seg::C(angles[i], radii[i])]).0.len();
        }
        let mut best: Option<(f64, usize, usize, f64, f64)> = None;
        for i in 0..n_corners {
            for j in i + 1..n_corners {
                let (hi, hj) = (psi[starts[i]], psi[starts[j]]);
                let (a, b, c, d) = (hi.cos(), hj.cos(), hi.sin(), hj.sin());
                let det = a * d - b * c;
                if det.abs() < 0.3 {
                    continue;
                }
                let u = (-err[0] * d + err[1] * b) / det;
                let v = (-err[1] * a + err[0] * c) / det;
                if straights[i] + u > 80.0 && straights[j] + v > 80.0 {
                    let cost = u.abs() + v.abs();
                    if best.is_none_or(|bst| cost < bst.0) {
                        best = Some((cost, i, j, u, v));
                    }
                }
            }
        }
        let Some((_, i, j, u, v)) = best else {
            continue;
        };
        straights[i] += u;
        straights[j] += v;
        let mut t = Track::from_segments(&format!("closed-{seed}"), &segs(&straights));
        t.closed = true;
        return t;
    }
    panic!("could not build a synthetic track");
}

#[derive(Clone, Copy, Debug)]
pub struct Vehicle {
    pub a_lat: f64,
    pub a_brk: f64,
    pub a_acc0: f64,
    pub v_top: f64,
}

impl Default for Vehicle {
    fn default() -> Self {
        Vehicle {
            a_lat: 15.0,
            a_brk: 15.0,
            a_acc0: 8.0,
            v_top: 78.0,
        }
    }
}

/// Per-corner driver changes (corner index, value).
#[derive(Clone, Debug, Default)]
pub struct Perturbation {
    pub brake_earlier_m: Vec<(usize, f64)>,
    pub brake_decel_scale: Vec<(usize, f64)>,
    pub corner_speed_scale: Vec<(usize, f64)>,
    pub throttle_later_m: Vec<(usize, f64)>,
}

fn get(v: &[(usize, f64)], k: usize) -> Option<f64> {
    v.iter().find(|(i, _)| *i == k).map(|(_, x)| *x)
}

impl Perturbation {
    /// The research perturbation set (S03/S07): corner 3 brake 25 m
    /// earlier, corner 5 brake later and 40 % harder, corner 7 10 % less
    /// grip, corner 9 throttle 30 m later.
    pub fn research() -> Perturbation {
        Perturbation {
            brake_earlier_m: vec![(3, 25.0)],
            brake_decel_scale: vec![(5, 1.4)],
            corner_speed_scale: vec![(7, 0.9)],
            throttle_later_m: vec![(9, 30.0)],
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Line {
    pub amplitude: f64,
    pub seed: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Sensor {
    pub speed_scale: f64,
    pub slip_gain: f64,
    pub speed_noise: f64,
    pub yaw_noise: f64,
    pub yaw_bias: f64,
    pub pedal_noise: f64,
    pub seed: u64,
}

impl Sensor {
    /// Research `NOISY` set.
    pub fn noisy(seed: u64) -> Sensor {
        Sensor {
            speed_noise: 0.05,
            yaw_noise: 0.005,
            yaw_bias: 0.002,
            pedal_noise: 0.005,
            seed,
            ..Sensor::default()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rates {
    pub speed: f64,
    pub yaw: f64,
    pub pedals: f64,
    pub steer: f64,
    pub g: f64,
}

impl Default for Rates {
    fn default() -> Self {
        Rates {
            speed: 60.0,
            yaw: 20.0,
            pedals: 60.0,
            steer: 60.0,
            g: 20.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sim {
    pub vehicle: Vehicle,
    pub pert: Perturbation,
    pub line: Line,
    pub sensor: Sensor,
    pub rates: Rates,
    pub t_pre: f64,
    pub t_post: f64,
    pub v_line: f64,
    pub phase: f64,
    pub pedal_tau: f64,
}

impl Default for Sim {
    fn default() -> Self {
        Sim {
            vehicle: Vehicle::default(),
            pert: Perturbation::default(),
            line: Line::default(),
            sensor: Sensor::default(),
            rates: Rates::default(),
            t_pre: 2.0,
            t_post: 2.0,
            v_line: 40.0,
            phase: 0.0,
            pedal_tau: 0.05,
        }
    }
}

/// True events of one corner (centreline metres).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrueEvents {
    pub corner: usize,
    pub s_apex: f64,
    pub lo: f64,
    pub hi: f64,
    pub min_speed: Option<f64>,
    pub s_min_speed: Option<f64>,
    pub s_brake_on: Option<f64>,
    pub s_brake_off: Option<f64>,
    pub s_throttle_on: Option<f64>,
    pub s_full_throttle: Option<f64>,
}

/// A synthetic recording with truth.
#[derive(Clone, Debug)]
pub struct Lap {
    /// Channel name → native samples (t_ns relative to the recording start).
    pub channels: Vec<(&'static str, Series)>,
    pub t_line0_ns: i64,
    pub t_line1_ns: i64,
    /// Truth on the 1 kHz grid (recording-relative seconds).
    pub truth_t: Vec<f64>,
    pub truth_s: Vec<f64>,
    pub truth_v: Vec<f64>,
    pub events: Vec<TrueEvents>,
    pub lap_time: f64,
    pub path_length: f64,
}

impl Lap {
    pub fn ch(&self, name: &str) -> &Series {
        &self
            .channels
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("channel {name}"))
            .1
    }

    /// True centreline position at recording time `t` (s).
    pub fn s_at(&self, t: f64) -> Option<f64> {
        interp(&self.truth_t, &self.truth_s, t)
    }

    /// True recording time (s) at centreline position `s`.
    pub fn t_at(&self, s: f64) -> Option<f64> {
        interp(&self.truth_s, &self.truth_t, s)
    }

    /// Remove all samples of every channel in `(t0, t1)` (seconds).
    pub fn with_gap(mut self, t0: f64, t1: f64) -> Lap {
        let (a, b) = ((t0 * 1e9) as i64, (t1 * 1e9) as i64);
        for (_, s) in &mut self.channels {
            let keep: Vec<usize> = (0..s.len())
                .filter(|&i| s.t_ns[i] < a || s.t_ns[i] > b)
                .collect();
            *s = Series {
                t_ns: keep.iter().map(|&i| s.t_ns[i]).collect(),
                v: keep.iter().map(|&i| s.v[i]).collect(),
                ok: keep.iter().map(|&i| s.ok[i]).collect(),
            };
        }
        self
    }
}

/// numpy.interp for ascending `xs`, `None` outside the range.
pub fn interp(xs: &[f64], ys: &[f64], x: f64) -> Option<f64> {
    if xs.is_empty() || !x.is_finite() || x < xs[0] || x > xs[xs.len() - 1] {
        return None;
    }
    let i = xs.partition_point(|&v| v < x);
    if i < xs.len() && xs[i] == x {
        return Some(ys[i]);
    }
    let (x0, x1) = (xs[i - 1], xs[i]);
    Some(if x1 > x0 {
        ys[i - 1] + (x - x0) / (x1 - x0) * (ys[i] - ys[i - 1])
    } else {
        ys[i]
    })
}

fn interp_clamped(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[xs.len() - 1] {
        return ys[ys.len() - 1];
    }
    interp(xs, ys, x).unwrap_or(ys[0])
}

fn gradient(y: &[f64], h: f64) -> Vec<f64> {
    let n = y.len();
    (0..n)
        .map(|i| {
            if n < 2 {
                0.0
            } else if i == 0 {
                (y[1] - y[0]) / h
            } else if i == n - 1 {
                (y[n - 1] - y[n - 2]) / h
            } else {
                (y[i + 1] - y[i - 1]) / (2.0 * h)
            }
        })
        .collect()
}

pub fn line_offset(track: &Track, line: &Line) -> Vec<f64> {
    if line.amplitude == 0.0 {
        return vec![0.0; track.s.len()];
    }
    let mut rng = Rng::new(line.seed ^ 0x51ED);
    let wls = [180.0, 410.0, 950.0];
    let ph: Vec<f64> = wls
        .iter()
        .map(|_| rng.uniform(0.0, 2.0 * std::f64::consts::PI))
        .collect();
    let l = track.length();
    track
        .s
        .iter()
        .map(|&s| {
            let mut n: f64 = wls
                .iter()
                .zip(&ph)
                .map(|(wl, p)| (2.0 * std::f64::consts::PI * s / wl + p).sin())
                .sum();
            n *= line.amplitude / wls.len() as f64;
            let taper = if track.closed {
                (s.min(l - s) / 200.0).clamp(0.0, 1.0)
            } else {
                (s / 200.0).clamp(0.0, 1.0)
            };
            n * taper
        })
        .collect()
}

fn corner_windows(track: &Track, kp: &[f64]) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for &(s_apex, _) in &track.corners {
        let ia = (s_apex / DS).round() as usize;
        let mut a = ia.min(kp.len() - 1);
        while a > 0 && track.kappa[a - 1].abs() > 1e-9 {
            a -= 1;
        }
        let mut b = ia.min(kp.len() - 1);
        while b < kp.len() - 1 && track.kappa[b + 1].abs() > 1e-9 {
            b += 1;
        }
        let mut im = a;
        for i in a..=b {
            if kp[i].abs() > kp[im].abs() {
                im = i;
            }
        }
        out.push((a, im, b));
    }
    out
}

fn passes(
    cap: &[f64],
    a_brk: &[f64],
    dsig: &[f64],
    veh: &Vehicle,
    v_start: f64,
    v_end: Option<f64>,
) -> Vec<f64> {
    let n = cap.len();
    let mut v = vec![0.0; n];
    v[0] = v_start.min(cap[0]);
    for i in 1..n {
        let acc = veh.a_acc0 * (1.0 - (v[i - 1] / veh.v_top).powi(2)).max(0.0);
        v[i] = cap[i].min((v[i - 1] * v[i - 1] + 2.0 * acc * dsig[i - 1]).sqrt());
    }
    if let Some(e) = v_end {
        v[n - 1] = v[n - 1].min(e);
    }
    for i in (0..n - 1).rev() {
        v[i] = v[i].min((v[i + 1] * v[i + 1] + 2.0 * a_brk[i] * dsig[i]).sqrt());
    }
    v
}

struct Profile {
    v: Vec<f64>,
    j: Vec<f64>,
    kp: Vec<f64>,
    corners: Vec<(usize, usize, usize)>,
}

fn speed_profile(
    track: &Track,
    veh: &Vehicle,
    n: &[f64],
    pert: &Perturbation,
    v_start: f64,
    v_end: Option<f64>,
) -> Profile {
    let dn = gradient(n, DS);
    let len = track.s.len();
    let j: Vec<f64> = (0..len)
        .map(|i| ((1.0 - n[i] * track.kappa[i]).powi(2) + dn[i] * dn[i]).sqrt())
        .collect();
    let kp: Vec<f64> = (0..len)
        .map(|i| track.kappa[i] / (1.0 - n[i] * track.kappa[i]).max(0.2))
        .collect();
    let mut a_lat = vec![veh.a_lat; len];
    let cw = corner_windows(track, &kp);
    for (k, &(a, _, b)) in cw.iter().enumerate() {
        if let Some(sc) = get(&pert.corner_speed_scale, k) {
            a_lat[a..=b].iter_mut().for_each(|x| *x *= sc);
        }
    }
    let cap: Vec<f64> = (0..len)
        .map(|i| veh.v_top.min((a_lat[i] / kp[i].abs().max(1e-9)).sqrt()))
        .collect();
    let mut a_brk = vec![veh.a_brk; len];
    for (k, &(a, ia, _)) in cw.iter().enumerate() {
        if let Some(sc) = get(&pert.brake_decel_scale, k) {
            let lo = a.saturating_sub((400.0 / DS) as usize);
            a_brk[lo..=ia].iter_mut().for_each(|x| *x = veh.a_brk * sc);
        }
    }
    let dsig: Vec<f64> = j.iter().map(|x| x * DS).collect();
    let mut v = passes(&cap, &a_brk, &dsig, veh, v_start, v_end);
    if !pert.brake_earlier_m.is_empty() || !pert.throttle_later_m.is_empty() {
        let mut cap2 = cap.clone();
        for (k, &(_, ia, _)) in cw.iter().enumerate() {
            let vmin = v[ia];
            let near = |i: usize| v[i] <= vmin + 0.05;
            let mut i0 = ia;
            while i0 > 0 && near(i0 - 1) {
                i0 -= 1;
            }
            let mut i1 = ia;
            while i1 < len - 1 && near(i1 + 1) {
                i1 += 1;
            }
            let e = (get(&pert.brake_earlier_m, k).unwrap_or(0.0) / DS).round() as usize;
            let l = (get(&pert.throttle_later_m, k).unwrap_or(0.0) / DS).round() as usize;
            if e > 0 {
                for x in &mut cap2[i0.saturating_sub(e)..=i0] {
                    *x = x.min(vmin);
                }
            }
            if l > 0 {
                for x in &mut cap2[i1..(i1 + l + 1).min(len)] {
                    *x = x.min(vmin);
                }
            }
        }
        v = passes(&cap2, &a_brk, &dsig, veh, v_start, v_end);
    }
    Profile {
        v,
        j,
        kp,
        corners: cw,
    }
}

fn first_order(x: &[f64], dt: f64, tau: f64) -> Vec<f64> {
    if tau <= 0.0 {
        return x.to_vec();
    }
    let a = dt / (tau + dt);
    let mut y = Vec::with_capacity(x.len());
    let mut prev = x[0];
    y.push(prev);
    for &xi in &x[1..] {
        prev += a * (xi - prev);
        y.push(prev);
    }
    y
}

pub const BRAKE_ON: f64 = 0.05;
pub const BRAKE_OFF: f64 = 0.02;
pub const THROTTLE_ON: f64 = 0.30;
pub const THROTTLE_FULL: f64 = 0.98;

pub fn simulate(track: &Track, sim: &Sim) -> Lap {
    let n = line_offset(track, &sim.line);
    let prof = speed_profile(
        track,
        &sim.vehicle,
        &n,
        &sim.pert,
        sim.v_line,
        track.closed.then_some(sim.v_line),
    );
    let len = track.s.len();
    let v_s = &prof.v;
    let mut t_s = vec![0.0; len];
    let mut sigma_s = vec![0.0; len];
    for i in 1..len {
        let dt = prof.j[i - 1] * DS / (0.5 * (v_s[i - 1] + v_s[i])).max(0.1);
        t_s[i] = t_s[i - 1] + dt;
        sigma_s[i] = sigma_s[i - 1] + prof.j[i - 1] * DS;
    }
    let lap_time = t_s[len - 1];
    let l = track.length();
    let nf = ((lap_time + sim.t_post + sim.t_pre) * FINE_HZ).ceil() as usize;
    let dt = 1.0 / FINE_HZ;
    let mut t_fine = Vec::with_capacity(nf);
    let mut s_f = Vec::with_capacity(nf);
    let mut v_f = Vec::with_capacity(nf);
    let mut kp_f = Vec::with_capacity(nf);
    for i in 0..nf {
        let t = -sim.t_pre + i as f64 * dt;
        if t >= lap_time + sim.t_post {
            break;
        }
        t_fine.push(t);
        let (s, v, k) = if t < 0.0 {
            (t * v_s[0], interp_clamped(&t_s, v_s, t), 0.0)
        } else if t > lap_time {
            (
                l + (t - lap_time) * v_s[len - 1],
                interp_clamped(&t_s, v_s, t),
                0.0,
            )
        } else {
            let s = interp_clamped(&t_s, &track.s, t);
            (
                s,
                interp_clamped(&t_s, v_s, t),
                interp_clamped(&track.s, &prof.kp, s.clamp(0.0, l)),
            )
        };
        s_f.push(s);
        v_f.push(v);
        kp_f.push(k);
    }
    let a_long = gradient(&v_f, dt);
    let veh = &sim.vehicle;
    let mut brake_cmd = Vec::with_capacity(v_f.len());
    let mut thr_cmd = Vec::with_capacity(v_f.len());
    for i in 0..v_f.len() {
        let acc_cap = veh.a_acc0 * (1.0 - (v_f[i] / veh.v_top).powi(2)).max(0.0);
        let mut b = (-a_long[i] / veh.a_brk).clamp(0.0, 1.0);
        if b < 0.02 {
            b = 0.0;
        }
        let mut th = if a_long[i] > 0.05 {
            (a_long[i] / acc_cap.max(0.5)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if b == 0.0 && a_long[i] <= 0.05 {
            th = 0.25;
        }
        if b > 0.0 {
            th = 0.0;
        }
        brake_cmd.push(b);
        thr_cmd.push(th);
    }
    let brake = first_order(&brake_cmd, dt, sim.pedal_tau);
    let thr = first_order(&thr_cmd, dt, sim.pedal_tau);
    let t_rec: Vec<f64> = t_fine.iter().map(|t| t + sim.t_pre).collect();
    let t_end = *t_rec.last().expect("non-empty");
    let mut rng = Rng::new(sim.sensor.seed.wrapping_add(0xA5A5));
    let sample = |rate: f64, x: &dyn Fn(usize) -> f64| -> (Vec<f64>, Vec<f64>) {
        let mut ts = Vec::new();
        let mut xs = Vec::new();
        let mut k = 0usize;
        loop {
            let t = sim.phase / rate + k as f64 / rate;
            if t >= t_end {
                break;
            }
            // linear interpolation on the 1 kHz truth grid
            let f = t * FINE_HZ;
            let i = (f.floor() as usize).min(t_rec.len() - 2);
            let w = f - i as f64;
            xs.push(x(i) * (1.0 - w) + x(i + 1) * w);
            ts.push(t);
            k += 1;
        }
        (ts, xs)
    };
    let sen = sim.sensor;
    let to_series = |ts: Vec<f64>, xs: Vec<f64>| {
        Series::new(ts.iter().map(|t| (t * 1e9).round() as i64).collect(), xs)
    };
    let mut channels: Vec<(&'static str, Series)> = Vec::new();
    let (ts, mut xs) = sample(sim.rates.speed, &|i| {
        v_f[i] * (1.0 + sen.speed_scale) + sen.slip_gain * a_long[i]
    });
    for x in &mut xs {
        if sen.speed_noise > 0.0 {
            *x += rng.normal() * sen.speed_noise;
        }
        *x = x.max(0.0);
    }
    channels.push(("SPEED", to_series(ts, xs)));
    let (ts, mut xs) = sample(sim.rates.yaw, &|i| v_f[i] * kp_f[i] + sen.yaw_bias);
    if sen.yaw_noise > 0.0 {
        xs.iter_mut()
            .for_each(|x| *x += rng.normal() * sen.yaw_noise);
    }
    channels.push(("ROTY", to_series(ts, xs)));
    let (ts, xs) = sample(sim.rates.g, &|i| v_f[i] * v_f[i] * kp_f[i] / G);
    channels.push(("G_LAT", to_series(ts, xs)));
    let (ts, xs) = sample(sim.rates.g, &|i| a_long[i] / G);
    channels.push(("G_LON", to_series(ts, xs)));
    for (name, sig) in [("THROTTLE", &thr), ("BRAKE", &brake)] {
        let (ts, mut xs) = sample(sim.rates.pedals, &|i| sig[i]);
        for x in &mut xs {
            if sen.pedal_noise > 0.0 {
                *x = (*x + rng.normal() * sen.pedal_noise).clamp(0.0, 1.0);
            }
            *x *= 100.0;
        }
        channels.push((name, to_series(ts, xs)));
    }
    let (ts, xs) = sample(sim.rates.steer, &|i| {
        (2.7 * kp_f[i]).atan().to_degrees() * 13.0
    });
    channels.push(("STEERANGLE", to_series(ts, xs)));
    let segs = corner_segments(track, &prof.corners);
    let events = segs
        .iter()
        .enumerate()
        .map(|(k, &(lo, hi, s_apex))| true_events(&s_f, &v_f, &brake, &thr, lo, hi, s_apex, k))
        .collect();
    Lap {
        channels,
        t_line0_ns: (sim.t_pre * 1e9).round() as i64,
        t_line1_ns: ((sim.t_pre + lap_time) * 1e9).round() as i64,
        truth_t: t_rec,
        truth_s: s_f,
        truth_v: v_f,
        events,
        lap_time,
        path_length: sigma_s[len - 1],
    }
}

fn corner_segments(track: &Track, cw: &[(usize, usize, usize)]) -> Vec<(f64, f64, f64)> {
    let mut out = Vec::new();
    for (k, &(a, ia, b)) in cw.iter().enumerate() {
        let prev_end = if k > 0 { cw[k - 1].2 } else { 0 };
        let next_start = if k + 1 < cw.len() {
            cw[k + 1].0
        } else {
            track.s.len() - 1
        };
        let lo = if k > 0 {
            track.s[(prev_end + a) / 2]
        } else {
            0.0
        };
        let hi = if k + 1 < cw.len() {
            track.s[(b + next_start) / 2]
        } else {
            track.length()
        };
        out.push((lo, hi, track.s[ia]));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn true_events(
    s: &[f64],
    v: &[f64],
    brake: &[f64],
    thr: &[f64],
    lo: f64,
    hi: f64,
    s_apex: f64,
    k: usize,
) -> TrueEvents {
    let mut out = TrueEvents {
        corner: k,
        s_apex,
        lo,
        hi,
        ..TrueEvents::default()
    };
    let idx: Vec<usize> = (0..s.len()).filter(|&i| s[i] >= lo && s[i] < hi).collect();
    if idx.is_empty() {
        return out;
    }
    let mut i_min = idx[0];
    for &i in &idx {
        if v[i] < v[i_min] {
            i_min = i;
        }
    }
    out.min_speed = Some(v[i_min]);
    out.s_min_speed = Some(s[i_min]);
    let before: Vec<usize> = idx.iter().copied().filter(|&i| i <= i_min).collect();
    if let Some(&last_on) = before.iter().rev().find(|&&i| brake[i] >= BRAKE_ON) {
        let mut j = last_on;
        while j > before[0] && brake[j - 1] >= BRAKE_ON {
            j -= 1;
        }
        out.s_brake_on = Some(s[j]);
        if let Some(&r) = idx.iter().find(|&&i| i > j && brake[i] < BRAKE_OFF) {
            out.s_brake_off = Some(s[r]);
        }
    }
    let after: Vec<usize> = idx
        .iter()
        .copied()
        .filter(|&i| i >= i_min && i > 0)
        .collect();
    out.s_throttle_on = after
        .iter()
        .find(|&&i| thr[i] >= THROTTLE_ON && thr[i - 1] < THROTTLE_ON)
        .map(|&i| s[i]);
    out.s_full_throttle = after
        .iter()
        .find(|&&i| thr[i] >= THROTTLE_FULL && thr[i - 1] < THROTTLE_FULL)
        .map(|&i| s[i]);
    out
}

/// The two research tracks: ("closed-6.7km", seed 2, 12 corners, 300 m)
/// and ("closed-22.4km", seed 7, 40 corners, 330 m). With this generator
/// their lengths differ from the Python tracks; tests report actual
/// lengths.
pub fn research_tracks() -> [Track; 2] {
    [
        make_track(true, 2, 12, 300.0),
        make_track(true, 7, 40, 330.0),
    ]
}
