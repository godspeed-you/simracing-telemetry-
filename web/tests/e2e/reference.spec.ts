// SPEC-003B R04 browser tests: reference widgets, Compare preset, shared
// selection (viewer vs operator), event table and export roundtrip, legacy
// profile migration, G-G unit labels, viewports and DPRs. SYNTHETIC data
// only: two deterministic multi-lap sessions on a synthetic circuit.
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { simtelBin } from './bin';
import { assertNoOverlap, guard, pairOperator, shot, startServer, waitLive, widgetBoxes, type Server } from './helpers';

interface RefFx {
  store: string;
  a: string;
  b: string;
  refs: string[];
  /** consistent interval keys of session A */
  lapsA: string[];
}

function cli(args: string[]): string {
  return execFileSync(simtelBin(), args, { encoding: 'utf8' });
}

/** Store with sessions A (laps, respawn in lap 4) and B (laps-alt), four references. */
function buildStore(simulator?: string): RefFx {
  const dir = mkdtempSync(join(tmpdir(), 'simtel-e2e-ref-'));
  const store = join(dir, 'store');
  const ids: string[] = [];
  for (const [profile, name] of [['laps', 'a'], ['laps-alt', 'b']] as const) {
    const folder = join(dir, 'in', 'Synthetic GT', 'Synthetic Circuit');
    mkdirSync(folder, { recursive: true });
    const ld = join(folder, `${name}.ld`);
    cli(['synth-ld', '--profile', profile, '--out', ld]);
    const args = ['import', ld, '--store', store, '--layout-from-folder', '--json'];
    if (simulator) args.push('--simulator', simulator);
    ids.push((JSON.parse(cli(args)) as { session_id: string }).session_id);
  }
  const intervals = JSON.parse(cli(['intervals', '--store', store, '--json'])) as { session: string; intervals: { key: string; class: string }[] }[];
  const cons = (s: string) => intervals.find((x) => x.session === s)!.intervals.filter((i) => i.class === 'consistent').map((i) => i.key);
  const plan: [string, string, string][] = [
    [ids[0]!, cons(ids[0]!)[0]!, 'A lap 1'],
    [ids[0]!, cons(ids[0]!)[2]!, 'A lap 3'],
    [ids[1]!, cons(ids[1]!)[0]!, 'B lap 1'],
    [ids[1]!, cons(ids[1]!)[1]!, 'B lap 2 with a long label to test wrapping'],
  ];
  const refs: string[] = [];
  for (const [s, k, label] of plan) {
    const out = cli(['reference', 'create', s, k, '--label', label, '--store', store]);
    refs.push(/reference (r-[0-9a-f]{16})/.exec(out)![1]!);
  }
  cli(['reference', 'select', ...refs, '--store', store]);
  // a partial-inspection reference over 40 s of A's first consistent lap
  const k0 = cons(ids[0]!)[0]!;
  const t0 = Number(k0.split(':')[1]) / 1e9;
  cli(['reference', 'partial', ids[0]!, k0, '--from', String(t0 + 5), '--to', String(t0 + 45), '--label', 'A lap 1 partial', '--store', store]);
  return { store, a: ids[0]!, b: ids[1]!, refs, lapsA: cons(ids[0]!) };
}

async function compareLive(page: Page): Promise<void> {
  await page.selectOption('#profile-select', 'preset-compare');
  // the comparison is active and the selection is listed
  await expect(page.locator('[data-widget=cmp-select]')).toContainText('shared comparison: active', { timeout: 15_000 });
}

let fx: RefFx;
let srv: Server;

test.describe('reference widgets (synthetic)', () => {
  test.beforeAll(async () => {
    fx = buildStore();
    srv = await startServer({ store: fx.store, session: fx.a, autoplay: true, speed: 10 });
  });
  test.afterAll(async () => {
    await srv.stop();
  });

  test('Compare preset: primary + three overlays, delta, traces, states', async ({ page }) => {
    const check = guard(page, srv.url.slice(0, -1));
    await page.goto(srv.url);
    await waitLive(page);
    await compareLive(page);
    const sel = page.locator('[data-widget=cmp-select]');
    for (const name of ['Primary', 'Overlay 1', 'Overlay 2', 'Overlay 3']) await expect(sel).toContainText(name);
    await expect(sel).toContainText('view only');
    await expect(page.locator('button', { hasText: 'Apply selection' })).toHaveCount(0);
    // within lap 1 at 10x the primary delta becomes a number with its state label
    const delta = page.locator('[data-widget=cmp-delta]');
    await expect(delta.locator('.num')).toHaveText(/^[+−]?\d+\.\d s$|^0\.0 s$|^—$/, { timeout: 20_000 });
    await expect(delta).toContainText(/Estimated · unverified timing|provisional|unavailable/);
    await expect(delta).not.toContainText(/\bPB\b|personal best|valid lap/i);
    // trace legends name every slot with its line pattern
    const tr = page.locator('[data-widget=cmp-trace-delta]');
    await expect(tr).toContainText('Primary dashed');
    await expect(tr).toContainText('Overlay 3');
    // linked cursor: hovering one reference trace shows the readout in both
    const box = await tr.locator('canvas').boundingBox();
    await page.mouse.move(box!.x + box!.width * 0.6, box!.y + box!.height / 2);
    await expect(page.locator('[data-widget=cmp-trace-speed] .readout')).toBeVisible({ timeout: 5_000 });
    await expect(tr.locator('.readout')).toBeVisible();
    await page.mouse.move(0, 0);
    // keyboard: the state badge opens its details
    await delta.locator('button.badge').focus();
    await page.keyboard.press('Enter');
    await expect(delta.locator('.detail')).toBeVisible();
    check();
  });

  test('event table and export roundtrip', async ({ page }) => {
    const check = guard(page, srv.url.slice(0, -1));
    await page.goto(srv.url);
    await waitLive(page);
    await compareLive(page);
    const ev = page.locator('[data-widget=cmp-events]');
    await ev.getByLabel('Interval').selectOption({ index: 2 });
    await ev.getByRole('button', { name: 'Compare' }).click();
    await expect(ev.locator('table').first()).toBeVisible({ timeout: 20_000 });
    await expect(ev).toContainText('A0');
    await expect(ev).toContainText(/within estimated alignment uncertainty|current (later|earlier) by/);
    await ev.getByRole('tab', { name: 'Segments' }).click();
    await expect(ev).toContainText('start-A0');
    const downloads: { name: string; path: string }[] = [];
    page.on('download', async (d) => downloads.push({ name: d.suggestedFilename(), path: (await d.path())! }));
    await ev.getByRole('button', { name: 'Export' }).click();
    await expect.poll(() => downloads.length, { timeout: 15_000 }).toBe(3);
    const json = downloads.find((d) => d.name.endsWith('.json'))!;
    const report = JSON.parse(readFileSync(json.path, 'utf8')) as { payload: { format: string; slots: unknown[]; caveats: string[] }; export: { exported_at_unix: number } };
    expect(report.payload.format).toBe('simtel-comparison-1');
    expect(report.payload.slots).toHaveLength(4);
    expect(report.payload.caveats.join(' ')).toContain('not a verified track position');
    const csv = readFileSync(downloads.find((d) => d.name.endsWith('-traces.csv'))!.path, 'utf8');
    expect(csv.split('\n')[0]).toBe('slot,reference,t_s,d_m,u_m,quality,reason,h_m,delta_s,sigma_t_s,dv_mps,sigma_v_mps');
    for (const d of downloads) expect(readFileSync(d.path, 'utf8')).not.toMatch(/\/tmp\/|\\\\|a\.ld|b\.ld/);
    await shot(page, 'compare-events');
    check();
  });

  test('partial inspection is a separate comparison type with refusal reasons', async ({ page }) => {
    const check = guard(page, srv.url.slice(0, -1), [/Failed to load resource/]);
    await page.goto(srv.url);
    await waitLive(page);
    await compareLive(page);
    const ev = page.locator('[data-widget=cmp-events]');
    const lap3 = fx.lapsA[2]!;
    await ev.getByLabel('Interval').selectOption(lap3);
    await ev.getByLabel('Comparison type').selectOption('partial');
    await expect(ev.getByLabel('Partial-inspection reference')).toContainText('A lap 1 partial');
    // a start outside the chosen interval is refused with the reason
    await ev.getByLabel('Current start (s since recording start)').fill('1');
    await ev.getByRole('button', { name: 'Compare' }).click();
    await expect(ev).toContainText('outside the interval', { timeout: 15_000 });
    // a start inside it runs the partial comparison: no interval delta
    const start = Number(lap3.split(':')[1]) / 1e9 + 5;
    await ev.getByLabel('Current start (s since recording start)').fill(String(start));
    await ev.getByRole('button', { name: 'Compare' }).click();
    await expect(ev).toContainText('partial inspection: no whole-run delta', { timeout: 20_000 });
    await expect(ev).toContainText('interval Δ —');
    check();
  });

  test('legacy profile with the v1 delta placeholder migrates', async ({ page }) => {
    const legacy = {
      schema: 1,
      profiles: [
        {
          schema: 1,
          id: 'user-legacy',
          name: 'Legacy Drive',
          origin: 'preset-drive',
          builtin: false,
          updated: 1,
          variants: { wide: { mode: 'fit', rows: 24, widgets: [{ id: 'old-delta', type: 'reference.delta', version: 1, x: 0, y: 0, w: 6, h: 8, config: {} }, { id: 'spd', type: 'value.numeric', version: 1, x: 6, y: 0, w: 6, h: 8, config: { channel: 'motec.SPEED', label: 'Speed', unit: '', decimals: 0, min: null, max: null } }] } },
        },
      ],
    };
    await page.addInitScript((doc) => {
      localStorage.setItem('simtel.profiles.v1', JSON.stringify(doc));
      localStorage.setItem('simtel.active.v1', 'user-legacy');
    }, legacy);
    await page.goto(srv.url);
    await waitLive(page);
    const w = page.locator('[data-widget=old-delta]');
    await expect(w).toHaveAttribute('data-type', 'reference.delta');
    await expect(w).not.toContainText('unsupported');
    await expect(w.locator('.refdelta')).toBeVisible();
  });
});

test.describe('operator selection and G-G units', () => {
  test('operator applies a selection; viewer state follows', async ({ browser }) => {
    const f = buildStore('Assetto Corsa EVO');
    const s = await startServer({ store: f.store, session: f.a, control: true });
    try {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    await page.goto(s.url);
    await waitLive(page);
    await pairOperator(page, s.operatorCode!);
    await page.selectOption('#profile-select', 'preset-compare');
    const sel = page.locator('[data-widget=cmp-select]');
    await expect(sel).toContainText('Overlay 3', { timeout: 15_000 });
    // remove the last overlay and apply
    await sel.locator('input[type=checkbox]').nth(3).uncheck();
    await sel.getByRole('button', { name: /Apply selection/ }).click();
    await expect(sel).not.toContainText('Overlay 3', { timeout: 10_000 });
    await expect(sel).toContainText('selection applied');
    // G-G: inferred g only because the simulator was asserted at import
    await page.selectOption('#profile-select', 'preset-engineer');
    await expect(page.locator('[data-widget=eng-gg]')).toContainText('g (inferred, export label m/s2, unverified)');
    await ctx.close();
    } finally {
      await s.stop();
    }
  });

  test('G-G without the simulator assertion shows the source unit unconverted', async ({ browser }) => {
    const f = buildStore();
    const s = await startServer({ store: f.store, session: f.a });
    try {
      const page = await browser.newPage();
      await page.goto(s.url);
      await waitLive(page);
      await page.selectOption('#profile-select', 'preset-engineer');
      await expect(page.locator('[data-widget=eng-gg]')).toContainText('source unit m/s2 (unverified)');
      await page.close();
    } finally {
      await s.stop();
    }
  });
});

// R04 viewport/DPR matrix for the Compare preset and Drive with the delta.
for (const [w, h] of [[800, 480], [1280, 800], [1920, 1080], [2560, 1440], [480, 800]] as const) {
  for (const dpr of [1, 2]) {
    test(`Compare and Drive at ${w}x${h} @${dpr}x (synthetic)`, async ({ browser }) => {
      const f = fx ?? buildStore();
      const s = await startServer({ store: f.store, session: f.a, autoplay: true, speed: 10 });
      try {
      const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: dpr });
      const page = await ctx.newPage();
      const check = guard(page, s.url.slice(0, -1));
      await page.goto(s.url);
      await waitLive(page);
      await page.selectOption('#profile-select', 'preset-compare');
      await page.waitForTimeout(6000);
      const boxes = await widgetBoxes(page);
      assertNoOverlap(boxes);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      expect(overflow).toBeLessThanOrEqual(1);
      await shot(page, 'compare');
      await page.selectOption('#profile-select', 'preset-drive');
      await page.waitForTimeout(800);
      if (w >= 800 && h >= 480 && w > h) {
        // Drive still fits without scrolling
        const sc = await page.evaluate(() => document.scrollingElement!.scrollHeight - innerHeight);
        expect(sc).toBeLessThanOrEqual(1);
      }
      await shot(page, 'drive-delta');
      check();
      await ctx.close();
      } finally {
        await s.stop();
      }
    });
  }
}
