#!/usr/bin/env python3
"""Stream benchmark for `simtel serve` (SPEC-002 §7; stdlib only, Linux).

    python3 scripts/bench-serve.py --bin target/release/simtel --store STORE \
        --session ID [--seconds 60] [--clients 3] [--slow 1] [--rate 60] \
        [--speed 1] [--channels drive|engineer|all] [--idle-seconds 0] [--json OUT]
        [--comparison]

With --comparison the clients negotiate protocol 2 and opt in to the
SPEC-003B comparison stream (the store's shared selection must be set);
comparison frames and reliable comparison messages are counted
separately and their bytes are included in the client totals.

Starts the server (loopback, --session --autoplay), connects N healthy
WebSocket clients and optional slow clients (tiny receive buffer, never
read), and reports per client: frames/s vs requested rate, inter-frame
interval percentiles, sequence gaps, bytes/s, and server-side latencies
(flush->receive, oldest ingest->receive) using ping/pong clock-offset
correlation on the same host (uncertainty = min RTT / 2). Samples server
CPU (utime+stime from /proc) and RSS every second. Prints no telemetry
values and no file names.
"""
import argparse
import base64
import json
import os
import socket
import statistics
import struct
import subprocess
import sys
import threading
import time

DRIVE = ['motec.SPEED', 'motec.GEAR', 'motec.RPMS', 'motec.THROTTLE', 'motec.BRAKE']
ENGINEER = DRIVE + ['motec.STEERANGLE', 'motec.G_LON', 'motec.G_LAT'] + [f'motec.TYRE_PRESS_{w}' for w in ('LF', 'RF', 'LR', 'RR')] + [
    f'motec.{z}_SURF_TEMP_{w}' for w in ('LF', 'RF', 'LR', 'RR') for z in 'LCR'] + [f'motec.SUS_TRAVEL_{w}' for w in ('LF', 'RF', 'LR', 'RR')]
TICK = os.sysconf('SC_CLK_TCK') if hasattr(os, 'sysconf') else 100


def ws_connect(addr, rcvbuf=None):
    host, port = addr.rsplit(':', 1)
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    if rcvbuf:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, rcvbuf)
    s.settimeout(10)
    s.connect((host, int(port)))
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall((f'GET /api/v1/stream HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nUpgrade: websocket\r\n'
               f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n').encode())
    r = b''
    while b'\r\n\r\n' not in r:
        c = s.recv(1)
        if not c:
            raise RuntimeError('closed during upgrade')
        r += c
    if not r.startswith(b'HTTP/1.1 101'):
        raise RuntimeError(r.split(b'\r\n')[0].decode())
    return s


def send_text(s, obj):
    data = json.dumps(obj).encode()
    mask = os.urandom(4)
    hdr = bytearray([0x81])
    if len(data) < 126:
        hdr.append(0x80 | len(data))
    else:
        hdr.append(0x80 | 126)
        hdr += struct.pack('>H', len(data))
    s.sendall(bytes(hdr) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


def recv_exact(s, n):
    out = bytearray()
    while len(out) < n:
        c = s.recv(n - len(out))
        if not c:
            raise EOFError
        out += c
    return bytes(out)


def recv_frame(s):
    b0, b1 = recv_exact(s, 2)
    n = b1 & 0x7F
    if n == 126:
        n = struct.unpack('>H', recv_exact(s, 2))[0]
    elif n == 127:
        n = struct.unpack('>Q', recv_exact(s, 8))[0]
    return b0 & 0x0F, recv_exact(s, n), 2 + n


def pct(xs, p):
    if not xs:
        return None
    s = sorted(xs)
    return s[min(len(s) - 1, int(p * (len(s) - 1)))]


class Client(threading.Thread):
    def __init__(self, addr, channels, rate, stop, comparison=False, positions=None):
        super().__init__(daemon=True)
        self.addr, self.channels, self.rate, self.stop = addr, channels, rate, stop
        self.comparison = comparison
        # track-1 positions: requested rate (10/20) or None
        self.positions = positions
        self.pos_arrivals, self.pos_bytes, self.pos_sizes, self.pos_vehicles = [], 0, [], 0
        self.cmp_frames, self.cmp_bytes, self.cmp_texts, self.cmp_corrections, self.cmp_state = 0, 0, 0, 0, None
        self.arrivals, self.gaps, self.bytes, self.lat_flush, self.lat_ingest = [], 0, 0, [], []
        self.offsets, self.pings, self.close_code, self.error = [], {}, None, None
        self.last_seq = None
        self.decimated = 0
        # CR-014: bytes per wall-clock second (total and comparison), each
        # correction (bytes, points, slot, revision) and ordering checks
        self.sec_bytes, self.sec_cmp = {}, {}
        self.corr = []
        self.rev = {}
        self.order_errors = 0
        self.t_base = None

    def run(self):
        try:
            s = ws_connect(self.addr)
            v2 = self.comparison or self.positions
            hello = {'type': 'hello', 'protocols': [2, 1] if v2 else [1], 'rate_hz': self.rate, 'channels': self.channels}
            if self.comparison:
                hello['comparison'] = True
            if self.positions:
                hello['positions'] = True
                hello['positions_hz'] = self.positions
            send_text(s, hello)
            s.settimeout(1)
            next_ping = 0.0
            while not self.stop.is_set():
                now = time.monotonic()
                if now >= next_ping:
                    nonce = int.from_bytes(os.urandom(4), 'little')
                    self.pings[nonce] = now
                    send_text(s, {'type': 'ping', 'nonce': nonce})
                    next_ping = now + 1.0
                try:
                    op, p, n = recv_frame(s)
                except socket.timeout:
                    continue
                t = time.monotonic()
                self.bytes += n
                k = int(t - self.t_base) if self.t_base is not None else None
                if k is not None:
                    self.sec_bytes[k] = self.sec_bytes.get(k, 0) + n
                    if op == 2 and len(p) >= 2 and p[1] == 2:
                        self.sec_cmp[k] = self.sec_cmp.get(k, 0) + n
                if op == 2 and len(p) >= 2 and p[1] == 3:
                    self.pos_arrivals.append(t)
                    self.pos_bytes += n
                    self.pos_sizes.append(len(p))
                    self.pos_vehicles = p[32] if len(p) > 32 else 0
                elif op == 2 and len(p) >= 2 and p[1] == 2:
                    self.cmp_frames += 1
                    self.cmp_bytes += n
                elif op == 2:
                    seq = struct.unpack_from('<Q', p, 16)[0]
                    flags = struct.unpack_from('<H', p, 2)[0]
                    flush_us, ingest_us = struct.unpack_from('<QQ', p, 32)
                    if flags & 1:
                        self.decimated += 1
                    if self.last_seq is not None and seq > self.last_seq + 1:
                        self.gaps += seq - self.last_seq - 1
                    self.last_seq = seq
                    self.arrivals.append(t)
                    if self.offsets:
                        off = min(self.offsets)[1]  # offset at min RTT
                        self.lat_flush.append((t * 1e6 - (flush_us - off)) / 1000)
                        if ingest_us:
                            self.lat_ingest.append((t * 1e6 - (ingest_us - off)) / 1000)
                elif op == 1:
                    m = json.loads(p)
                    if str(m.get('type', '')).startswith('comparison'):
                        self.cmp_texts += 1
                        self.cmp_bytes += n
                        # JSON keys are sorted by the server: classify by the
                        # parsed type, not by the leading bytes
                        if k is not None:
                            self.sec_cmp[k] = self.sec_cmp.get(k, 0) + n
                        if m['type'] == 'comparison_correction':
                            self.cmp_corrections += 1
                            if self.t_base is not None:
                                key = (m.get('epoch'), m.get('generation'), m.get('slot'))
                                prev = self.rev.get(key)
                                if prev is not None and m.get('revision', 0) <= prev:
                                    self.order_errors += 1
                                self.rev[key] = m.get('revision', 0)
                                self.corr.append({'t': round(t - self.t_base, 2), 'bytes': n, 'points': len(m.get('points', [])), 'slot': m.get('slot'),
                                                  'revision': m.get('revision'), 'span_ns': (m.get('t_to_ns') or 0) - (m.get('t_from_ns') or 0)})
                        if m['type'] == 'comparison_state':
                            self.cmp_state = m.get('status')
                    if m.get('type') == 'pong' and m['nonce'] in self.pings:
                        t0 = self.pings.pop(m['nonce'])
                        rtt = t - t0
                        # server_us - local_us at the midpoint
                        self.offsets.append((rtt, m['server_us'] - ((t0 + t) / 2) * 1e6))
                elif op == 8:
                    self.close_code = struct.unpack('>H', p[:2])[0] if len(p) >= 2 else None
                    return
        except Exception as e:  # noqa: BLE001 - report, do not crash the bench
            self.error = repr(e)


class Slow(threading.Thread):
    """Connects with a tiny receive buffer and never reads after hello."""

    def __init__(self, addr, stop):
        super().__init__(daemon=True)
        self.addr, self.stop, self.error = addr, stop, None

    def run(self):
        try:
            s = ws_connect(self.addr, rcvbuf=2048)
            send_text(s, {'type': 'hello', 'protocols': [1], 'rate_hz': 60, 'channels': None})
            self.stop.wait()
            s.close()
        except Exception as e:  # noqa: BLE001
            self.error = repr(e)


def proc_sample(pid):
    with open(f'/proc/{pid}/stat') as f:
        parts = f.read().rsplit(')', 1)[1].split()
    cpu = (int(parts[11]) + int(parts[12])) / TICK
    rss = 0
    with open(f'/proc/{pid}/status') as f:
        for line in f:
            if line.startswith('VmRSS:'):
                rss = int(line.split()[1]) / 1024
    return cpu, rss


def sample_for(pid, seconds, out):
    c0, _ = proc_sample(pid)
    t0 = time.monotonic()
    last_c, last_t = c0, t0
    while time.monotonic() - t0 < seconds:
        time.sleep(1)
        c, r = proc_sample(pid)
        t = time.monotonic()
        out.append({'t': round(t - t0, 1), 'cpu_pct': round(100 * (c - last_c) / (t - last_t), 2), 'rss_mib': round(r, 1)})
        last_c, last_t = c, t
    c1, _ = proc_sample(pid)
    return 100 * (c1 - c0) / (time.monotonic() - t0)


def rolling(sec, n):
    """Mean, 1 s peak, 5 s peak and seconds above 1 Mbit/s of per-second bytes."""
    xs = [sec.get(k, 0) for k in range(max(1, n))]
    w5 = [sum(xs[i:i + 5]) / 5 for i in range(max(1, len(xs) - 4))]
    mb = lambda b: round(8 * b / 1e6, 3)  # noqa: E731
    return {'mean': mb(sum(xs) / len(xs)), 'peak_1s': mb(max(xs)), 'peak_5s': mb(max(w5)), 'p95_1s': mb(pct(xs, .95)),
            'seconds_above_1mbit': sum(1 for x in xs if 8 * x / 1e6 > 1.0), 'seconds': len(xs)}


def corr_summary(corr, dur):
    if not corr:
        return {'count': 0}
    b = [c['bytes'] for c in corr]
    pts = [c['points'] for c in corr]
    return {'count': len(corr), 'per_min': round(60 * len(corr) / dur, 2), 'bytes_p50': pct(b, .5), 'bytes_p95': pct(b, .95), 'bytes_max': max(b),
            'points_p50': pct(pts, .5), 'points_max': max(pts), 'bytes_total': sum(b)}


def seek_to(addr, code, session, start_s):
    """Pair as operator and seek (with the current epoch) before measuring."""
    import urllib.request
    def req(method, path, body=None, cookie=None, csrf=None):
        h = {'Host': addr, 'Accept': 'application/json'}
        data = None
        if method == 'POST':
            h['Origin'] = f'http://{addr}'
            h['Content-Type'] = 'application/json'
            data = json.dumps(body).encode()
        if cookie:
            h['Cookie'] = cookie
        if csrf:
            h['X-Simtel-CSRF'] = csrf
        r = urllib.request.Request(f'http://{addr}{path}', data=data, headers=h, method=method)
        with urllib.request.urlopen(r, timeout=10) as resp:
            return resp.headers.get('Set-Cookie'), json.loads(resp.read() or b'null')
    sc, j = req('POST', '/api/v1/auth/pair', {'code': code})
    cookie, csrf = sc.split(';', 1)[0], j['csrf']
    for k in range(10):
        _, st = req('GET', '/api/v1/replay/state', cookie=cookie)
        try:
            _, j = req('POST', '/api/v1/replay/commands', {'id': f'start{k}', 'op': 'seek', 'session_id': session, 'epoch': st['epoch'],
                                                          'position_ns': start_s * 1e9}, cookie=cookie, csrf=csrf)
            if j.get('result') != 'rejected':
                return
        except Exception:  # noqa: BLE001 - stale epoch (409): retry
            pass
        time.sleep(0.1)
    raise RuntimeError('seek not accepted')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--bin', required=True)
    ap.add_argument('--store', required=True)
    ap.add_argument('--session', required=True)
    ap.add_argument('--seconds', type=float, default=60)
    ap.add_argument('--clients', type=int, default=3)
    ap.add_argument('--slow', type=int, default=1)
    ap.add_argument('--rate', type=int, default=60)
    ap.add_argument('--speed', type=float, default=1)
    ap.add_argument('--channels', default='drive')
    ap.add_argument('--idle-seconds', type=float, default=0)
    ap.add_argument('--warmup', type=float, default=3)
    ap.add_argument('--json')
    ap.add_argument('--comparison', action='store_true')
    ap.add_argument('--start-s', type=float, default=None, help='seek to this replay time first (operator API)')
    ap.add_argument('--positions', type=int, default=None, help='clients opt in to track-1 positions at this rate (10/20)')
    ap.add_argument('--serve-arg', action='append', default=[], help='extra simtel serve argument (repeatable)')
    a = ap.parse_args()
    chans = {'drive': DRIVE, 'engineer': ENGINEER, 'all': None}[a.channels]

    report = {'host': {'cpus': os.cpu_count(), 'kernel': os.uname().release}, 'params': {k: v for k, v in vars(a).items() if k not in ('store', 'json', 'bin')}}
    if a.idle_seconds:
        p = subprocess.Popen([a.bin, 'serve', '--store', a.store, '--bind', '127.0.0.1:0', '--json'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        p.stdout.readline()
        time.sleep(2)
        idle = []
        cpu = sample_for(p.pid, a.idle_seconds, idle)
        report['idle'] = {'cpu_pct_mean': round(cpu, 3), 'rss_mib_max': max(x['rss_mib'] for x in idle), 'rss_mib_last': idle[-1]['rss_mib']}
        p.terminate()
        p.wait(10)

    extra = (['--browser-control', '--pairing', 'code'] if a.start_s is not None else []) + a.serve_arg
    p = subprocess.Popen([a.bin, 'serve', '--store', a.store, '--bind', '127.0.0.1:0', '--session', a.session, '--autoplay', '--speed', str(a.speed), '--json'] + extra,
                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    hello = json.loads(p.stdout.readline())
    addr = hello['addr']
    if a.start_s is not None:
        seek_to(addr, hello['operator_code'], a.session, a.start_s)
    stop = threading.Event()
    clients = [Client(addr, chans, a.rate, stop, a.comparison, a.positions) for _ in range(a.clients)]
    slows = [Slow(addr, stop) for _ in range(a.slow)]
    for c in clients + slows:
        c.start()
    time.sleep(a.warmup)
    t_meas = time.monotonic()
    for c in clients:  # measure only after warm-up
        c.arrivals.clear(); c.lat_flush.clear(); c.lat_ingest.clear(); c.gaps = 0; c.bytes = 0; c.decimated = 0
        c.cmp_frames = 0; c.cmp_bytes = 0; c.cmp_texts = 0; c.cmp_corrections = 0
        c.pos_arrivals.clear(); c.pos_bytes = 0; c.pos_sizes.clear()
        c.t_base = t_meas
    samples = []
    t0 = time.monotonic()
    cpu = sample_for(p.pid, a.seconds, samples)
    dur = time.monotonic() - t0
    stop.set()
    st = None
    try:
        import urllib.request
        req = urllib.request.Request(f'http://{addr}/api/v1/diagnostics', headers={'Host': addr})
        st = json.loads(urllib.request.urlopen(req, timeout=5).read())
    except Exception as e:  # noqa: BLE001
        st = {'error': repr(e)}
    t_stop = time.monotonic()
    p.terminate()
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
    report['shutdown_s'] = round(time.monotonic() - t_stop, 3)
    report['exit_code'] = p.returncode
    out = []
    for i, c in enumerate(clients):
        iv = [1000 * (b - a_) for a_, b in zip(c.arrivals, c.arrivals[1:])]
        rtt = min(c.offsets)[0] * 1000 if c.offsets else None
        out.append({
            'client': i, 'frames': len(c.arrivals), 'fps': round(len(c.arrivals) / dur, 2), 'fps_ratio': round(len(c.arrivals) / dur / a.rate, 3),
            'interval_ms': {'p50': pct(iv, .5) and round(pct(iv, .5), 2), 'p95': pct(iv, .95) and round(pct(iv, .95), 2), 'max': iv and round(max(iv), 2)},
            'p95_le_2_5_periods': bool(iv) and pct(iv, .95) <= 2.5 * 1000 / a.rate,
            'seq_gaps': c.gaps, 'decimated_frames': c.decimated, 'bytes_per_s': round(c.bytes / dur), 'mbit_per_s': round(8 * c.bytes / dur / 1e6, 3),
            'flush_to_recv_ms': {'p50': pct(c.lat_flush, .5) and round(pct(c.lat_flush, .5), 2), 'p95': pct(c.lat_flush, .95) and round(pct(c.lat_flush, .95), 2)},
            'ingest_to_recv_ms': {'p50': pct(c.lat_ingest, .5) and round(pct(c.lat_ingest, .5), 2), 'p95': pct(c.lat_ingest, .95) and round(pct(c.lat_ingest, .95), 2)},
            'clock_uncertainty_ms': rtt and round(rtt / 2, 3), 'close_code': c.close_code, 'error': c.error,
            'comparison': {'state': c.cmp_state, 'frames_per_s': round(c.cmp_frames / dur, 2), 'messages': c.cmp_texts, 'corrections': c.cmp_corrections,
                           'mbit_per_s': round(8 * c.cmp_bytes / dur / 1e6, 3)} if a.comparison else None,
            'rolling_mbit_per_s': rolling(c.sec_bytes, int(dur)),
            'rolling_comparison_mbit_per_s': rolling(c.sec_cmp, int(dur)),
            'corrections': corr_summary(c.corr, dur),
            'correction_order_errors': c.order_errors,
            'positions': {'frames_per_s': round(len(c.pos_arrivals) / dur, 2), 'mbit_per_s': round(8 * c.pos_bytes / dur / 1e6, 4),
                          'frame_bytes': c.pos_sizes[-1] if c.pos_sizes else None, 'vehicles': c.pos_vehicles,
                          'interval_ms_p95': pct([1000 * (b - a_) for a_, b in zip(c.pos_arrivals, c.pos_arrivals[1:])], .95)} if a.positions else None,
        })
    report['clients'] = out
    report['slow_clients'] = [{'error': s.error} for s in slows]
    report['server'] = {'cpu_pct_mean': round(cpu, 2), 'rss_mib_max': max(x['rss_mib'] for x in samples), 'rss_mib_first': samples[0]['rss_mib'], 'rss_mib_last': samples[-1]['rss_mib'], 'seconds': round(dur, 1)}
    report['diagnostics'] = st
    report['samples'] = samples
    text = json.dumps(report, indent=1)
    if a.json:
        with open(a.json, 'w') as f:
            f.write(text)
    summary = {k: v for k, v in report.items() if k not in ('samples', 'diagnostics')}
    print(json.dumps(summary, indent=1))
    return 0


if __name__ == '__main__':
    sys.exit(main())
