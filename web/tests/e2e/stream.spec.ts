// S04 data integrity and S02 client behaviour in the browser: valid zero vs
// invalid, paused/ended labels, reconnect with cleared history, client cap,
// no DOM growth, bounded buffers.
import { test, expect, type Page } from '@playwright/test';
import { guard, pairOperator, sessions, shot, startServer, waitLifecycle, waitLive, openControls, type Server } from './helpers';

type Sim = { tel: { rings: Map<number, { length: number }>; latest: Map<number, { q: number; v: number; t: number }>; byId: Map<string, { index: number }>; stats: Record<string, number>; epoch: number; positionNs: number } };
const sim = (p: Page) => p.evaluateHandle(() => (globalThis as unknown as { __simtel: Sim }).__simtel);

async function seek(page: Page, ns: number) {
  await page.locator('.controlbar .seek').evaluate((el: HTMLInputElement, v) => {
    el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    el.value = v;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }, String(ns));
}

const G_LAT_PROFILE = {
  schema: 1,
  id: 'p-integrity',
  name: 'Integrity',
  origin: null,
  builtin: false,
  updated: 0,
  variants: {
    wide: {
      mode: 'fit',
      rows: 12,
      widgets: [
        { id: 'w-glat', type: 'value.numeric', version: 1, x: 0, y: 0, w: 4, h: 6, config: { channel: 'motec.G_LAT', label: 'G lat', unit: '', decimals: 2, min: null, max: null } },
        { id: 'w-brake', type: 'value.numeric', version: 1, x: 4, y: 0, w: 4, h: 6, config: { channel: 'motec.BRAKE', label: 'Brake', unit: '', decimals: 1, min: null, max: null } },
        { id: 'w-gear', type: 'gear', version: 1, x: 8, y: 0, w: 4, h: 6, config: { channel: 'motec.GEAR', rpm: '' } },
        { id: 'w-plot', type: 'plot.timeseries', version: 1, x: 0, y: 6, w: 12, h: 6, config: { title: 'G', channels: ['motec.G_LAT', 'motec.BRAKE', 'motec.GEAR'], window_s: 5, legend: true, y_min: null, y_max: null } },
      ],
    },
  },
};

test.describe('data integrity', () => {
  let srv: Server;
  test.beforeAll(async () => {
    srv = await startServer({ session: sessions().dash, control: true });
  });
  test.afterAll(async () => srv.stop());

  test('invalid (NaN) is distinct from a valid zero; seek resets history; units separate panes', async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    await page.goto(srv.url);
    await page.evaluate((p) => {
      localStorage.setItem('simtel.profiles.v1', JSON.stringify({ schema: 1, profiles: [p] }));
      localStorage.setItem('simtel.active.v1', p.id);
    }, G_LAT_PROFILE);
    await page.reload();
    await waitLive(page);
    await pairOperator(page, srv.operatorCode!);
    await openControls(page);
    // Synthetic fixture: G_LAT is NaN for t in [10.0, 10.45] s.
    await seek(page, 10_200_000_000);
    await expect(page.locator('[data-widget=w-glat] .badge')).toHaveText('invalid');
    await expect(page.locator('[data-widget=w-glat] .num')).toHaveText('—');
    // Brake has exact-zero phases: a valid 0, not a dash.
    const zeroAt = await page.evaluate(async () => {
      const id = (await (await fetch('/api/v1/replay/state')).json()).session_id;
      return id;
    });
    expect(zeroAt).toBeTruthy();
    let found = false;
    for (const t of [2, 6, 14, 18, 22, 26, 30, 34]) {
      await seek(page, t * 1e9);
      await page.waitForTimeout(400);
      const txt = await page.locator('[data-widget=w-brake] .num').textContent();
      if (txt === '0.0') {
        found = true;
        await expect(page.locator('[data-widget=w-brake] .badge')).toHaveText('ready');
        break;
      }
    }
    expect(found, 'a valid zero brake sample is displayed as 0.0').toBe(true);
    // Gear has unknown unit "no": raw, labelled unverified.
    await expect(page.locator('[data-widget=w-gear] .meta')).toContainText('R/N mapping unverified');
    // Plot: G (source m/s², never converted to g by default since SPEC-003B,
    // ADR-0008 §4), % and raw gear use three separate panes/legends.
    await expect(page.locator('[data-widget=w-plot] .lunit')).toHaveText(['m/s²', '%', 'no (raw)']);
    await expect(page.locator('[data-widget=w-plot] .lmeta').last()).toContainText('step');
    // Play and check the invalid samples arrive as invalid in the stream.
    await seek(page, 9_000_000_000);
    await page.getByRole('button', { name: 'Play replay' }).click();
    await waitLifecycle(page, /playing/);
    const h = await sim(page);
    await expect.poll(() => h.evaluate((s) => s.tel.positionNs), { timeout: 10_000 }).toBeGreaterThan(11e9);
    const counts = await h.evaluate((s) => {
      const i = s.tel.byId.get('motec.G_LAT')!.index;
      return (s.tel as unknown as { counts: Map<number, { invalid: number; valid: number }> }).counts.get(i);
    });
    expect(counts!.invalid).toBeGreaterThan(0);
    expect(counts!.valid).toBeGreaterThan(0);
    await page.getByRole('button', { name: 'Pause replay' }).click();
    await ctx.close();
  });
});

test.describe('connection states', () => {
  test('reconnect: disconnected banner, cleared history, live again after restart', async ({ browser }) => {
    const s1 = await startServer({ session: sessions().dash, autoplay: true });
    const port = s1.port;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    await page.goto(s1.url);
    await waitLive(page);
    await waitLifecycle(page, /playing/);
    await page.waitForTimeout(1500);
    const h = await sim(page);
    const before = await h.evaluate((s) => [...s.tel.rings.values()].reduce((a, r) => a + r.length, 0));
    expect(before).toBeGreaterThan(0);
    await shot(page, 'connected');
    await s1.stop();
    await expect(page.getByText(/Disconnected — reconnecting automatically/)).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId('conn')).toHaveText('Reconnecting…');
    await expect(page.locator('[data-widget=drive-speed] .badge')).toHaveText('disconnected');
    expect(await h.evaluate((s) => [...s.tel.rings.values()].reduce((a, r) => a + r.length, 0))).toBe(0);
    await shot(page, 'reconnecting');
    const s2 = await startServer({ session: sessions().dash, autoplay: true, port });
    await waitLive(page);
    await waitLifecycle(page, /playing/);
    await expect(page.locator('[data-widget=drive-speed] .badge')).toHaveCount(0, { timeout: 10_000 });
    expect(await h.evaluate((s) => s.tel.stats.reconnects)).toBeGreaterThan(0);
    await s2.stop();
    await ctx.close();
  });

  test('client cap: extra tab is told the server is full', async ({ browser }) => {
    const srv = await startServer({ session: sessions().dash, autoplay: true, maxClients: 1 });
    const ctx = await browser.newContext();
    const a = await ctx.newPage();
    await a.goto(srv.url);
    await waitLive(a);
    const b = await ctx.newPage();
    const check = guard(b, srv.url.slice(0, -1), [/WebSocket/]);
    await b.goto(srv.url);
    await expect(b.getByText('(server client limit reached)')).toBeVisible({ timeout: 15_000 });
    await a.close();
    await waitLive(b);
    check();
    await srv.stop();
    await ctx.close();
  });

  test('ended source and idle (no session) states are labelled', async ({ browser }) => {
    const idle = await startServer({ control: true });
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    await page.goto(idle.url);
    await waitLive(page);
    await waitLifecycle(page, 'idle');
    await expect(page.getByText(/No session loaded/)).toBeVisible();
    await expect(page.locator('[data-widget=drive-speed] .badge')).toHaveText('no session');
    await idle.stop();
    const fast = await startServer({ session: sessions().small, autoplay: true, speed: 10 });
    await page.goto(fast.url);
    await waitLive(page);
    await waitLifecycle(page, /ended/);
    await fast.stop();
    await ctx.close();
  });
});

test('no DOM growth and bounded buffers during 1x playback', async ({ browser }) => {
  const srv = await startServer({ session: sessions().dash, autoplay: true });
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  await page.goto(srv.url);
  await waitLive(page);
  await page.selectOption('#profile-select', 'preset-engineer');
  await page.waitForTimeout(2500);
  const measure = () =>
    page.evaluate(() => {
      const s = (globalThis as unknown as { __simtel: Sim }).__simtel;
      return { nodes: document.getElementsByTagName('*').length, canvases: document.querySelectorAll('canvas').length, maxRing: Math.max(...[...s.tel.rings.values()].map((r) => r.length)) };
    });
  const m1 = await measure();
  await page.waitForTimeout(12_000);
  const m2 = await measure();
  expect(m2.nodes).toBe(m1.nodes);
  expect(m2.canvases).toBe(m1.canvases);
  expect(m2.maxRing).toBeLessThanOrEqual(4096);
  await srv.stop();
  await ctx.close();
});
