"""Deterministic synthetic laps with ground truth (Investigations C, D, E).

The model is deliberately simple and transparent. It is a test bench for
integration, alignment and metric algorithms, not a vehicle simulation:

* Track: centreline built from straights, clothoid transitions and arcs;
  closed tracks are closed exactly (two straight lengths are solved for).
* Driving line: lateral offset n(s) from the centreline. Path length element
  dsigma/ds = sqrt((1 - n kappa)^2 + n'^2), path curvature ~ kappa / (1 - n kappa).
* Speed: quasi-steady-state profile (lateral limit, braking and drag-limited
  acceleration) on the path, with per-corner driver perturbations expressed
  as speed caps and braking-decel overrides.
* Pedals: derived from the longitudinal acceleration of the profile, with a
  first-order lag; events are measured on the noise-free 1 kHz pedals.
* Sensors: speed scale error, slip-like bias proportional to longitudinal
  acceleration, white noise, native rates (20/60/100/200 Hz), gaps.

Everything is seeded; identical inputs give bit-identical outputs.
"""

from __future__ import annotations

from dataclasses import dataclass, field, replace

import numpy as np

G = 9.80665
DS = 0.5          # m, centreline grid
FINE_HZ = 1000.0  # truth time grid


@dataclass
class Track:
    name: str
    closed: bool
    s: np.ndarray       # centreline arc length grid (m)
    kappa: np.ndarray   # centreline curvature (1/m), + = left
    x: np.ndarray
    y: np.ndarray
    psi: np.ndarray
    corners: list       # (s_apex, sign) of designed corners

    @property
    def length(self) -> float:
        return float(self.s[-1])


def _build(segments: list[tuple[str, float, float]]) -> tuple[np.ndarray, list]:
    """segments: ("S", length, 0) straight, ("C", angle_rad, radius) arc with
    clothoid entry/exit of 0.25*arc length each (min 15 m)."""
    ks = []
    apex = []
    pos = 0.0
    for kind, a, b in segments:
        if kind == "S":
            n = max(1, int(round(a / DS)))
            ks.append(np.zeros(n))
            pos += n * DS
        else:
            ang, R = a, b
            k0 = np.sign(ang) / R
            arc = abs(ang) * R
            tl = max(15.0, 0.25 * arc)
            # clothoid ramps cover tl each; constant part chosen so that the
            # total heading change equals ang: k0*(Lc + tl) = ang
            lc = abs(ang) / abs(k0) - tl
            if lc < DS:
                tl = abs(ang) / abs(k0)  # pure clothoid pair
                lc = 0.0
            nr = max(2, int(round(tl / DS)))
            nc = int(round(lc / DS))
            ramp = np.linspace(0, k0, nr, endpoint=False)
            seg = np.concatenate([ramp, np.full(nc, k0), ramp[::-1][:-1], [0.0]])
            # exact heading correction by scaling
            seg *= ang / (np.sum(seg) * DS)
            ks.append(seg)
            apex.append((pos + len(seg) * DS / 2, int(np.sign(ang))))
            pos += len(seg) * DS
    return np.concatenate(ks), apex


def _integrate(kappa: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    psi = np.concatenate([[0.0], np.cumsum(kappa[:-1] * DS)])
    x = np.concatenate([[0.0], np.cumsum(np.cos(psi[:-1]) * DS)])
    y = np.concatenate([[0.0], np.cumsum(np.sin(psi[:-1]) * DS)])
    return x, y, psi


def make_track(kind: str = "closed", seed: int = 1, n_corners: int = 12,
               straight_mean: float = 300.0) -> Track:
    """kind: "closed" (clockwise, heading change -2 pi, closed exactly) or
    "p2p" (open, same construction without closure)."""
    rng = np.random.default_rng(seed)
    for _attempt in range(200):
        signs = rng.choice([-1, -1, -1, 1], size=n_corners)
        angles = rng.uniform(np.radians(25), np.radians(120), size=n_corners) * signs
        if kind == "closed":
            angles *= -2 * np.pi / np.sum(angles) if np.sum(angles) < 0 else 1.0
            if np.sum(angles) > 0 or np.any(np.abs(angles) > np.radians(170)):
                continue
        radii = rng.uniform(25, 220, size=n_corners)
        straights = rng.uniform(0.4, 1.6, size=n_corners) * straight_mean
        segs = []
        for i in range(n_corners):
            segs.append(("S", straights[i], 0.0))
            segs.append(("C", angles[i], radii[i]))
        kappa, apex = _build(segs)
        if kind != "closed":
            segs.append(("S", straight_mean, 0.0))
            kappa, apex = _build(segs)
            x, y, psi = _integrate(kappa)
            s = np.arange(len(kappa)) * DS
            return Track(f"p2p-{seed}", False, s, kappa, x, y, psi, apex)
        x, y, psi = _integrate(kappa)
        err = np.array([x[-1] + np.cos(psi[-1]) * DS, y[-1] + np.sin(psi[-1]) * DS])
        # headings of the straights (constant along each straight)
        starts = []
        p = 0
        for kind_, a, b in segs:
            n = len(_build([(kind_, a, b)])[0])
            if kind_ == "S":
                starts.append((p, n))
            p += n
        best = None
        for i in range(len(starts)):
            for j in range(i + 1, len(starts)):
                hi, hj = psi[starts[i][0]], psi[starts[j][0]]
                M = np.array([[np.cos(hi), np.cos(hj)], [np.sin(hi), np.sin(hj)]])
                if abs(np.linalg.det(M)) < 0.3:
                    continue
                ab = np.linalg.solve(M, -err)
                li = straights[i] + ab[0]
                lj = straights[j] + ab[1]
                if li > 80 and lj > 80:
                    cost = abs(ab[0]) + abs(ab[1])
                    if best is None or cost < best[0]:
                        best = (cost, i, j, ab)
        if best is None:
            continue
        _, i, j, ab = best
        straights[i] += ab[0]
        straights[j] += ab[1]
        segs = []
        for k in range(n_corners):
            segs.append(("S", straights[k], 0.0))
            segs.append(("C", angles[k], radii[k]))
        kappa, apex = _build(segs)
        x, y, psi = _integrate(kappa)
        s = np.arange(len(kappa)) * DS
        return Track(f"closed-{seed}", True, s, kappa, x, y, psi, apex)
    raise RuntimeError("could not build a track")


# ---------------------------------------------------------------- driving

@dataclass
class Vehicle:
    a_lat: float = 15.0      # m/s^2 lateral limit
    a_brk: float = 15.0      # m/s^2 braking limit
    a_acc0: float = 8.0      # m/s^2 traction-limited acceleration at low speed
    v_top: float = 78.0      # m/s


@dataclass
class Perturbation:
    """Per-corner driver changes, keyed by corner index."""
    brake_earlier_m: dict = field(default_factory=dict)   # hold v_min this much longer before the apex
    brake_decel_scale: dict = field(default_factory=dict)  # >1: later, harder braking
    corner_speed_scale: dict = field(default_factory=dict)  # scales the lateral limit in the corner
    throttle_later_m: dict = field(default_factory=dict)   # hold v_min this much longer after the apex


@dataclass
class Line:
    amplitude: float = 0.0   # m, lateral offset amplitude
    seed: int = 0
    wavelengths: tuple = (180.0, 410.0, 950.0)


def line_offset(track: Track, line: Line) -> np.ndarray:
    if line.amplitude == 0:
        return np.zeros_like(track.s)
    rng = np.random.default_rng(line.seed)
    n = np.zeros_like(track.s)
    for wl in line.wavelengths:
        n += np.sin(2 * np.pi * track.s / wl + rng.uniform(0, 2 * np.pi))
    n *= line.amplitude / len(line.wavelengths)
    if track.closed:  # taper to 0 at the line so both laps cross at the same point
        taper = np.clip(np.minimum(track.s, track.length - track.s) / 200.0, 0, 1)
        n *= taper
    else:
        n *= np.clip(track.s / 200.0, 0, 1)
    return n


def _corner_windows(track: Track, kp: np.ndarray) -> list[tuple[int, int, int]]:
    """(start, apex, end) index of each designed corner on the grid."""
    out = []
    for s_apex, _sign in track.corners:
        ia = int(round(s_apex / DS))
        # extend while curvature is non-zero
        a = ia
        while a > 0 and abs(track.kappa[a - 1]) > 1e-9:
            a -= 1
        b = ia
        while b < len(kp) - 1 and abs(track.kappa[b + 1]) > 1e-9:
            b += 1
        # apex = max |path curvature| inside the corner
        ia = a + int(np.argmax(np.abs(kp[a:b + 1])))
        out.append((a, ia, b))
    return out


def _passes(cap: np.ndarray, a_brk: np.ndarray, dsig: np.ndarray, veh: Vehicle,
            v_start: float, v_end: float | None) -> np.ndarray:
    v = np.empty_like(cap)
    v[0] = min(v_start, cap[0])
    for i in range(1, len(cap)):  # forward pass: drag-limited acceleration, v dv = a dsigma
        acc = veh.a_acc0 * max(0.0, 1 - (v[i - 1] / veh.v_top) ** 2)
        v[i] = min(cap[i], np.sqrt(v[i - 1] ** 2 + 2 * acc * dsig[i - 1]))
    if v_end is not None:
        v[-1] = min(v[-1], v_end)
    for i in range(len(cap) - 2, -1, -1):  # backward pass: braking
        v[i] = min(v[i], np.sqrt(v[i + 1] ** 2 + 2 * a_brk[i] * dsig[i]))
    return v


def speed_profile(track: Track, veh: Vehicle, n: np.ndarray, pert: Perturbation,
                  v_start: float, v_end: float | None) -> dict:
    """Quasi-steady-state speed on the driven path. Earlier braking and later
    throttle are anchored to the baseline profile: the minimum speed is held
    for the given distance before the baseline end of braking, or after the
    baseline start of acceleration."""
    s = track.s
    dn = np.gradient(n, DS)
    J = np.sqrt((1 - n * track.kappa) ** 2 + dn ** 2)        # dsigma/ds
    kp = track.kappa / np.maximum(1 - n * track.kappa, 0.2)   # path curvature (approx.)
    a_lat = np.full_like(s, veh.a_lat)
    cw = _corner_windows(track, kp)
    for k, (a, ia, b) in enumerate(cw):
        if k in pert.corner_speed_scale:
            a_lat[a:b + 1] *= pert.corner_speed_scale[k]
    cap = np.minimum(veh.v_top, np.sqrt(a_lat / np.maximum(np.abs(kp), 1e-9)))
    a_brk = np.full_like(s, veh.a_brk)
    for k, (a, ia, b) in enumerate(cw):
        if k in pert.brake_decel_scale:
            lo = max(0, a - int(400 / DS))
            a_brk[lo:ia + 1] = veh.a_brk * pert.brake_decel_scale[k]
    dsig = J * DS
    v = _passes(cap, a_brk, dsig, veh, v_start, v_end)
    if pert.brake_earlier_m or pert.throttle_later_m:
        cap2 = cap.copy()
        for k, (a, ia, b) in enumerate(cw):
            vmin = v[ia]
            near = v <= vmin + 0.05
            i0 = ia
            while i0 > 0 and near[i0 - 1]:
                i0 -= 1
            i1 = ia
            while i1 < len(v) - 1 and near[i1 + 1]:
                i1 += 1
            e = int(round(pert.brake_earlier_m.get(k, 0.0) / DS))
            l_ = int(round(pert.throttle_later_m.get(k, 0.0) / DS))
            if e:
                cap2[max(0, i0 - e):i0 + 1] = np.minimum(cap2[max(0, i0 - e):i0 + 1], vmin)
            if l_:
                cap2[i1:min(len(s), i1 + l_ + 1)] = np.minimum(cap2[i1:min(len(s), i1 + l_ + 1)], vmin)
        v = _passes(cap2, a_brk, dsig, veh, v_start, v_end)
    return {"v": v, "J": J, "kp": kp, "corners": cw}


@dataclass
class Sensor:
    speed_scale: float = 0.0       # relative error of SPEED (e.g. tyre radius)
    slip_gain: float = 0.0         # s; SPEED bias = slip_gain * a_long (driven-wheel-like)
    speed_noise: float = 0.0       # m/s white noise
    yaw_noise: float = 0.0         # rad/s
    yaw_bias: float = 0.0          # rad/s
    pedal_noise: float = 0.0       # ratio
    seed: int = 0


@dataclass
class Rates:
    speed: float = 60.0
    yaw: float = 20.0
    pedals: float = 60.0
    steer: float = 60.0
    g: float = 20.0


@dataclass
class Lap:
    """Synthetic lap. Channel times are recording-relative seconds; the
    recording starts t_pre seconds before the start line and ends t_post
    after the finish line."""
    channels: dict                 # name -> (t, x)
    t_line0: float                 # true crossing time of the start line
    t_line1: float                 # true crossing time of the finish line
    truth_t: np.ndarray            # fine time grid (recording-relative)
    truth_s: np.ndarray            # centreline progress (m, 0 at the start line)
    truth_sigma: np.ndarray        # travelled path length (m)
    truth_v: np.ndarray
    truth_brake: np.ndarray
    truth_throttle: np.ndarray
    events: list                   # per corner dict of true event positions (centreline m)
    meta: dict


def _first_order(x: np.ndarray, dt: float, tau: float) -> np.ndarray:
    if tau <= 0:
        return x.copy()
    a = dt / (tau + dt)
    y = np.empty_like(x)
    y[0] = x[0]
    for i in range(1, len(x)):
        y[i] = y[i - 1] + a * (x[i] - y[i - 1])
    return y


def simulate(track: Track, veh: Vehicle = Vehicle(), pert: Perturbation = Perturbation(),
             line: Line = Line(), sensor: Sensor = Sensor(), rates: Rates = Rates(),
             t_pre: float = 2.0, t_post: float = 2.0, v_line: float = 40.0,
             phase: float = 0.0, pedal_tau: float = 0.05) -> Lap:
    n = line_offset(track, line)
    prof = speed_profile(track, veh, n, pert, v_line, v_line if track.closed else None)
    v_s, J, kp = prof["v"], prof["J"], prof["kp"]
    # time along the centreline grid
    dt_s = J * DS / np.maximum(0.5 * (v_s + np.roll(v_s, -1)), 0.1)
    dt_s[-1] = 0.0
    t_s = np.concatenate([[0.0], np.cumsum(dt_s[:-1])])
    sigma_s = np.concatenate([[0.0], np.cumsum(J[:-1] * DS)])
    lap_time = float(t_s[-1])
    # fine time grid, including constant-speed run-in/run-out
    t_fine = np.arange(-t_pre, lap_time + t_post, 1.0 / FINE_HZ)
    s_f = np.interp(t_fine, t_s, track.s)
    pre = t_fine < 0
    post = t_fine > lap_time
    s_f[pre] = t_fine[pre] * v_s[0]
    s_f[post] = track.length + (t_fine[post] - lap_time) * v_s[-1]
    v_f = np.interp(t_fine, t_s, v_s)
    sig_f = np.interp(t_fine, t_s, sigma_s)
    sig_f[pre] = s_f[pre]
    sig_f[post] = sigma_s[-1] + (s_f[post] - track.length)
    kp_f = np.interp(np.clip(s_f, 0, track.length), track.s, kp)
    kp_f[pre | post] = 0.0
    dt = 1.0 / FINE_HZ
    a_long = np.gradient(v_f, dt)
    # pedals from longitudinal acceleration (drag ignored: the model is kinematic)
    acc_cap = veh.a_acc0 * np.maximum(0.0, 1 - (v_f / veh.v_top) ** 2)
    brake_cmd = np.clip(-a_long / veh.a_brk, 0, 1)
    brake_cmd[brake_cmd < 0.02] = 0.0
    thr_cmd = np.where(a_long > 0.05, np.clip(a_long / np.maximum(acc_cap, 0.5), 0, 1), 0.0)
    thr_cmd = np.where((brake_cmd == 0) & (a_long <= 0.05), 0.25, thr_cmd)  # maintenance throttle
    thr_cmd = np.where(brake_cmd > 0, 0.0, thr_cmd)
    brake = _first_order(brake_cmd, dt, pedal_tau)
    thr = _first_order(thr_cmd, dt, pedal_tau)
    t_rec = t_fine + t_pre  # recording-relative
    rng = np.random.default_rng(sensor.seed)

    def sample(rate, x):
        ts = np.arange(phase / rate, t_rec[-1], 1.0 / rate)
        return ts, np.interp(ts, t_rec, x)

    ch = {}
    spd_true = v_f * (1 + sensor.speed_scale) + sensor.slip_gain * a_long
    ts, xs = sample(rates.speed, spd_true)
    ch["SPEED"] = (ts, np.maximum(0.0, xs + rng.normal(0, sensor.speed_noise, len(xs))) if sensor.speed_noise else np.maximum(0.0, xs))
    yaw = v_f * kp_f + sensor.yaw_bias
    ts, xs = sample(rates.yaw, yaw)
    ch["ROTY"] = (ts, xs + (rng.normal(0, sensor.yaw_noise, len(xs)) if sensor.yaw_noise else 0))
    ts, xs = sample(rates.g, v_f ** 2 * kp_f / G)
    ch["G_LAT"] = (ts, xs)
    ts, xs = sample(rates.g, a_long / G)
    ch["G_LON"] = (ts, xs)
    for name, sig in (("THROTTLE", thr), ("BRAKE", brake)):
        ts, xs = sample(rates.pedals, sig)
        if sensor.pedal_noise:
            xs = np.clip(xs + rng.normal(0, sensor.pedal_noise, len(xs)), 0, 1)
        ch[name] = (ts, xs * 100.0)
    ts, xs = sample(rates.steer, np.degrees(np.arctan(2.7 * kp_f)) * 13.0)
    ch["STEERANGLE"] = (ts, xs)
    # true events on the noise-free 1 kHz pedals, per corner
    evs = []
    for k, (lo, hi, s_apex) in enumerate(corner_segments(track, prof["corners"])):
        evs.append(_true_events(t_rec, s_f, v_f, brake, thr, lo, hi, s_apex, k))
    meta = {"track": track.name, "lap_time": lap_time, "path_length": float(sigma_s[-1]),
            "centreline_length": track.length, "t_pre": t_pre}
    return Lap(ch, t_pre, t_pre + lap_time, t_rec, s_f, sig_f, v_f, brake, thr, evs, meta)


BRAKE_ON = 0.05
BRAKE_OFF = 0.02
THROTTLE_ON = 0.30   # above maintenance throttle (0.25)
THROTTLE_FULL = 0.98


def corner_segments(track: Track, cw: list) -> list[tuple[float, float, float]]:
    """(lo, hi, s_apex) centreline bounds of each corner's analysis segment:
    from the midpoint of the preceding straight to the midpoint of the
    following straight."""
    out = []
    for k, (a, ia, b) in enumerate(cw):
        prev_end = cw[k - 1][2] if k > 0 else 0
        next_start = cw[k + 1][0] if k + 1 < len(cw) else len(track.s) - 1
        lo = track.s[(prev_end + a) // 2] if k > 0 else 0.0
        hi = track.s[(b + next_start) // 2] if k + 1 < len(cw) else track.length
        out.append((float(lo), float(hi), float(track.s[ia])))
    return out


def _true_events(t, s, v, brake, thr, lo, hi, s_apex, k) -> dict:
    """Events of corner k on the noise-free 1 kHz truth (same thresholds as
    metrics.py). Positions are centreline metres."""
    w = (s >= lo) & (s < hi)
    idx = np.flatnonzero(w)
    out = {"corner": k, "s_apex": float(s_apex), "lo": float(lo), "hi": float(hi)}
    if len(idx) == 0:
        return out
    i_min = idx[np.argmin(v[idx])]
    out["min_speed"] = float(v[i_min])
    out["s_min_speed"] = float(s[i_min])
    before = idx[idx <= i_min]
    on = before[brake[before] >= BRAKE_ON]
    if len(on):
        # last onset before the apex: walk back from the last braking sample
        j = on[-1]
        while j > before[0] and brake[j - 1] >= BRAKE_ON:
            j -= 1
        out["s_brake_on"] = float(s[j])
        r = np.flatnonzero((np.arange(len(brake)) > j) & (brake < BRAKE_OFF) & w)
        if len(r):
            out["s_brake_off"] = float(s[r[0]])
    # throttle events are rising crossings after the minimum (a throttle
    # already above the threshold at the minimum gives no event)
    after = idx[(idx >= i_min) & (idx > 0)]
    tr = after[(thr[after] >= THROTTLE_ON) & (thr[after - 1] < THROTTLE_ON)]
    if len(tr):
        out["s_throttle_on"] = float(s[tr[0]])
    fu = after[(thr[after] >= THROTTLE_FULL) & (thr[after - 1] < THROTTLE_FULL)]
    if len(fu):
        out["s_full_throttle"] = float(s[fu[0]])
    return out


def with_gap(lap: Lap, channels: tuple, t0: float, t1: float) -> Lap:
    ch = dict(lap.channels)
    for n in channels:
        t, x = ch[n]
        keep = (t < t0) | (t > t1)
        ch[n] = (t[keep], x[keep])
    return replace(lap, channels=ch)
