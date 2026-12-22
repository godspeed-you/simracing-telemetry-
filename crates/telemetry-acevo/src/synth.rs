//! SYNTHETIC producer of the three regions (tests and development only).
//!
//! This is a stand-in for the game, not a model of it. It writes plausible
//! values at **literal** offsets, independently of the ledger table in
//! [`crate::abi`], so decoder tests are not circular: if the ledger moves a
//! field, these fixtures and their tests have to be changed deliberately.
//! Nothing here is derived from a real recording. The car model starts
//! with `SYNTHETIC`, which marks every decoded session as synthetic.

/// Text that must never appear in any decoder, server or log output: the
/// fixture puts it into the fields the ledger marks as personal.
pub const PRIVATE_MARKER_NAME: &str = "PRIVATE-NAME-MARKER";
pub const PRIVATE_MARKER_SURNAME: &str = "PRIVATE-SURNAME-MARKER";

pub const PHYSICS_SIZE: usize = 4096;
pub const GRAPHICS_SIZE: usize = 8192;
pub const STATIC_SIZE: usize = 4096;

#[derive(Clone, Debug)]
pub struct SynthConfig {
    pub interface: String,
    pub build: String,
    pub car: String,
    pub track: String,
    pub layout: String,
    pub physics_hz: u32,
    pub graphics_hz: u32,
}

impl Default for SynthConfig {
    fn default() -> Self {
        SynthConfig {
            interface: "1.0".into(),
            build: "0.10.2".into(),
            car: "SYNTHETIC GT3".into(),
            track: "synthetic_ring".into(),
            layout: "full".into(),
            physics_hz: 333,
            graphics_hz: 60,
        }
    }
}

fn put_f32(b: &mut [u8], off: usize, v: f32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_i32(b: &mut [u8], off: usize, v: i32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_text(b: &mut [u8], off: usize, len: usize, s: &str) {
    b[off..off + len].fill(0);
    let n = s.len().min(len - 1);
    b[off..off + n].copy_from_slice(&s.as_bytes()[..n]);
}

/// Values of one physics step (what the fixture wrote), for assertions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Truth {
    pub speed_kmh: f32,
    pub rpm: i32,
    /// Stored gear index (0 reverse, 1 neutral, 2.. forward).
    pub gear_index: i32,
    pub throttle: f32,
    pub brake: f32,
    pub steer: f32,
    pub g_lat: f32,
    pub g_lon: f32,
    pub brake_bias: f32,
    pub x: f32,
    pub z: f32,
}

/// Deterministic synthetic producer.
#[derive(Clone, Debug)]
pub struct SynthGame {
    cfg: SynthConfig,
    physics: Vec<u8>,
    graphics: Vec<u8>,
    statics: Vec<u8>,
    /// Producer time, ns.
    now_ns: u64,
    next_physics_ns: u64,
    next_graphics_ns: u64,
    physics_counter: i32,
    graphics_counter: i32,
    /// Simulated driving time, s (stops while paused).
    drive_s: f64,
    paused: bool,
    /// Angle on the ring, rad.
    angle: f64,
    truth: Truth,
    lap_ms: i32,
}

const RING_RADIUS_M: f64 = 400.0;

impl SynthGame {
    pub fn new(cfg: SynthConfig) -> SynthGame {
        let mut g = SynthGame {
            cfg,
            physics: vec![0; PHYSICS_SIZE],
            graphics: vec![0; GRAPHICS_SIZE],
            statics: vec![0; STATIC_SIZE],
            now_ns: 0,
            next_physics_ns: 0,
            next_graphics_ns: 0,
            physics_counter: 0,
            graphics_counter: 0,
            drive_s: 0.0,
            paused: false,
            angle: 0.0,
            truth: Truth::default(),
            lap_ms: 0,
        };
        g.write_static();
        g
    }

    pub fn physics(&self) -> &[u8] {
        &self.physics
    }

    pub fn graphics(&self) -> &[u8] {
        &self.graphics
    }

    pub fn statics(&self) -> &[u8] {
        &self.statics
    }

    pub fn truth(&self) -> Truth {
        self.truth
    }

    pub fn physics_counter(&self) -> i32 {
        self.physics_counter
    }

    /// Pause: the producer stops writing physics; graphics keeps its rate.
    pub fn set_paused(&mut self, p: bool) {
        self.paused = p;
    }

    /// Start the counters from an arbitrary value (wrap tests).
    pub fn set_physics_counter(&mut self, c: i32) {
        self.physics_counter = c;
        put_i32(&mut self.physics, 0, c);
    }

    /// Respawn: counters restart, the car is teleported.
    pub fn reset(&mut self) {
        self.physics_counter = 0;
        self.angle += std::f64::consts::PI * 0.8;
        self.lap_ms = 0;
        self.step_physics();
    }

    /// One transient physics page with everything behind the counter zero.
    pub fn zero_fill_physics(&mut self) {
        self.physics_counter = self.physics_counter.wrapping_add(1);
        self.physics[4..].fill(0);
        put_i32(&mut self.physics, 0, self.physics_counter);
    }

    /// Switch car and track (a new session of the game).
    pub fn load_session(&mut self, car: &str, track: &str, layout: &str) {
        self.cfg.car = car.into();
        self.cfg.track = track.into();
        self.cfg.layout = layout.into();
        self.write_static();
        self.physics_counter = 0;
        self.graphics_counter = 0;
        self.step_physics();
        self.step_graphics();
    }

    /// Write another interface/build identity into the static region.
    pub fn set_versions(&mut self, interface: &str, build: &str) {
        self.cfg.interface = interface.into();
        self.cfg.build = build.into();
        self.write_static();
    }

    /// Run the producer up to `t_ns` (its own clock).
    pub fn advance_to(&mut self, t_ns: u64) {
        let pp = 1_000_000_000 / u64::from(self.cfg.physics_hz.max(1));
        let gp = 1_000_000_000 / u64::from(self.cfg.graphics_hz.max(1));
        while self.next_physics_ns <= t_ns || self.next_graphics_ns <= t_ns {
            if self.next_physics_ns <= self.next_graphics_ns {
                self.now_ns = self.next_physics_ns;
                if !self.paused {
                    self.drive_s += pp as f64 / 1e9;
                    self.step_physics();
                }
                self.next_physics_ns += pp;
            } else {
                self.now_ns = self.next_graphics_ns;
                self.step_graphics();
                self.next_graphics_ns += gp;
            }
        }
        self.now_ns = t_ns;
    }

    fn write_static(&mut self) {
        let s = &mut self.statics;
        s.fill(0);
        put_text(s, 0, 15, &self.cfg.interface);
        put_text(s, 15, 15, &self.cfg.build);
        put_i32(s, 32, 0);
        put_text(s, 36, 33, "Practice");
        put_text(s, 136, 33, &self.cfg.track);
        put_text(s, 169, 33, &self.cfg.layout);
        put_f32(s, 204, (2.0 * std::f64::consts::PI * RING_RADIUS_M) as f32);
    }

    fn step_physics(&mut self) {
        let t = self.drive_s;
        // 20 s speed cycle between about 60 and 240 km/h.
        let w = 2.0 * std::f64::consts::PI / 20.0;
        let speed_kmh = 150.0 + 90.0 * (w * t).sin();
        let accel = 90.0 / 3.6 * w * (w * t).cos(); // m/s^2
        let v = speed_kmh / 3.6;
        let dt = 1.0 / f64::from(self.cfg.physics_hz.max(1));
        self.angle += v * dt / RING_RADIUS_M;
        let gear = (2 + (speed_kmh / 45.0) as i32).min(7);
        let rpm = 3000.0 + (speed_kmh % 45.0) / 45.0 * 4500.0;
        let throttle = (accel / 4.0).clamp(0.0, 1.0);
        let brake = (-accel / 6.0).clamp(0.0, 1.0);
        let g_lat = v * v / RING_RADIUS_M / 9.80665;
        let steer = 0.08 + 0.02 * (0.7 * t).sin();
        let (x, z) = (
            RING_RADIUS_M * self.angle.cos(),
            RING_RADIUS_M * self.angle.sin(),
        );
        self.physics_counter = self.physics_counter.wrapping_add(1);
        self.truth = Truth {
            speed_kmh: speed_kmh as f32,
            rpm: rpm as i32,
            gear_index: gear,
            throttle: throttle as f32,
            brake: brake as f32,
            steer: steer as f32,
            g_lat: g_lat as f32,
            g_lon: (accel / 9.80665) as f32,
            brake_bias: 0.57,
            x: x as f32,
            z: z as f32,
        };
        let tr = self.truth;
        let p = &mut self.physics;
        put_i32(p, 0, self.physics_counter);
        put_f32(p, 4, tr.throttle);
        put_f32(p, 8, tr.brake);
        put_f32(p, 12, 55.0 - (t / 60.0) as f32);
        put_i32(p, 16, tr.gear_index);
        put_i32(p, 20, tr.rpm);
        put_f32(p, 24, tr.steer);
        put_f32(p, 28, tr.speed_kmh);
        put_f32(p, 32, (-v * self.angle.sin()) as f32);
        put_f32(p, 36, 0.0);
        put_f32(p, 40, (v * self.angle.cos()) as f32);
        put_f32(p, 44, tr.g_lat);
        put_f32(p, 48, 0.02 * (9.0 * t).sin() as f32);
        put_f32(p, 52, tr.g_lon);
        for k in 0..4 {
            let kf = k as f32;
            put_f32(p, 72 + 4 * k, 3500.0 + 150.0 * kf);
            put_f32(p, 88 + 4 * k, 26.5 + 0.1 * kf + (t / 600.0) as f32);
            put_f32(p, 152 + 4 * k, 80.0 + kf);
            put_f32(
                p,
                184 + 4 * k,
                0.030 + 0.002 * kf + 0.004 * (3.0 * t).sin() as f32,
            );
            // contact points around the car position
            let (dx, dz) = ([1.3, 1.3, -1.3, -1.3][k], [-0.8, 0.8, -0.8, 0.8][k]);
            put_f32(p, 420 + 12 * k, tr.x + dx);
            put_f32(p, 424 + 12 * k, 0.0);
            put_f32(p, 428 + 12 * k, tr.z + dz);
            put_f32(p, 640 + 4 * k, 0.01 * kf);
            put_f32(p, 656 + 4 * k, 0.002 * kf);
        }
        // intervention pulses: TC in the first 0.3 s of every 5 s, ABS at 2.0..2.2 s
        put_f32(p, 204, if t % 5.0 < 0.3 { 1.0 } else { 0.0 });
        put_f32(
            p,
            252,
            if (2.0..2.2).contains(&(t % 5.0)) {
                1.0
            } else {
                0.0
            },
        );
        put_f32(p, 208, self.angle as f32);
        put_f32(p, 564, tr.brake_bias);
    }

    fn step_graphics(&mut self) {
        self.graphics_counter = self.graphics_counter.wrapping_add(1);
        if !self.paused {
            self.lap_ms += (1000 / self.cfg.graphics_hz.max(1)) as i32;
        }
        let tr = self.truth;
        let g = &mut self.graphics;
        put_i32(g, 0, self.graphics_counter);
        put_i32(g, 4, if self.paused { 3 } else { 2 });
        g[8..40].fill(0xA5); // identifiers: personal by the ledger
        put_i32(g, 188, self.lap_ms);
        put_f32(g, 1880, tr.brake_bias); // electronics block: front brake bias
        put_text(g, 3020, 33, PRIVATE_MARKER_NAME);
        put_text(g, 3053, 33, PRIVATE_MARKER_SURNAME);
        put_text(g, 3086, 33, &self.cfg.car);
        g[3121] = 1;
        put_f32(g, 3124, tr.x);
        put_f32(g, 3128, 0.0);
        put_f32(g, 3132, tr.z);
        g[3852] = 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn producer_is_deterministic_and_rates_hold() {
        let mut a = SynthGame::new(SynthConfig::default());
        let mut b = SynthGame::new(SynthConfig::default());
        a.advance_to(1_000_000_000);
        for t in (0..=1_000_000_000u64).step_by(7_000_000) {
            b.advance_to(t);
        }
        b.advance_to(1_000_000_000);
        assert_eq!(a.physics(), b.physics());
        assert_eq!(a.graphics(), b.graphics());
        // 333 Hz: period 3_003_003 ns, steps at 0, p, 2p, ... <= 1 s
        // period 3_003_003 ns: steps at 0, p, ..., 333 p (= 999_999_999 ns)
        assert_eq!(a.physics_counter(), 334);
        let gc = i32::from_le_bytes(a.graphics()[..4].try_into().unwrap());
        assert_eq!(gc, 61);
        assert!(a.truth().speed_kmh > 59.0 && a.truth().speed_kmh < 241.0);
    }
}
