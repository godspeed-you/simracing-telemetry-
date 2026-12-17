#!/usr/bin/env node
// Browser side of the SPEC-002 soak (S06). Attach it to a server started by
// scripts/soak-serve.py (which writes the URL to --url-file).
//
// What it does, in headless Chromium:
//   * Every 30 s it cycles the active layout through Drive → Engineer →
//     Analysis → Compare → a user copy.
//   * Every 2 min it edits that user copy through the app's editor API:
//     remove its last widget and save, then on the next round add a widget
//     of that type back and save. Profile count and layout size stay bounded.
//   * Every 30 s it samples the JS heap (performance.memory, Chromium only),
//     the DOM node count, the number of rings and ring samples, reconnects
//     and long frames.
//
// Usage:
//   node scripts/soak-browser.mjs --url-file F --minutes 30 [--json out.json]
//
// Output contains counters and sizes only, never telemetry values.

import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(join(here, '..', 'web', 'package.json'));
const { chromium } = require('playwright');

const a = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, v, i, arr) => (i % 2 ? acc : [...acc, [arr[i].replace(/^--/, ''), arr[i + 1]]]), []),
);
const minutes = Number(a.minutes ?? 30);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  for (let i = 0; i < 60 && !existsSync(a['url-file']); i++) await sleep(1000);
  const url = readFileSync(a['url-file'], 'utf8').trim();
  const browser = await chromium.launch({ args: ['--enable-precise-memory-info'] });
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 800 } })).newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e).slice(0, 200)));
  await page.goto(url);
  await page.waitForFunction(() => globalThis.__simtel?.tel?.conn === 'live', null, { timeout: 30000 });

  // Create one user copy of Engineer for edit rounds.
  const customId = await page.evaluate(() => {
    const app = globalThis.__simtel;
    app.selectProfile('preset-engineer');
    app.startEditing();
    if (app.saveEditor()) throw new Error('initial save failed');
    return app.profiles.activeId;
  });
  const cycle = ['preset-drive', 'preset-engineer', 'preset-analysis', 'preset-compare', customId];
  const samples = [];
  const edits = [];
  let added = null;
  const t0 = Date.now();
  const end = t0 + minutes * 60_000;
  let k = 0;
  while (Date.now() < end) {
    await sleep(30_000);
    k++;
    const id = cycle[Math.floor(k / 4 + k) % cycle.length];
    if (k % 4 === 0) {
      // Edit round on the user copy, bounded: remove its last widget, then
      // on the next round add a widget of the same type back (fit layouts
      // are full, so an add needs the space a removal freed).
      const r = await page.evaluate(
        ([cid, prev]) => {
          const app = globalThis.__simtel;
          app.selectProfile(cid);
          app.startEditing();
          let res;
          if (prev) {
            const nid = app.editor.add(prev);
            res = { op: 'add', type: null, ok: !!nid, message: nid ? null : app.editor.message };
          } else {
            const ws = app.editor.variant.widgets;
            const last = ws[ws.length - 1];
            app.editor.remove(last.id);
            res = { op: 'remove', type: last.type, ok: true, message: null };
          }
          const err = app.saveEditor();
          return { ...res, saved: err === null, profiles: app.profiles.user.length };
        },
        [customId, added],
      );
      added = r.op === 'remove' ? r.type : null;
      edits.push({ t_s: Math.round((Date.now() - t0) / 1000), ...r, type: undefined });
    } else {
      await page.evaluate((pid) => globalThis.__simtel.selectProfile(pid), id);
    }
    const s = await page.evaluate(() => {
      const app = globalThis.__simtel;
      const b = app.tel.benchmarkSnapshot();
      return {
        heap_mb: performance.memory ? performance.memory.usedJSHeapSize / 1048576 : null,
        dom_nodes: document.getElementsByTagName('*').length,
        rings: b.rings,
        ring_samples: b.ringSamples,
        reconnects: b.reconnects,
        long_frames: b.longFrames,
        frames_rx: b.framesRx,
        conn: app.tel.conn,
        profile: app.profiles.activeId.startsWith('preset-') ? app.profiles.activeId : 'user',
      };
    });
    samples.push({ t_s: Math.round((Date.now() - t0) / 1000), ...s, heap_mb: s.heap_mb && Math.round(s.heap_mb * 10) / 10 });
  }
  await browser.close();
  const warm = samples.filter((s) => s.t_s <= 300);
  const post = samples.filter((s) => s.t_s > 300);
  const byProfile = (xs, f) => {
    const m = {};
    for (const s of xs) (m[s.profile] ??= []).push(f(s));
    return Object.fromEntries(Object.entries(m).map(([p, v]) => [p, { min: Math.min(...v), max: Math.max(...v) }]));
  };
  const report = {
    minutes,
    samples: samples.length,
    heap_mb: { warmup_end: warm.at(-1)?.heap_mb ?? null, max_after_warmup: Math.max(...post.map((s) => s.heap_mb ?? 0)), final: samples.at(-1)?.heap_mb },
    dom_nodes_by_profile: byProfile(samples, (s) => s.dom_nodes),
    ring_samples_by_profile: byProfile(samples, (s) => s.ring_samples),
    reconnects: samples.at(-1)?.reconnects,
    long_frames: samples.at(-1)?.long_frames,
    edits,
    page_errors: errors,
  };
  const text = JSON.stringify({ ...report, trace: samples }, null, 1);
  if (a.json) writeFileSync(a.json, text);
  console.log(JSON.stringify(report, null, 1));
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
