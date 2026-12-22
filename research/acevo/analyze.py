#!/usr/bin/env python3
"""ABI research on native AC EVO raw captures (SPEC-005A, phase 1).

Research only: not part of the product and never shipped. Input is the CSV
export of `simtel raw-decode FILE.straw --dump-fields DIR` (private) and,
optionally, a MoTeC dump of the same run made with `research/ld-dump`
(private). Output is JSON on stdout or in a private directory. Nothing this
script reads or writes belongs in the repository.

    python3 research/acevo/analyze.py internal FIELDS_DIR
    python3 research/acevo/analyze.py motec FIELDS_DIR MOTEC_DUMP_DIR

`internal` checks what a capture says about itself: counters and cadence,
value ranges, consistency between fields that should agree (speed against
the velocity vector and against position differences, acceleration against
the speed derivative, gear against the rpm/speed ratio), discontinuities
and the timing candidates. `motec` aligns the capture with the MoTeC export
on pedal events (not on speed) and compares channel by channel.

Every statement it prints is an observation about one capture, not a claim
about the game's ABI.
"""
import json
import os
import sys

import numpy as np

G0 = 9.80665


def load(path):
    with open(path) as f:
        names = f.readline().strip().split(',')
    a = np.loadtxt(path, delimiter=',', skiprows=1, ndmin=2)
    return {n: a[:, i] for i, n in enumerate(names)}


def r(x, n=4):
    if x is None:
        return None
    x = float(x)
    return None if not np.isfinite(x) else round(x, n)


def stats(x):
    x = x[np.isfinite(x)]
    if not len(x):
        return None
    return {'min': r(x.min()), 'max': r(x.max()), 'mean': r(x.mean()), 'p50': r(np.median(x))}


def counts(x, limit=12):
    v, c = np.unique(x, return_counts=True)
    o = np.argsort(-c)[:limit]
    return {str(r(v[i], 5)): int(c[i]) for i in o}


def runs(mask, t):
    """[start_s, end_s, n] of every run of True."""
    out = []
    if not mask.any():
        return out
    d = np.diff(np.concatenate(([0], mask.astype(np.int8), [0])))
    for a, b in zip(np.flatnonzero(d == 1), np.flatnonzero(d == -1)):
        out.append([r(t[a], 3), r(t[b - 1], 3), int(b - a)])
    return out


def internal(d):
    p = load(os.path.join(d, 'physics.csv'))
    g = load(os.path.join(d, 'graphics.csv'))
    t = (p['mono_ns'] - p['mono_ns'][0]) / 1e9
    tg = (g['mono_ns'] - p['mono_ns'][0]) / 1e9
    out = {'unique_physics_observations': len(t), 'unique_graphics_observations': len(tg), 'span_s': r(t[-1], 3)}

    # --- counters and cadence
    dc = np.diff(p['physics.packet_id'])
    dt = np.diff(t)
    live = dt < 0.25
    out['physics_counter'] = {
        'advance_per_observation': counts(dc, 8),
        'rate_per_s_while_updating': r(dc[live & (dc > 0)].sum() / dt[live & (dc > 0)].sum(), 3),
        'backward_steps': int((dc < 0).sum()),
        'same_counter_but_changed': int((dc == 0).sum()),
        'gaps_longer_than_250ms': [[r(t[i], 3), r(dt[i], 3), int(dc[i])] for i in np.flatnonzero(~live)][:20],
    }
    dcg = np.diff(g['graphics.packet_id'])
    dtg = np.diff(tg)
    out['graphics_counter'] = {
        'advance_per_observation': counts(dcg, 8),
        'rate_per_s_while_updating': r(dcg[(dtg < 0.25) & (dcg > 0)].sum() / dtg[(dtg < 0.25) & (dcg > 0)].sum(), 3),
        'backward_steps': int((dcg < 0).sum()),
    }

    # --- ranges of the decoded and candidate fields
    names = ['physics.throttle', 'physics.brake', 'physics.fuel', 'physics.rpm', 'physics.steer', 'physics.speed_kmh',
             'physics.acc_g[0]', 'physics.acc_g[1]', 'physics.acc_g[2]', 'physics.heading', 'physics.pitch', 'physics.roll',
             'physics.clutch', 'physics.water_temp', 'physics.tc_setting', 'physics.abs_setting', 'physics.brake_bias',
             'physics.ride_height[0]', 'physics.ride_height[1]']
    names += [f'physics.{k}[{i}]' for k in ('tyre_pressure', 'suspension_travel', 'wheel_load', 'tyre_core_temp', 'slip_ratio',
                                              'slip_angle', 'brake_torque', 'wheel_angular_speed', 'camber', 'wheel_slip') for i in range(4)]
    out['ranges'] = {n: stats(p[n]) for n in names}
    out['discrete'] = {
        'physics.gear': counts(p['physics.gear']),
        'physics.tc_in_action': counts(p['physics.tc_in_action']),
        'physics.abs_in_action': counts(p['physics.abs_in_action']),
        'physics.brake_bias': counts(np.round(p['physics.brake_bias'], 4)),
        'physics.tc_setting': counts(np.round(p['physics.tc_setting'], 4)),
        'physics.abs_setting': counts(np.round(p['physics.abs_setting'], 4)),
        'graphics.status': counts(g['graphics.status']),
        'graphics.tc_active': counts(g['graphics.tc_active']),
        'graphics.abs_active': counts(g['graphics.abs_active']),
        'graphics.gear_int': counts(g['graphics.gear_int']),
        'graphics.car_location': counts(g['graphics.car_location']),
        'graphics.electronics_tc_level': counts(g['graphics.electronics_tc_level']),
        'graphics.electronics_abs_level': counts(g['graphics.electronics_abs_level']),
        'graphics.electronics_brake_bias': counts(np.round(g['graphics.electronics_brake_bias'], 4)),
        'graphics.is_in_pit_box': counts(g['graphics.is_in_pit_box']),
        'graphics.is_in_pit_lane': counts(g['graphics.is_in_pit_lane']),
        'graphics.is_valid_lap': counts(g['graphics.is_valid_lap']),
        'graphics.active_cars': counts(g['graphics.active_cars']),
    }

    # --- transient observations: everything behind the counter zero, or the bias away from its usual value
    zero = (p['physics.speed_kmh'] == 0) & (p['physics.rpm'] == 0) & (p['physics.brake_bias'] == 0) & (p['physics.tyre_pressure[0]'] == 0)
    bias = np.round(p['physics.brake_bias'], 3)
    usual = float(np.median(bias[bias > 0])) if (bias > 0).any() else 0.0
    out['transients'] = {
        'zero_like_observations': int(zero.sum()), 'zero_like_runs': runs(zero, t)[:20],
        'usual_brake_bias': r(usual), 'bias_not_usual_runs': runs(bias != usual, t)[:20],
    }

    # --- consistency between fields
    v = p['physics.speed_kmh'] / 3.6
    vel = np.sqrt(p['physics.velocity[0]'] ** 2 + p['physics.velocity[1]'] ** 2 + p['physics.velocity[2]'] ** 2)
    lv = np.sqrt(p['physics.local_velocity[0]'] ** 2 + p['physics.local_velocity[1]'] ** 2 + p['physics.local_velocity[2]'] ** 2)
    ok = ~zero
    out['speed_vs_velocity_vector'] = {
        'rms_m_s': r(np.sqrt(np.mean((v[ok] - vel[ok]) ** 2))), 'max_abs_m_s': r(np.abs(v[ok] - vel[ok]).max()),
        'local_velocity_rms_m_s': r(np.sqrt(np.mean((v[ok] - lv[ok]) ** 2))),
        'local_velocity_axis_means_abs': [r(np.abs(p[f'physics.local_velocity[{i}]'][ok]).mean()) for i in range(3)],
    }
    # contact points: four XYZ vectors
    cp = np.stack([p[f'physics.tyre_contact_point[{i}]'] for i in range(12)], axis=1).reshape(-1, 4, 3)
    centre = cp.mean(axis=1)
    step = np.linalg.norm(np.diff(centre, axis=0), axis=1)
    vmid = 0.5 * (v[1:] + v[:-1])
    good = live & ok[1:] & ok[:-1] & (step < 20)
    out['position_from_contact_points'] = {
        'path_length_m': r(step[good].sum(), 2), 'speed_integral_m': r((vmid * dt)[good].sum(), 2),
        'jumps_over_20m': [[r(t[i + 1], 3), r(step[i], 1)] for i in np.flatnonzero(step >= 20)][:20],
        'axis_ranges_m': [[r(centre[ok, i].min(), 1), r(centre[ok, i].max(), 1)] for i in range(3)],
        'track_width_front_m': r(np.median(np.linalg.norm(cp[ok, 0] - cp[ok, 1], axis=1)), 3),
        'track_width_rear_m': r(np.median(np.linalg.norm(cp[ok, 2] - cp[ok, 3], axis=1)), 3),
        'wheelbase_left_m': r(np.median(np.linalg.norm(cp[ok, 0] - cp[ok, 2], axis=1)), 3),
    }
    # graphics position candidate against the contact-point centre (nearest earlier physics observation)
    gx = np.stack([g[f'graphics.car_coordinates[{i}]'] for i in range(3)], axis=1)
    ix = np.clip(np.searchsorted(p['mono_ns'], g['mono_ns'], side='right') - 1, 0, len(t) - 1)
    dpos = np.linalg.norm(gx - centre[ix], axis=1)
    okg = ok[ix] & (np.abs(gx).sum(axis=1) > 0)
    gstep = np.linalg.norm(np.diff(gx, axis=0), axis=1)
    out['graphics_position_candidate'] = {
        'distance_to_contact_centre_m': stats(dpos[okg]),
        'path_length_m': r(gstep[(gstep < 20) & (np.diff(tg) < 0.25)].sum(), 2),
        'jumps_over_20m': [[r(tg[i + 1], 3), r(gstep[i], 1)] for i in np.flatnonzero(gstep >= 20)][:20],
        'other_vehicle_slots_nonzero': [int((np.abs(np.stack([g[f'graphics.car_coordinates[{3 * k + i}]'] for i in range(3)], axis=1)).sum(axis=1) > 0).sum()) for k in range(1, 4)],
    }
    # acceleration: longitudinal against d(speed)/dt, lateral against speed * yaw rate
    w = 10  # 0.1 s at 100 Hz
    if len(t) > 4 * w:
        dv = (v[w:] - v[:-w]) / (t[w:] - t[:-w])
        mid = slice(w // 2, w // 2 + len(dv))
        sel = (t[w:] - t[:-w] < 0.15) & ok[w:] & ok[:-w] & (v[mid] > 5)
        alon = p['physics.acc_g[2]'][mid][sel]
        fit = np.polyfit(alon, dv[sel], 1)
        head = np.unwrap(p['physics.heading'])
        yaw = (head[w:] - head[:-w]) / (t[w:] - t[:-w])
        alat = p['physics.acc_g[0]'][mid][sel]
        vy = (v[mid] * yaw)[sel]
        fl = np.polyfit(alat, vy, 1)
        out['acceleration'] = {
            'dspeed_dt_per_unit_of_acc2': r(fit[0], 3), 'corr_acc2_dspeed': r(np.corrcoef(alon, dv[sel])[0, 1]),
            'speed_times_heading_rate_per_unit_of_acc0': r(fl[0], 3), 'corr_acc0_v_yaw': r(np.corrcoef(alat, vy)[0, 1]),
            'acc1_mean_while_moving': r(p['physics.acc_g[1]'][mid][sel].mean()),
        }
    # gear against rpm / speed (a gear has one ratio)
    gears = {}
    for gi in np.unique(p['physics.gear']):
        m = (p['physics.gear'] == gi) & (v > 8) & (p['physics.clutch'] > 0.99 if (p['physics.clutch'] > 0.99).any() else True)
        if m.sum() > 50:
            ratio = p['physics.rpm'][m] / v[m]
            gears[str(int(gi))] = {'n': int(m.sum()), 'rpm_per_m_s_p50': r(np.median(ratio), 2), 'spread_p10_p90': [r(np.percentile(ratio, 10), 2), r(np.percentile(ratio, 90), 2)],
                                   'speed_kmh_p50': r(np.median(v[m]) * 3.6, 1)}
        else:
            gears[str(int(gi))] = {'n': int((p['physics.gear'] == gi).sum()), 'speed_kmh_max': r((v[p['physics.gear'] == gi]).max() * 3.6, 1)}
    out['gear_vs_ratio'] = gears
    # steering: physics input against the graphics degrees candidate
    sd = g['graphics.steer_degrees']
    st = p['physics.steer'][ix]
    if np.ptp(sd) > 0:
        f = np.polyfit(st[okg], sd[okg], 1)
        out['steer'] = {'graphics_degrees_per_physics_unit': r(f[0], 2), 'offset_deg': r(f[1], 3), 'corr': r(np.corrcoef(st[okg], sd[okg])[0, 1], 5),
                        'residual_rms_deg': r(np.sqrt(np.mean((np.polyval(f, st[okg]) - sd[okg]) ** 2)), 3),
                        'physics_range': [r(p['physics.steer'].min()), r(p['physics.steer'].max())], 'graphics_deg_range': [r(sd.min()), r(sd.max())]}
    # graphics gear against physics gear
    out['gear_graphics_minus_physics'] = counts(g['graphics.gear_int'][okg] - p['physics.gear'][ix][okg])
    # wheel angular speed against speed: effective rolling radius
    out['rolling_radius_m'] = [r(np.median(v[(v > 20) & ok] / p[f'physics.wheel_angular_speed[{i}]'][(v > 20) & ok]), 4) if ((v > 20) & ok).any() else None for i in range(4)]
    # --- timing candidates
    cl = g['graphics.current_lap_time_ms']
    resets = np.flatnonzero(np.diff(cl) < -1000)
    out['timing'] = {
        'current_lap_ms_range': [int(cl.min()), int(cl.max())],
        'current_lap_rate_ms_per_s': r(np.median(np.diff(cl)[np.diff(tg) < 0.05] / np.diff(tg)[np.diff(tg) < 0.05]), 1),
        'current_lap_resets': [[r(tg[i + 1], 3), int(cl[i]), int(cl[i + 1]), [r(x, 1) for x in gx[i + 1]]] for i in resets][:20],
        'last_lap_ms_values': counts(g['graphics.last_lap_time_ms']), 'best_lap_ms_values': counts(g['graphics.best_lap_time_ms']),
        'predicted_lap_ms_range': [int(g['graphics.predicted_lap_time_ms'].min()), int(g['graphics.predicted_lap_time_ms'].max())],
        'npos_range': [r(g['graphics.npos'].min()), r(g['graphics.npos'].max())],
        'valid_lap_changes': [[r(tg[i + 1], 3), int(g['graphics.is_valid_lap'][i + 1])] for i in np.flatnonzero(np.diff(g['graphics.is_valid_lap']) != 0)][:20],
        'pit_lane_changes': [[r(tg[i + 1], 3), int(g['graphics.is_in_pit_lane'][i + 1])] for i in np.flatnonzero(np.diff(g['graphics.is_in_pit_lane']) != 0)][:20],
        'pit_box_changes': [[r(tg[i + 1], 3), int(g['graphics.is_in_pit_box'][i + 1])] for i in np.flatnonzero(np.diff(g['graphics.is_in_pit_box']) != 0)][:20],
        'status_changes': [[r(tg[i + 1], 3), int(g['graphics.status'][i + 1])] for i in np.flatnonzero(np.diff(g['graphics.status']) != 0)][:20],
    }
    return out


def load_motec(dump):
    """Channels of one `ld-dump` recording: name -> (rate_hz, values)."""
    sub = [os.path.join(dump, x) for x in sorted(os.listdir(dump)) if os.path.isfile(os.path.join(dump, x, 'meta.json'))]
    if len(sub) != 1:
        raise SystemExit(f'expected exactly one recording in {dump}, found {len(sub)}')
    meta = json.load(open(os.path.join(sub[0], 'meta.json')))
    ch = {c['name']: (c['rate_hz'], np.fromfile(os.path.join(sub[0], c['file']), dtype='<f4').astype(np.float64)) for c in meta['channels']}
    beacons = [float(m['attributes']['Time']) / 1e6 for m in (meta.get('ldx') or {}).get('markers', []) if 'Time' in m.get('attributes', {})]
    return ch, beacons


def xcorr_lag(a, b, lo, hi):
    """Lag k in [lo, hi) maximizing the normalized correlation of a[i] with b[i + k]."""
    n = len(a)
    a0 = a - a.mean()
    sa = np.sqrt((a0 ** 2).sum())
    best = (-2.0, None)
    seg = b[max(0, lo):hi + n]
    if len(seg) < n or sa == 0:
        return None, None
    # sliding dot products through one correlation call
    num = np.correlate(seg, a0, mode='valid')
    c1 = np.concatenate(([0.0], np.cumsum(seg)))
    c2 = np.concatenate(([0.0], np.cumsum(seg ** 2)))
    m = (c1[n:] - c1[:-n]) / n
    var = (c2[n:] - c2[:-n]) - n * m * m
    with np.errstate(divide='ignore', invalid='ignore'):
        cc = np.where(var > 1e-9, num / (sa * np.sqrt(np.maximum(var, 1e-12))), -2.0)
    k = int(np.argmax(cc))
    return max(0, lo) + k, float(cc[k])


def motec(fields, dump):
    p = load(os.path.join(fields, 'physics.csv'))
    g = load(os.path.join(fields, 'graphics.csv'))
    ch, beacons = load_motec(dump)
    t = (p['mono_ns'] - p['mono_ns'][0]) / 1e9
    tg = (g['mono_ns'] - p['mono_ns'][0]) / 1e9
    out = {'motec_duration_s': r(len(ch['THROTTLE'][1]) / ch['THROTTLE'][0], 3), 'native_span_s': r(t[-1], 3), 'beacons_ld_s': [r(b, 3) for b in beacons]}

    # --- 1. alignment on pedal events (throttle minus brake), never on speed.
    # Two native clocks are tried: the capture clock (wall time) and the
    # producer's step clock (update counter times the step length). If the
    # export follows the step clock, its offset is constant there while it
    # jumps on the capture clock whenever the producer stops stepping.
    hz = 60
    ld = ch['THROTTLE'][1] / 100 - ch['BRAKE'][1] / 100
    pedal = p['physics.throttle'] - p['physics.brake']
    cnt = p['physics.packet_id'] - p['physics.packet_id'][0]
    adv = np.diff(cnt)
    dtw = np.diff(t)
    # Seconds per counter step: the reciprocal of the median rate over 10 s
    # windows, so that short intervals in which the producer steps at
    # another rate (seen at respawns) do not bias it.
    edges = np.searchsorted(t, np.arange(0, t[-1], 10.0))
    rates = [(cnt[b - 1] - cnt[a]) / (t[b - 1] - t[a]) for a, b in zip(edges, edges[1:]) if b - a > 100]
    step = 1.0 / float(np.median(rates))
    tau = cnt * step
    keep = np.concatenate((np.diff(tau) > 0, [True]))  # last observation of each counter value
    win, hop = 20 * hz, 5 * hz

    def align(nat_t, nat_v):
        grid = np.arange(nat_t[0], nat_t[-1], 1 / hz)
        nat = np.interp(grid, nat_t, nat_v)
        rows = []
        for a in range(0, len(ld) - win, hop):
            seg = ld[a:a + win]
            if np.ptp(seg) < 0.5:
                continue  # no pedal event in the window
            k, c = xcorr_lag(seg, nat, 0, len(nat))
            if k is None or c < 0.98:
                continue
            lag = grid[0] + (k - a) / hz
            tt = a / hz + np.arange(win) / hz
            cand = lag + np.arange(-0.04, 0.0401, 0.001)
            err = [np.sqrt(np.mean((np.interp(tt + x, nat_t, nat_v) - seg) ** 2)) for x in cand]
            jj = int(np.argmin(err))
            rows.append([a / hz, cand[jj], err[jj]])
        rows = np.array(rows)
        seg_ix = np.concatenate(([0], np.cumsum(np.abs(np.diff(rows[:, 1])) > 0.05)))
        pl = []
        for sx in np.unique(seg_ix):
            m = seg_ix == sx
            if m.sum() >= 2:
                pl.append({'ld_from_s': r(rows[m, 0].min(), 1), 'ld_to_s': r(rows[m, 0].max() + win / hz, 1), 'windows': int(m.sum()),
                           'native_minus_ld_s': r(np.median(rows[m, 1]), 4), 'spread_s': r(rows[m, 1].max() - rows[m, 1].min(), 4),
                           'pedal_rms': r(np.median(rows[m, 2]), 4)})
        return {'windows_used': int(len(rows)), 'plateaus': pl,
                'offset_range_s': [r(rows[:, 1].min(), 4), r(rows[:, 1].max(), 4)] if len(rows) else None}

    wall = align(t, pedal)
    stepc = align(tau[keep], pedal[keep])
    stalls = runs((adv == 0) & (dtw < 0.05), t[1:])
    # counter steps per second of capture time in 20 s windows: below the
    # nominal rate the simulation runs slower than real time
    e20 = np.searchsorted(t, np.arange(0, t[-1], 20.0))
    slow = [[r(t[a], 0), r((cnt[b - 1] - cnt[a]) / (t[b - 1] - t[a]), 2)] for a, b in zip(e20, e20[1:]) if b - a > 100]
    out['alignment'] = {
        'method': 'throttle minus brake, 20 s windows every 5 s, full-range correlation (>= 0.98), refined at 1 ms; windows without pedal events skipped',
        'capture_clock': wall, 'step_clock': stepc, 'seconds_per_counter_step': r(step, 7),
        'counter_stalls_capture_time': [x for x in stalls if x[2] >= 5][:20],
        'counter_stall_total_s': r(sum(x[1] - x[0] + 0.01 for x in stalls), 3),
        'windows_20s_below_332_steps_per_s': [x for x in slow if x[1] < 332.0][:30],
    }
    # The clock on which the offset is piecewise constant is used; only
    # plateaus with a tight pedal fit and at least five windows count.
    use = wall if len(wall['plateaus']) <= len(stepc['plateaus']) else stepc
    out['alignment']['clock_used'] = 'capture_clock' if use is wall else 'step_clock'
    plateaus = [pl for pl in use['plateaus'] if pl['pedal_rms'] < 0.02 and pl['windows'] >= 5]
    out['alignment']['plateaus_used'] = plateaus
    tau_k, t_k = tau[keep], t[keep]
    odd = np.concatenate(([False], adv == 0)) | ((p['physics.speed_kmh'] == 0) & (p['physics.rpm'] == 0) & (p['physics.brake_bias'] == 0))
    excluded = []
    for a, b, _n in runs(odd, t):
        if excluded and a - excluded[-1][1] < 5:
            excluded[-1][1] = b
        else:
            excluded.append([a, b])
    out['alignment']['excluded_capture_intervals'] = excluded

    def native_time(ld_t):
        """LD time -> capture time; NaN outside the plateaus (2 s margin)."""
        nt = np.full(len(ld_t), np.nan)
        for pl in plateaus:
            m = (ld_t >= pl['ld_from_s'] + 2) & (ld_t <= pl['ld_to_s'] - 2)
            x = ld_t[m] + pl['native_minus_ld_s']
            nt[m] = x if use is wall else np.interp(x, tau_k, t_k)
        # nothing is compared within 3 s of an observation with a stopped
        # counter or zero-filled content (respawns)
        for a, b in excluded:
            nt[(nt > a - 3) & (nt < b + 3)] = np.nan
        return nt

    def series(name):
        hz_c, v = ch[name]
        lt = np.arange(len(v)) / hz_c
        return lt, v, native_time(lt)

    def cmp(name, nat_v, scale=1.0, discrete=False, nat_t=t):
        lt, v, nt = series(name)
        ok = np.isfinite(nt)
        nt, v = nt[ok], v[ok]
        if discrete:
            ix = np.clip(np.searchsorted(nat_t, nt, side='right') - 1, 0, len(nat_t) - 1)
            x = nat_v[ix] * scale
        else:
            x = np.interp(nt, nat_t, nat_v) * scale
        d = x - v
        res = {'n': int(len(v)), 'rms_diff': r(np.sqrt(np.mean(d ** 2)), 5), 'p99_abs_diff': r(np.percentile(np.abs(d), 99), 5),
               'motec_range': [r(v.min()), r(v.max())]}
        if np.ptp(x) > 0 and np.ptp(v) > 0:
            f = np.polyfit(x, v, 1)
            res.update({'motec_per_native': r(f[0], 5), 'offset': r(f[1], 5), 'corr': r(np.corrcoef(x, v)[0, 1], 6)})
        return res

    c = {}
    c['SPEED m/s vs speed_kmh/3.6'] = cmp('SPEED', p['physics.speed_kmh'], 1 / 3.6)
    c['RPMS vs rpm'] = cmp('RPMS', p['physics.rpm'])
    c['THROTTLE % vs throttle*100'] = cmp('THROTTLE', p['physics.throttle'], 100)
    c['BRAKE % vs brake*100'] = cmp('BRAKE', p['physics.brake'], 100)
    c['CLUTCH % vs clutch*100'] = cmp('CLUTCH', p['physics.clutch'], 100)
    c['STEERANGLE deg vs physics steer'] = cmp('STEERANGLE', p['physics.steer'])
    c['STEERANGLE deg vs graphics steer_degrees'] = cmp('STEERANGLE', g['graphics.steer_degrees'], nat_t=tg)
    c['G_LAT vs acc_g[0]'] = cmp('G_LAT', p['physics.acc_g[0]'])
    c['G_LON vs acc_g[2]'] = cmp('G_LON', p['physics.acc_g[2]'])
    c['FUEL L vs fuel'] = cmp('FUEL', p['physics.fuel'])
    head = np.unwrap(p['physics.heading'])
    w = 5
    yaw = np.concatenate((np.zeros(w), (head[2 * w:] - head[:-2 * w]) / (t[2 * w:] - t[:-2 * w]), np.zeros(w)))
    c['ROTY rad/s vs d(heading)/dt'] = cmp('ROTY', yaw)
    c['AERO_HEIGHT0 mm vs ride_height[0]'] = cmp('AERO_HEIGHT0', p['physics.ride_height[0]'])
    c['AERO_HEIGHT3 mm vs ride_height[1]'] = cmp('AERO_HEIGHT3', p['physics.ride_height[1]'])
    out['channels'] = c

    # gear: joint counts of (native index, MoTeC gear)
    lt, v, nt = series('GEAR')
    ok = np.isfinite(nt)
    ix = np.clip(np.searchsorted(t, nt[ok], side='right') - 1, 0, len(t) - 1)
    pairs, n = np.unique(np.stack([p['physics.gear'][ix], v[ok]], axis=1), axis=0, return_counts=True)
    out['gear_joint_counts_native_index_motec'] = [[int(a), int(b), int(k)] for (a, b), k in sorted(zip(map(tuple, pairs), n), key=lambda z: -z[1])][:24]

    # per-wheel pairings: which native element goes with which MoTeC wheel
    def pairing(prefix, field, scale=1.0, mul=None):
        m = {}
        for wname in ('LF', 'RF', 'LR', 'RR'):
            lt, v, nt = series(f'{prefix}_{wname}')
            ok = np.isfinite(nt)
            row = []
            for i in range(4):
                x = np.interp(nt[ok], t, p[f'{field}[{i}]'] * (mul[i] if mul is not None else 1.0)) * scale
                cc = np.corrcoef(x, v[ok])[0, 1] if np.ptp(x) > 0 else float('nan')
                row.append([r(cc, 4), r(np.sqrt(np.mean((x - v[ok]) ** 2)), 4)])
            m[wname] = row
        return m

    out['wheel_pairing_corr_rms'] = {
        'TYRE_PRESS psi vs tyre_pressure': pairing('TYRE_PRESS', 'physics.tyre_pressure'),
        'SUS_TRAVEL mm vs suspension_travel*1000': pairing('SUS_TRAVEL', 'physics.suspension_travel', 1000),
        'WHEEL_SPEED m/s vs wheel_angular_speed*radius': pairing('WHEEL_SPEED', 'physics.wheel_angular_speed', 1.0, [0.3356, 0.3356, 0.3438, 0.3438]),
        'WHEEL_SR vs slip_ratio': pairing('WHEEL_SR', 'physics.slip_ratio'),
        'BRAKE_TORQUE Nm vs brake_torque field': pairing('BRAKE_TORQUE', 'physics.brake_torque'),
        'TYRE_TAIR C vs tyre_core_temp': pairing('TYRE_TAIR', 'physics.tyre_core_temp'),
        'BRAKE_TEMP C vs tyre_core_temp (control: unrelated)': pairing('BRAKE_TEMP', 'physics.tyre_core_temp'),
    }

    # brake torque front fraction (MoTeC) against the native bias, stationary or braking hard
    bt = {wn: series(f'BRAKE_TORQUE_{wn}') for wn in ('LF', 'RF', 'LR', 'RR')}
    tot = sum(bt[wn][1] for wn in bt)
    front = bt['LF'][1] + bt['RF'][1]
    sel = (tot > 500) & np.isfinite(bt['LF'][2])
    out['brake_torque_front_fraction'] = {'n': int(sel.sum()), 'p50': r(np.median(front[sel] / tot[sel]), 5), 'p05': r(np.percentile(front[sel] / tot[sel], 5), 5),
                                          'p95': r(np.percentile(front[sel] / tot[sel], 95), 5),
                                          'native_bias_p50_same_times': r(np.median(np.interp(bt['LF'][2][sel], t, p['physics.brake_bias'])), 5),
                                          'total_torque_per_unit_native_field': r(np.median(tot[sel] / np.maximum(1e-9, sum(np.interp(bt['LF'][2][sel], t, p[f'physics.brake_torque[{i}]']) for i in range(4)))), 1)}

    # TC / ABS: MoTeC intervention channels against every native candidate
    def flags(name, cands):
        lt, v, nt = series(name)
        ok = np.isfinite(nt)
        on = v[ok] > 0
        res = {'motec_samples': int(ok.sum()), 'motec_on': int(on.sum()), 'motec_values': counts(v[ok], 6)}
        for label, nt_c, nv in cands:
            # a MoTeC sample covers 50 ms: the native flag counts as on if it was on within +-60 ms
            a = np.searchsorted(nt_c, nt[ok] - 0.06)
            b = np.searchsorted(nt_c, nt[ok] + 0.06)
            cs = np.concatenate(([0], np.cumsum(nv > 0)))
            non = (cs[b] - cs[a]) > 0
            tp, fp, fn = int((on & non).sum()), int((~on & non).sum()), int((on & ~non).sum())
            res[label] = {'native_on': int(non.sum()), 'both': tp, 'native_only': fp, 'motec_only': fn,
                          'agreement': r((tp + (~on & ~non).sum()) / max(1, len(on)), 5)}
        return res

    out['tc'] = flags('TC', [('physics.tc_in_action (672)', t, p['physics.tc_in_action']), ('physics.tc_setting (204)', t, p['physics.tc_setting']),
                             ('graphics.tc_active (45)', tg, g['graphics.tc_active'])])
    out['abs'] = flags('ABS', [('physics.abs_in_action (676)', t, p['physics.abs_in_action']), ('physics.abs_setting (252)', t, p['physics.abs_setting']),
                               ('graphics.abs_active (46)', tg, g['graphics.abs_active'])])

    # offset jumps against the intervals in which the status field is not "live"
    st = g['graphics.status']
    out['status_not_live_intervals'] = [[a, b, n, r(b - a + float(np.median(np.diff(tg))), 3)] for a, b, n in runs(st != 2, tg)]
    out['offset_steps_s'] = [r(b['native_minus_ld_s'] - a['native_minus_ld_s'], 4) for a, b in zip(plateaus, plateaus[1:])]

    # beacons against the native lap timer resets
    cl = g['graphics.current_lap_time_ms']
    resets = tg[1:][np.diff(cl) < -1000]
    out['beacons_vs_native_resets'] = {'beacons_native_time_s': [r(x, 3) for x in native_time(np.array(beacons))],
                                       'native_timer_resets_s': [r(x, 3) for x in resets]}
    return out


if __name__ == '__main__':
    if len(sys.argv) >= 3 and sys.argv[1] == 'internal':
        json.dump(internal(sys.argv[2]), sys.stdout, indent=1)
    elif len(sys.argv) >= 4 and sys.argv[1] == 'motec':
        json.dump(motec(sys.argv[2], sys.argv[3]), sys.stdout, indent=1)
    else:
        print(__doc__)
        sys.exit(2)
