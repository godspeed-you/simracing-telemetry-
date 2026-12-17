#!/usr/bin/env python3
"""Soak harness for `simtel serve` (SPEC-002 §7 soak, S06; stdlib only, Linux).

    python3 scripts/soak-serve.py --bin target/release/simtel --store STORE \
        --session ID [--minutes 30] [--warmup-minutes 5] \
        [--import-ld FILE] [--json OUT] [--url-file PATH]

The server runs on loopback with --browser-control. The harness pairs as
operator and keeps these clients attached for the whole run:
  * two healthy 60 Hz clients,
  * one slow client (tiny receive buffer, never reads).

Every minute a churn client connects, reads for ~10 s, and then drops: it
alternates a clean close with an abrupt socket close.

Every 2 minutes the operator seeks.

Source switching: if --import-ld is given, the harness imports that file
into the store with the CLI while the server is serving (at 2.5 min). From
then on, every 5 minutes it switches to the new session for ~30 s and then
back (select + play + seek to the previous position).

With --comparison (SPEC-003B) the healthy clients negotiate protocol 2
with the comparison stream, and every 3 minutes the operator changes the
shared selection (alternately all --refs and all but the last overlay), so
generations churn while frames and corrections flow.

The server URL is written to --url-file so a browser soak
(scripts/soak-browser.mjs) can attach and do layout edits in parallel.

Server RSS/CPU are sampled every second. Acceptance check: final RSS <=
RSS at warm-up end + max(20 MiB, 15 %). The report contains only counters,
timings and resource numbers: no telemetry values and no file names.
"""
import argparse
import importlib.util
import json
import os
import random
import socket
import subprocess
import sys
import threading
import time
import urllib.request

here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('bench_serve', os.path.join(here, 'bench-serve.py'))
bs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bs)


class Api:
    def __init__(self, addr):
        self.addr, self.cookie, self.csrf = addr, None, None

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
            with urllib.request.urlopen(r, timeout=10) as resp:
                sc = resp.headers.get('Set-Cookie')
                if sc:
                    self.cookie = sc.split(';', 1)[0]
                return resp.status, json.loads(resp.read() or b'null')
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b'null')

    def pair(self, code):
        st, j = self.req('POST', '/api/v1/auth/pair', {'code': code})
        assert st == 200, (st, j)
        self.csrf = j['csrf']

    n = 0

    def cmd(self, op, **kw):
        Api.n += 1
        st, j = self.req('POST', '/api/v1/replay/commands', {'id': f'k{Api.n}', 'op': op, **kw})
        return st, j


class Churn(threading.Thread):
    def __init__(self, addr, abrupt):
        super().__init__(daemon=True)
        self.addr, self.abrupt, self.frames, self.error = addr, abrupt, 0, None

    def run(self):
        try:
            s = bs.ws_connect(self.addr)
            bs.send_text(s, {'type': 'hello', 'protocols': [1], 'rate_hz': 60, 'channels': bs.DRIVE})
            s.settimeout(1)
            t0 = time.monotonic()
            while time.monotonic() - t0 < 10:
                try:
                    op, _, _ = bs.recv_frame(s)
                    if op == 2:
                        self.frames += 1
                except socket.timeout:
                    pass
            if self.abrupt:
                s.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, b'\x01\x00\x00\x00\x00\x00\x00\x00')
            else:
                s.sendall(bytes([0x88, 0x82]) + b'\x00\x00\x00\x00' + b'\x03\xe8')
            s.close()
        except Exception as e:  # noqa: BLE001
            self.error = repr(e)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--bin', required=True)
    ap.add_argument('--store', required=True)
    ap.add_argument('--session', required=True)
    ap.add_argument('--minutes', type=float, default=30)
    ap.add_argument('--warmup-minutes', type=float, default=5)
    ap.add_argument('--import-ld')
    ap.add_argument('--json')
    ap.add_argument('--url-file')
    ap.add_argument('--comparison', action='store_true')
    ap.add_argument('--refs', nargs='*', default=[])
    a = ap.parse_args()
    rnd = random.Random(2002)

    p = subprocess.Popen([a.bin, 'serve', '--store', a.store, '--bind', '127.0.0.1:0', '--browser-control', '--session', a.session,
                          '--autoplay', '--json'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    hello = json.loads(p.stdout.readline())
    addr = hello['addr']
    if a.url_file:
        with open(a.url_file, 'w') as f:
            f.write(f'http://{addr}/\n')
    api = Api(addr)
    api.pair(hello['operator_code'])

    stop = threading.Event()
    healthy = [bs.Client(addr, bs.DRIVE, 60, stop, a.comparison), bs.Client(addr, bs.ENGINEER, 60, stop, a.comparison)]
    slow = bs.Slow(addr, stop)
    for c in healthy + [slow]:
        c.start()

    samples, events, churns = [], [], []
    t0 = time.monotonic()
    c_prev, _ = bs.proc_sample(p.pid)
    tp = t0
    end = t0 + a.minutes * 60
    next_churn, next_seek, next_switch = t0 + 60, t0 + 120, t0 + 300
    next_sel, sel_round = t0 + 180, 0
    import_at = t0 + 150 if a.import_ld else None
    other = None
    total_cpu0 = c_prev

    def ev(kind, **kw):
        events.append({'t_s': round(time.monotonic() - t0, 1), 'event': kind, **kw})

    def session_len():
        st, j = api.req('GET', f'/api/v1/sessions/{cur_session}')
        return int(j.get('duration_ns') or j.get('session', {}).get('duration_ns') or 0) if st == 200 else 0

    cur_session = a.session
    dur_ns = session_len()
    while time.monotonic() < end:
        time.sleep(1)
        now = time.monotonic()
        c, r = bs.proc_sample(p.pid)
        samples.append({'t': round(now - t0, 1), 'cpu_pct': round(100 * (c - c_prev) / (now - tp), 2), 'rss_mib': round(r, 1)})
        c_prev, tp = c, now
        if p.poll() is not None:
            ev('server_exited', code=p.returncode)
            break
        # A churn client lives 10 s: none is started in the last 15 s, so
        # none can still be connected when the server is stopped.
        if now >= next_churn and now + 15 < end:
            ch = Churn(addr, abrupt=len(churns) % 2 == 1)
            ch.start()
            churns.append(ch)
            next_churn += 60
        if a.comparison and a.refs and now >= next_sel:
            refs = a.refs if sel_round % 2 == 0 else a.refs[:-1]
            sc, rj = api.req('POST', '/api/v2/comparison', {'references': refs})
            ev('selection', status=sc, refs=len(refs))
            sel_round += 1
            next_sel += 180
        if now >= next_seek:
            st, j = api.req('GET', '/api/v1/replay/state')
            ep = j.get('epoch')
            dur = dur_ns or 600_000_000_000
            pos = rnd.randrange(0, max(1, dur - 120_000_000_000))
            sc, rj = api.cmd('seek', session_id=cur_session, epoch=ep, position_ns=pos)
            ev('seek', status=sc, result=rj.get('result') if isinstance(rj, dict) else None)
            if j.get('lifecycle') != 'playing':
                api.cmd('play', session_id=cur_session)
            next_seek += 120
        if import_at and now >= import_at:
            import_at = None
            ti = time.monotonic()
            res = subprocess.run([a.bin, 'import', a.import_ld, '--store', a.store, '--json'], capture_output=True, text=True, timeout=600)
            ok = res.returncode == 0
            if ok:
                try:
                    other = json.loads(res.stdout)['session_id'] if 'session_id' in res.stdout else None
                except Exception:  # noqa: BLE001
                    other = None
            st, j = api.req('GET', '/api/v1/sessions?limit=200')
            if other is None and st == 200:
                ids = [x['id'] for x in j['items']]
                other = next((x for x in ids if x != a.session), None)
            ev('cli_import_while_serving', exit_code=res.returncode, seconds=round(time.monotonic() - ti, 1), catalog_total=j.get('total') if st == 200 else None,
               second_session_found=other is not None)
        if other and now >= next_switch:
            st, j = api.req('GET', '/api/v1/replay/state')
            back_pos = j.get('position_ns', 0)
            s1, _ = api.cmd('select', session_id=other)
            s2, _ = api.cmd('play', session_id=other)
            ev('switch_to_second', select=s1, play=s2)
            time.sleep(30)
            s3, _ = api.cmd('select', session_id=a.session)
            s4, rj = api.cmd('play', session_id=a.session)
            ep = rj.get('state', {}).get('epoch') if isinstance(rj, dict) else None
            s5, _ = api.cmd('seek', session_id=a.session, epoch=ep, position_ns=back_pos)
            ev('switch_back', select=s3, play=s4, seek=s5)
            next_switch += 300

    elapsed = time.monotonic() - t0
    c_end, _ = bs.proc_sample(p.pid)
    st, diag = api.req('GET', '/api/v1/diagnostics')
    for ch in churns:
        ch.join(15)
    stop.set()
    t_stop = time.monotonic()
    p.terminate()
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
    shutdown_s = time.monotonic() - t_stop

    warm = [s for s in samples if s['t'] <= a.warmup_minutes * 60]
    warm_rss = warm[-1]['rss_mib'] if warm else samples[0]['rss_mib']
    final_rss = samples[-1]['rss_mib']
    limit = warm_rss + max(20.0, 0.15 * warm_rss)
    post = [s['rss_mib'] for s in samples if s['t'] > a.warmup_minutes * 60]
    report = {
        'host': {'cpus': os.cpu_count(), 'kernel': os.uname().release},
        'minutes': round(elapsed / 60, 2),
        'rss_mib': {'start': samples[0]['rss_mib'], 'warmup_end': warm_rss, 'final': final_rss, 'max_after_warmup': max(post) if post else None,
                    'limit': round(limit, 1), 'within_limit': final_rss <= limit},
        'cpu_pct_mean': round(100 * (c_end - total_cpu0) / elapsed, 2),
        'healthy_clients': [{'frames': len(c.arrivals), 'fps': round(len(c.arrivals) / elapsed, 2), 'error': c.error, 'close_code': c.close_code,
                             'comparison': {'frames': c.cmp_frames, 'messages': c.cmp_texts, 'corrections': c.cmp_corrections, 'state': c.cmp_state} if a.comparison else None}
                            for c in healthy],
        'slow_client_error': slow.error,
        'churn_clients': {'count': len(churns), 'errors': sum(1 for c in churns if c.error), 'error_list': [c.error for c in churns if c.error], 'min_frames': min((c.frames for c in churns), default=None)},
        'events': events,
        'diagnostics': diag,
        'shutdown_s': round(shutdown_s, 3),
        'exit_code': p.returncode,
    }
    text = json.dumps({**report, 'samples': samples}, indent=1)
    if a.json:
        with open(a.json, 'w') as f:
            f.write(text)
    print(json.dumps({k: v for k, v in report.items() if k not in ('diagnostics',)}, indent=1))
    return 0


if __name__ == '__main__':
    sys.exit(main())
