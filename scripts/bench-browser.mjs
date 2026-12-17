#!/usr/bin/env node
// SPEC-002 browser render benchmark (headless Chromium via Playwright).
//
// Starts `simtel serve` on a store, opens the dashboard at one viewport with a
// chosen preset, lets the replay run, and records:
//   * an independent requestAnimationFrame interval trace (all frames),
//   * the app's own counters (frames received, sequence gaps, long frames,
//     ingest→render latency window) via the benchmark hook.
//
// Output is measurement data only (no channel values, no file names). Keep the
// JSON outside the repository when the store is private.
//
// Usage (from repo root):
//   node scripts/bench-browser.mjs --bin target/release/simtel --store DIR \
//     --session ID --profile preset-drive --width 1280 --height 800 \
//     --seconds 60 [--warmup 5] [--rate 60] [--json out.json]
//
// Limitations: headless rendering has no real display, compositor or vsync
// coupling; results indicate main-thread cost, not panel-level smoothness.

import { spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(join(here, '..', 'web', 'package.json'));
const { chromium } = require('playwright');

function args() {
  const a = process.argv.slice(2);
  const o = { warmup: 5, seconds: 60, rate: 60, width: 1280, height: 800, dpr: 1, profile: 'preset-drive', speed: 1, pages: 1, field: 0 };
  for (let i = 0; i < a.length; i += 2) {
    const k = a[i].replace(/^--/, '');
    const v = a[i + 1];
    o[k] = ['warmup', 'seconds', 'rate', 'width', 'height', 'dpr', 'speed', 'start-s', 'pages', 'field'].includes(k) ? Number(v) : v;
  }
  for (const k of ['bin', 'store', 'session']) if (!o[k]) throw new Error(`--${k} required`);
  return o;
}

function pct(xs, p) {
  if (!xs.length) return null;
  const s = [...xs].sort((x, y) => x - y);
  return s[Math.min(s.length - 1, Math.floor(p * s.length))];
}

async function startServer(o) {
  const proc = spawn(
    o.bin,
    ['serve', '--store', o.store, '--bind', '127.0.0.1:0', '--json', '--session', o.session, '--autoplay', '--speed', String(o.speed)].concat(
      o['start-s'] !== undefined ? ['--browser-control', '--pairing', 'code'] : [],
      o.field ? ['--synthetic-field', String(o.field)] : [],
    ),
    { stdio: ['ignore', 'pipe', 'inherit'] },
  );
  const rl = createInterface({ input: proc.stdout });
  const line = await new Promise((res, rej) => {
    const t = setTimeout(() => rej(new Error('server did not start')), 15000);
    rl.once('line', (l) => {
      clearTimeout(t);
      res(l);
    });
    proc.once('exit', (c) => rej(new Error(`server exited ${c}`)));
  });
  const j = JSON.parse(line);
  const url = `http://127.0.0.1:${j.addr.split(':').pop()}/`;
  if (o['start-s'] !== undefined) await seekTo(url, j.operator_code, o.session, o['start-s']);
  return { proc, url };
}

/** Pair as operator and seek before measuring (CR-014: a complete interval). */
async function seekTo(url, code, session, startS) {
  const origin = url.slice(0, -1);
  const h = { 'content-type': 'application/json', origin };
  const pr = await fetch(`${url}api/v1/auth/pair`, { method: 'POST', headers: h, body: JSON.stringify({ code }) });
  const cookie = pr.headers.get('set-cookie').split(';')[0];
  const { csrf } = await pr.json();
  for (let k = 0; k < 10; k++) {
    const st = await (await fetch(`${url}api/v1/replay/state`, { headers: { cookie } })).json();
    const r = await fetch(`${url}api/v1/replay/commands`, {
      method: 'POST',
      headers: { ...h, cookie, 'x-simtel-csrf': csrf },
      body: JSON.stringify({ id: `start${k}`, op: 'seek', session_id: session, epoch: st.epoch, position_ns: startS * 1e9 }),
    });
    if (r.status === 200) return;
    await new Promise((res) => setTimeout(res, 100));
  }
  throw new Error('seek not accepted');
}

async function main() {
  const o = args();
  const srv = await startServer(o);
  const browser = await chromium.launch({ args: ['--enable-precise-memory-info'] });
  let result;
  try {
    const ctx = await browser.newContext({ viewport: { width: o.width, height: o.height }, deviceScaleFactor: o.dpr });
    await ctx.addInitScript(
      ([profile, rate]) => {
        localStorage.setItem('simtel.active.v1', profile);
        localStorage.setItem('simtel.prefs.v1', JSON.stringify({ rateHz: rate }));
      },
      [o.profile, o.rate],
    );
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(String(e)));
    await page.goto(srv.url);
    await page.waitForFunction(() => globalThis.__simtel?.tel?.conn === 'live', null, { timeout: 15000 });
    // further browser clients on the same server, rendering concurrently
    const extras = [];
    for (let k = 1; k < o.pages; k++) {
      const c2 = await browser.newContext({ viewport: { width: o.width, height: o.height }, deviceScaleFactor: o.dpr });
      await c2.addInitScript(
        ([profile, rate]) => {
          localStorage.setItem('simtel.active.v1', profile);
          localStorage.setItem('simtel.prefs.v1', JSON.stringify({ rateHz: rate }));
        },
        [o.profile, o.rate],
      );
      const p2 = await c2.newPage();
      p2.on('pageerror', (e) => errors.push(String(e)));
      await p2.goto(srv.url);
      await p2.waitForFunction(() => globalThis.__simtel?.tel?.conn === 'live', null, { timeout: 15000 });
      extras.push(p2);
    }
    const extraBefore = await Promise.all(extras.map((p2) => p2.evaluate(() => globalThis.__simtel.tel.benchmarkSnapshot())));
    await page.waitForTimeout(o.warmup * 1000);
    const before = await page.evaluate(() => globalThis.__simtel.tel.benchmarkSnapshot());
    const raf = await page.evaluate(
      (ms) =>
        new Promise((res) => {
          const iv = [];
          let last = 0;
          const end = performance.now() + ms;
          const f = (t) => {
            if (last) iv.push(t - last);
            last = t;
            if (t < end) requestAnimationFrame(f);
            else res(iv);
          };
          requestAnimationFrame(f);
        }),
      o.seconds * 1000,
    );
    const after = await page.evaluate(() => globalThis.__simtel.tel.benchmarkSnapshot());
    const extraAfter = await Promise.all(extras.map((p2) => p2.evaluate(() => globalThis.__simtel.tel.benchmarkSnapshot())));
    const mapVehicles = await page.locator('[data-widget] .trackmap').first().getAttribute('data-vehicles').catch(() => null);
    const widgets = await page.locator('[data-widget]').count();
    const active = await page.evaluate(() => globalThis.__simtel.profiles.activeId);
    result = {
      viewport: `${o.width}x${o.height}@${o.dpr}`,
      profile: active,
      widgets,
      rate_hz: o.rate,
      seconds: o.seconds,
      raf: {
        frames: raf.length,
        fps: raf.length / o.seconds,
        median_ms: pct(raf, 0.5),
        p95_ms: pct(raf, 0.95),
        p99_ms: pct(raf, 0.99),
        max_ms: Math.max(...raf),
        long_gt50ms: raf.filter((x) => x > 50).length,
      },
      app: {
        frames_rx: after.framesRx - before.framesRx,
        frames_rx_per_s: (after.framesRx - before.framesRx) / o.seconds,
        seq_gaps: after.seqGaps - before.seqGaps,
        long_frames: after.longFrames - before.longFrames,
        reconnects: after.reconnects - before.reconnects,
        ingest_to_render_p50_ms: pct(after.e2e, 0.5),
        ingest_to_render_p95_ms: pct(after.e2e, 0.95),
        flush_to_rx_p95_ms: pct(after.rx, 0.95),
        clock_rtt_ms: after.clockRttMs,
        rings: after.rings,
        ring_samples: after.ringSamples,
      },
      js_heap_mb: await page.evaluate(() => (performance.memory ? performance.memory.usedJSHeapSize / 1048576 : null)),
      map_vehicles: mapVehicles === null ? null : Number(mapVehicles),
      extra_pages: extras.map((_, k) => ({
        frames_rx_per_s: (extraAfter[k].framesRx - extraBefore[k].framesRx) / o.seconds,
        long_frames: extraAfter[k].longFrames - extraBefore[k].longFrames,
        reconnects: extraAfter[k].reconnects - extraBefore[k].reconnects,
      })),
      page_errors: errors.length,
      headless: true,
    };
  } finally {
    await browser.close();
    srv.proc.kill('SIGINT');
  }
  const text = JSON.stringify(result, null, 2);
  if (o.json) writeFileSync(o.json, text);
  console.log(text);
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
