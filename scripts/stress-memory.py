#!/usr/bin/env python3
"""Bounded memory and reload stress of `simtel serve` on SYNTHETIC data
(SPEC-003B CR-015). Runs on Windows (CI) and Linux.

    python3 scripts/stress-memory.py --bin target/release/simtel [--cycles 120] [--json OUT]

It builds a throwaway store from `simtel synth-ld` (two synthetic multi-lap
sessions on the synthetic circuit, the synthetic track geometry, four or
more references), starts the server at 10x with the comparison, synthetic
positions and a 20-vehicle synthetic field, and repeats per cycle:

  * a reference selection change (alternating 4 references, 3, and 4 other
    ones: reference preparation and replacement, four-reference
    comparisons, prefix rebuilds) followed at once by a seek (the running
    rebuild is cancelled), then two more seeks;
  * every 5th cycle a switch to the other session and back;
  * a WebSocket client that opts in to comparison and positions, reads for
    about a second and disconnects (alternately clean and abrupt).

Memory is sampled every 0.5 s from outside the process: Windows working
set, peak working set and private bytes (GetProcessMemoryInfo); Linux RSS,
peak RSS (VmHWM) and anonymous RSS. Reported: start, end of warm-up (20 %
of the cycles), after all reloads, after a 5 s idle period, shutdown time.
Acceptance (same rule as the 30-minute soak): memory after the reloads
<= warm-up + max(20 MiB, 15 %). The report contains counters and resource
numbers only.
"""
import argparse
import base64
import json
import os
import random
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

WIN = sys.platform.startswith('win')


# ------------------------------------------------------------ process memory

def mem_sample(pid):
    """(resident MiB, peak resident MiB, private MiB) of `pid`."""
    if WIN:
        import ctypes
        from ctypes import wintypes

        class PMC(ctypes.Structure):
            _fields_ = [('cb', wintypes.DWORD), ('PageFaultCount', wintypes.DWORD),
                        ('PeakWorkingSetSize', ctypes.c_size_t), ('WorkingSetSize', ctypes.c_size_t),
                        ('QuotaPeakPagedPoolUsage', ctypes.c_size_t), ('QuotaPagedPoolUsage', ctypes.c_size_t),
                        ('QuotaPeakNonPagedPoolUsage', ctypes.c_size_t), ('QuotaNonPagedPoolUsage', ctypes.c_size_t),
                        ('PagefileUsage', ctypes.c_size_t), ('PeakPagefileUsage', ctypes.c_size_t),
                        ('PrivateUsage', ctypes.c_size_t)]
        k32 = ctypes.WinDLL('kernel32', use_last_error=True)
        psapi = ctypes.WinDLL('psapi', use_last_error=True)
        k32.OpenProcess.restype = wintypes.HANDLE
        h = k32.OpenProcess(0x0400 | 0x0010, False, pid)  # QUERY_INFORMATION | VM_READ
        if not h:
            return None
        try:
            c = PMC()
            c.cb = ctypes.sizeof(PMC)
            if not psapi.GetProcessMemoryInfo(h, ctypes.byref(c), c.cb):
                return None
            mib = 1024 * 1024
            return (c.WorkingSetSize / mib, c.PeakWorkingSetSize / mib, c.PrivateUsage / mib)
        finally:
            k32.CloseHandle(h)
    vals = {}
    try:
        with open(f'/proc/{pid}/status') as f:
            for line in f:
                k = line.split(':', 1)[0]
                if k in ('VmRSS', 'VmHWM', 'RssAnon'):
                    vals[k] = int(line.split()[1]) / 1024
    except OSError:
        return None
    return (vals.get('VmRSS', 0.0), vals.get('VmHWM', 0.0), vals.get('RssAnon', 0.0))


# ------------------------------------------------------------ HTTP / WS

class Api:
    def __init__(self, addr):
        self.addr, self.cookie, self.csrf, self.n = addr, None, None, 0

    def req(self, method, path, body=None):
        h = {'Host': self.addr, 'Accept': 'application/json'}
        data = None
        if method == 'POST':
            h['Origin'] = f'http://{self.addr}'
            h['Content-Type'] = 'application/json'
            data = json.dumps(body or {}).encode()
            if self.csrf:
                h['X-Simtel-CSRF'] = self.csrf
        if self.cookie:
            h['Cookie'] = self.cookie
        r = urllib.request.Request(f'http://{self.addr}{path}', data=data, headers=h, method=method)
        try:
            with urllib.request.urlopen(r, timeout=30) as resp:
                sc = resp.headers.get('Set-Cookie')
                if sc:
                    self.cookie = sc.split(';', 1)[0]
                return resp.status, json.loads(resp.read() or b'null')
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b'null')

    def cmd(self, op, **kw):
        self.n += 1
        return self.req('POST', '/api/v1/replay/commands', {'id': f'k{self.n}', 'op': op, **kw})

    def cmd_epoch(self, op, **kw):
        """A command with the current epoch (retried on stale_epoch)."""
        for _ in range(10):
            _, st = self.req('GET', '/api/v1/replay/state')
            sc, j = self.cmd(op, epoch=st.get('epoch'), **kw)
            if not (sc == 409 and isinstance(j, dict) and j.get('reason') == 'stale_epoch'):
                return sc, j
            time.sleep(0.05)
        return sc, j


def ws_connect(addr):
    host, port = addr.rsplit(':', 1)
    s = socket.create_connection((host, int(port)), timeout=10)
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
    return b0 & 0x0F, recv_exact(s, n)


def ws_client(addr, seconds, abrupt, stats):
    """One reconnecting client: v2, comparison and positions."""
    try:
        s = ws_connect(addr)
        send_text(s, {'type': 'hello', 'protocols': [2], 'rate_hz': 60, 'channels': ['motec.SPEED', 'motec.THROTTLE'],
                      'comparison': True, 'positions': True})
        s.settimeout(0.5)
        t0 = time.monotonic()
        while time.monotonic() - t0 < seconds:
            try:
                op, payload = recv_frame(s)
            except socket.timeout:
                continue
            if op == 2 and len(payload) > 1:
                stats['binary'][payload[1]] = stats['binary'].get(payload[1], 0) + 1
            elif op == 8:
                stats['closed_by_server'] += 1
                break
        if abrupt:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
        else:
            s.sendall(bytes([0x88, 0x82]) + b'\x00\x00\x00\x00' + b'\x03\xe8')
        s.close()
        stats['clients'] += 1
    except Exception as e:  # noqa: BLE001
        stats['client_errors'].append(repr(e)[:120])


# ------------------------------------------------------------ fixture

def run(bin_, args):
    return subprocess.run([bin_] + args, check=True, capture_output=True, text=True).stdout


def build_store(bin_, d):
    store = os.path.join(d, 'store')
    folder = os.path.join(d, 'in', 'Synthetic GT', 'Synthetic Circuit')
    os.makedirs(folder)
    geo = os.path.join(d, 'geometry.json')
    ids = []
    for profile, name in (('laps', 'a'), ('laps-alt', 'b')):
        ld = os.path.join(folder, f'{name}.ld')
        a = ['synth-ld', '--profile', profile, '--out', ld]
        if profile == 'laps':
            a += ['--geometry-out', geo]
        run(bin_, a)
        ids.append(json.loads(run(bin_, ['import', ld, '--store', store, '--layout-from-folder', '--json']))['session_id'])
    run(bin_, ['track', 'import', geo, '--store', store])
    iv = json.loads(run(bin_, ['intervals', '--store', store, '--json']))
    refs = []
    for s in iv:
        for i in [i for i in s['intervals'] if i['class'] == 'consistent'][:3]:
            out = run(bin_, ['reference', 'create', s['session'], i['key'], '--label', f'r{len(refs)}', '--store', store])
            refs.append(out.split('reference ', 1)[1].split()[0])
    return store, ids, refs


# ------------------------------------------------------------ main

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--bin', required=True)
    ap.add_argument('--cycles', type=int, default=120)
    ap.add_argument('--json')
    a = ap.parse_args()
    rnd = random.Random(7)
    d = tempfile.mkdtemp(prefix='simtel-stress-')
    t_build = time.monotonic()
    store, ids, refs = build_store(a.bin, d)
    build_s = time.monotonic() - t_build
    assert len(refs) >= 5, refs
    sets = [refs[:4], refs[:3], refs[-4:]]
    p = subprocess.Popen([a.bin, 'serve', '--store', store, '--bind', '127.0.0.1:0', '--browser-control', '--pairing', 'code',
                          '--session', ids[0], '--autoplay', '--speed', '10', '--synthetic-field', '20', '--json'],
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    hello = json.loads(p.stdout.readline())
    addr = hello['addr']
    api = Api(addr)
    sc, j = api.req('POST', '/api/v1/auth/pair', {'code': hello['operator_code']})
    assert sc == 200, (sc, j)
    api.csrf = j['csrf']
    samples = []
    stop = threading.Event()
    t0 = time.monotonic()

    def sampler():
        while not stop.is_set():
            m = mem_sample(p.pid)
            if m:
                samples.append({'t': round(time.monotonic() - t0, 1), 'rss_mib': round(m[0], 1), 'peak_mib': round(m[1], 1), 'private_mib': round(m[2], 1)})
            time.sleep(0.5)

    th = threading.Thread(target=sampler, daemon=True)
    th.start()
    stats = {'clients': 0, 'client_errors': [], 'closed_by_server': 0, 'binary': {}}
    counts = {'selections': 0, 'selections_busy': 0, 'seeks': 0, 'switches': 0}
    marks = {}
    dur = 380e9
    cur = ids[0]
    warm_cycle = max(1, a.cycles // 5)
    for c in range(a.cycles):
        sc, j = api.req('POST', '/api/v2/comparison', {'references': sets[c % 3]})
        counts['selections'] += 1
        if sc != 200:
            counts['selections_busy'] += 1
        for _ in range(3):  # the first cancels the rebuild of the selection change
            sc, j = api.cmd_epoch('seek', session_id=cur, position_ns=float(rnd.randrange(0, int(dur))))
            counts['seeks'] += 1
        if c % 5 == 4:
            for target in (ids[1], ids[0]):
                api.cmd('select', session_id=target)
                api.cmd_epoch('play', session_id=target)
            counts['switches'] += 1
        ws_client(addr, 1.0, c % 2 == 1, stats)
        if c == warm_cycle - 1:
            time.sleep(1)
            marks['warmup_end'] = samples[-1] if samples else None
    time.sleep(1)
    marks['after_reloads'] = samples[-1] if samples else None
    # cancellation and idle: pause, let the worker settle
    api.cmd_epoch('pause', session_id=cur)
    time.sleep(5)
    marks['after_idle'] = samples[-1] if samples else None
    st, diag = api.req('GET', '/api/v1/diagnostics')
    stop.set()
    th.join()
    ts = time.monotonic()
    p.terminate()
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
    shutdown_s = time.monotonic() - ts
    warm = marks['warmup_end']['rss_mib']
    limit = warm + max(20.0, 0.15 * warm)
    after = marks['after_reloads']['rss_mib']
    post = [s['rss_mib'] for s in samples if s['t'] > marks['warmup_end']['t']]
    rep = {
        'platform': sys.platform,
        'cycles': a.cycles,
        'store_build_s': round(build_s, 1),
        'run_s': round(time.monotonic() - t0, 1),
        'references': len(refs),
        'counts': counts,
        'clients': {k: v for k, v in stats.items() if k != 'binary'},
        'binary_frames_by_type': stats['binary'],
        'memory_mib': {
            'metric': 'working set / peak working set / private bytes' if WIN else 'RSS / VmHWM / RssAnon',
            'start': samples[0],
            'warmup_end': marks['warmup_end'],
            'after_reloads': marks['after_reloads'],
            'after_idle': marks['after_idle'],
            'max_after_warmup': max(post) if post else None,
            'limit': round(limit, 1),
            'within_limit': after <= limit,
        },
        'comparison_worker': (diag or {}).get('comparison', {}).get('worker'),
        'allocator': (diag or {}).get('allocator'),
        'track': (diag or {}).get('track'),
        'shutdown_s': round(shutdown_s, 3),
        'exit_code': p.returncode,
        'samples': samples,
    }
    out = json.dumps(rep, indent=1)
    if a.json:
        with open(a.json, 'w') as f:
            f.write(out)
    summary = {k: v for k, v in rep.items() if k != 'samples'}
    print(json.dumps(summary, indent=1))
    ok = rep['memory_mib']['within_limit'] and not stats['client_errors'] and shutdown_s <= 5
    print('stress-memory:', 'PASS' if ok else 'FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())
