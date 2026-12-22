#!/usr/bin/env python3
"""Resource and cadence measurement of the live source on the SYNTHETIC game.

    python3 scripts/bench-live.py --bin target/release/simtel [--seconds 30] [--json out.json]

Runs `simtel serve --source acevo --acevo-synthetic ...` in six
configurations (waiting, acquisition, + recording, + 1 client, + 3 clients,
recording + 3 clients) and reports CPU, RSS, tick intervals, unique
observation rate, queue use, recorder throughput, client frame cadence and
bandwidth, and the shutdown time. Stdlib only; Linux (/proc).

The synthetic producer runs inside the measured process (a 1 kHz thread
that writes three regions), so CPU is an upper bound for the reader. These
numbers describe this machine and the synthetic game: they are not Windows
measurements and say nothing about the real game or its frame rate.
"""
import argparse
import base64
import json
import os
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

TICK = os.sysconf('SC_CLK_TCK')
PAGE = os.sysconf('SC_PAGE_SIZE')


def proc_cpu_rss(pid):
    with open(f'/proc/{pid}/stat') as f:
        p = f.read().rsplit(')', 1)[1].split()
    return (int(p[11]) + int(p[12])) / TICK, int(p[21]) * PAGE


class Client(threading.Thread):
    """Protocol 1 WebSocket client that counts frames and bytes."""

    def __init__(self, addr):
        super().__init__(daemon=True)
        self.addr, self.frames, self.bytes, self.times, self.stop = addr, 0, 0, [], False

    def run(self):
        host, port = self.addr.rsplit(':', 1)
        s = socket.create_connection((host, int(port)), timeout=10)
        key = base64.b64encode(os.urandom(16)).decode()
        s.sendall((f'GET /api/v1/stream HTTP/1.1\r\nHost: {self.addr}\r\nOrigin: http://{self.addr}\r\n'
                   f'Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
                   'Sec-WebSocket-Version: 13\r\n\r\n').encode())
        buf = b''
        while b'\r\n\r\n' not in buf:
            buf += s.recv(1)
        hello = json.dumps({'type': 'hello', 'protocols': [1], 'rate_hz': 60, 'channels': None}).encode()
        mask = os.urandom(4)
        s.sendall(bytes([0x81, 0x80 | len(hello)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(hello)))
        s.settimeout(2)

        def exact(n):
            out = b''
            while len(out) < n:
                c = s.recv(n - len(out))
                if not c:
                    raise RuntimeError('closed')
                out += c
            return out

        try:
            while not self.stop:
                b0, b1 = exact(2)
                n = b1 & 0x7F
                if n == 126:
                    n = struct.unpack('>H', exact(2))[0]
                elif n == 127:
                    n = struct.unpack('>Q', exact(8))[0]
                payload = exact(n)
                self.bytes += n + 2
                if b0 & 0x0F == 2 and len(payload) > 48:
                    self.frames += 1
                    self.times.append(time.monotonic())
        except (OSError, RuntimeError):
            pass
        s.close()


def pct(v, p):
    v = sorted(v)
    return v[min(len(v) - 1, round((len(v) - 1) * p))] if v else None


def run(binary, name, seconds, script, record, clients):
    work = tempfile.mkdtemp(prefix='simtel-bench-live-')
    args = [binary, 'serve', '--store', os.path.join(work, 'store'), '--bind', '127.0.0.1:0', '--json',
            '--source', 'acevo', '--acevo-synthetic', script]
    if record:
        args += ['--record', os.path.join(work, 'rec')]
    p = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    addr = json.loads(p.stdout.readline())['addr']
    time.sleep(3)  # connect, warm up
    cs = [Client(addr) for _ in range(clients)]
    for c in cs:
        c.start()
    time.sleep(2)
    for c in cs:
        c.frames, c.bytes, c.times = 0, 0, []
    cpu0, _ = proc_cpu_rss(p.pid)
    t0 = time.monotonic()
    rss = []
    while time.monotonic() - t0 < seconds:
        time.sleep(0.5)
        rss.append(proc_cpu_rss(p.pid)[1])
    wall = time.monotonic() - t0
    cpu1, _ = proc_cpu_rss(p.pid)
    with urllib.request.urlopen(f'http://{addr}/api/v1/diagnostics', timeout=5) as r:
        d = json.load(r)
    per_client = []
    for c in cs:
        gaps = [(b - a) * 1000 for a, b in zip(c.times, c.times[1:])]
        per_client.append({'frames_per_s': round(c.frames / wall, 2), 'interval_ms_p50': pct(gaps, 0.5) and round(pct(gaps, 0.5), 2),
                           'interval_ms_p95': pct(gaps, 0.95) and round(pct(gaps, 0.95), 2),
                           'interval_ms_p99': pct(gaps, 0.99) and round(pct(gaps, 0.99), 2),
                           'mbit_per_s': round(c.bytes * 8 / wall / 1e6, 3)})
        c.stop = True
    ts = time.monotonic()
    p.send_signal(signal.SIGINT)
    code = p.wait(timeout=20)
    shutdown = time.monotonic() - ts
    live = d['live']
    acq, dec, rec = live['acquisition'], live['decode'], live.get('recording')
    elapsed = acq['ticks'] / max(1, live['requested_hz'])
    return {
        'config': name, 'seconds': round(wall, 1), 'clients': clients, 'recording': bool(record),
        'cpu_percent_of_one_core': round(100 * (cpu1 - cpu0) / wall, 2),
        'rss_mib_max': round(max(rss) / 2**20, 1), 'rss_mib_first': round(rss[0] / 2**20, 1), 'rss_mib_last': round(rss[-1] / 2**20, 1),
        'state': live['state'], 'requested_hz': live['requested_hz'], 'tick_interval_us': acq['tick_interval'],
        'overruns': acq['overruns'], 'max_late_ms': round(acq['max_late_ns'] / 1e6, 2),
        'unique_physics_per_s': round(dec['unique'][0] / elapsed, 1) if elapsed else None,
        'skipped_producer_updates': dec['skipped_updates'], 'samples': dec['samples'],
        'event_queue_dropped_samples': live['event_queue']['dropped_samples'],
        'recorder': rec and {'bytes_per_s': round(rec['bytes'] / elapsed), 'lost_observations': rec['lost_observations'],
                             'queue_high_water': rec['queue_high_water'], 'status': rec['status']},
        'hub': {'samples_in': d['samples_in'], 'slow_disconnects': d['slow_disconnects'], 'write_timeouts': d['write_timeouts']},
        'per_client': per_client, 'shutdown_s': round(shutdown, 3), 'exit_code': code,
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--bin', required=True)
    ap.add_argument('--seconds', type=int, default=30)
    ap.add_argument('--json')
    a = ap.parse_args()
    configs = [('waiting', 'start=86000', False, 0), ('acquisition', 'start=0', False, 0), ('acquisition+recording', 'start=0', True, 0),
               ('acquisition+1client', 'start=0', False, 1), ('acquisition+3clients', 'start=0', False, 3),
               ('recording+3clients', 'start=0', True, 3)]
    out = []
    for name, script, record, clients in configs:
        r = run(a.bin, name, a.seconds, script, record, clients)
        out.append(r)
        print(json.dumps(r), flush=True)
    if a.json:
        with open(a.json, 'w') as f:
            json.dump({'note': 'SYNTHETIC game, producer inside the measured process; not Windows, not the real game', 'runs': out}, f, indent=1)
    bad = [r['config'] for r in out if r['exit_code'] != 0 or r['event_queue_dropped_samples'] or (r['recorder'] and r['recorder']['lost_observations'])]
    if bad:
        print('bench-live: FAIL', bad)
        return 1
    print('bench-live: done')
    return 0


if __name__ == '__main__':
    sys.exit(main())
