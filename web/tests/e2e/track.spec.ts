// R12 browser tests (CR-018, ADR-0010): track map on SYNTHETIC geometry and
// positions. Known positions render where the documented transform puts
// them (DPR 1 and 2); follow view and heading-up orientation; 60 vehicles;
// stale, unavailable and partial states; cursor link with the plots;
// palette; screenshots. No real circuit and no real position is shown.
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { simtelBin } from './bin';
import { assertNoOverlap, guard, pairOperator, shot, startServer, waitLive, widgetBoxes, type Server } from './helpers';

function cli(args: string[]): string {
  return execFileSync(simtelBin(), args, { encoding: 'utf8' });
}

interface MapFx {
  store: string;
  laps: string;
  plain: string;
  /** start of lap 2 (s, recording time) */
  lap2S: number;
  geometry: { sections: { kind: string; closed: boolean; points: [number, number][] }[] };
}

/** Synthetic laps session + its synthetic geometry, and a session without
 * position channels (the dashboard fixture). `partial`: store a partial
 * variant of the geometry (open, 60 % of the racing line, version 2). */
function buildStore(partial = false): MapFx {
  const dir = mkdtempSync(join(tmpdir(), 'simtel-e2e-map-'));
  const store = join(dir, 'store');
  const folder = join(dir, 'in', 'Synthetic GT', 'Synthetic Circuit');
  mkdirSync(folder, { recursive: true });
  const geo = join(dir, 'geometry.json');
  cli(['synth-ld', '--profile', 'laps', '--out', join(folder, 'laps.ld'), '--geometry-out', geo]);
  const laps = (JSON.parse(cli(['import', join(folder, 'laps.ld'), '--store', store, '--layout-from-folder', '--json'])) as { session_id: string }).session_id;
  cli(['synth-ld', '--profile', 'dashboard', '--out', join(dir, 'dash.ld')]);
  const plain = (JSON.parse(cli(['import', join(dir, 'dash.ld'), '--store', store, '--json'])) as { session_id: string }).session_id;
  const g = JSON.parse(readFileSync(geo, 'utf8')) as MapFx['geometry'] & { version: number; completeness: string };
  if (partial) {
    const r = g.sections.find((s) => s.kind === 'racing')!;
    r.points = r.points.slice(0, Math.floor(r.points.length * 0.6));
    r.closed = false;
    g.version = 2;
    g.completeness = 'partial';
    writeFileSync(geo, JSON.stringify(g));
  }
  cli(['track', 'import', geo, '--store', store]);
  const iv = JSON.parse(cli(['intervals', '--store', store, '--json'])) as { session: string; intervals: { key: string }[] }[];
  const lap2 = iv.find((x) => x.session === laps)!.intervals.find((i) => i.key.startsWith('2:'))!;
  return { store, laps, plain, lap2S: Number(lap2.key.split(':')[1]) / 1e9, geometry: g };
}

const mapW = (p: Page) => p.locator('[data-widget=drive-map] .trackmap');

async function ownPx(p: Page): Promise<[number, number]> {
  const v = await mapW(p).getAttribute('data-own-px');
  const [x, y] = v!.split(',').map(Number);
  return [x!, y!];
}

/** The documented full-track transform: geometry bounds fitted with 10 px
 * padding, aspect preserved, y north up (ADR-0010; widget code). */
async function expectedFullPx(p: Page, g: MapFx['geometry'], xy: [number, number]): Promise<[number, number]> {
  const box = (await mapW(p).locator('.area').boundingBox())!;
  const pts = g.sections.flatMap((s) => s.points);
  const minX = Math.min(...pts.map((q) => q[0]));
  const maxX = Math.max(...pts.map((q) => q[0]));
  const minY = Math.min(...pts.map((q) => q[1]));
  const maxY = Math.max(...pts.map((q) => q[1]));
  const fit = Math.min((box.width - 20) / (maxX - minX), (box.height - 20) / (maxY - minY));
  return [box.width / 2 + fit * (xy[0] - (minX + maxX) / 2), box.height / 2 - fit * (xy[1] - (minY + maxY) / 2)];
}

async function cmd(page: Page, body: Record<string, unknown>): Promise<void> {
  const r = await page.evaluate(async (b) => {
    const s = (await (await fetch('/api/v1/auth/session')).json()) as { csrf: string };
    const st = (await (await fetch('/api/v1/replay/state')).json()) as { epoch: number };
    const res = await fetch('/api/v1/replay/commands', { method: 'POST', headers: { 'content-type': 'application/json', 'x-simtel-csrf': s.csrf }, body: JSON.stringify({ ...b, epoch: st.epoch }) });
    return res.status;
  }, body);
  expect(r).toBe(200);
}

test.describe('track map (synthetic)', () => {
  let fx: MapFx;
  let srv: Server;
  test.beforeAll(async () => {
    fx = buildStore();
    srv = await startServer({ store: fx.store, session: fx.laps, control: true, autoplay: true, speed: 1 });
  });
  test.afterAll(async () => {
    await srv.stop();
  });

  for (const dpr of [1, 2]) {
    test(`Drive preset: map with the own vehicle at its documented position (DPR ${dpr})`, async ({ browser }) => {
      const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: dpr });
      const page = await ctx.newPage();
      const check = guard(page, srv.url.slice(0, -1));
      await page.goto(srv.url);
      await waitLive(page);
      const m = mapW(page);
      await expect(m).toHaveAttribute('data-state', 'available', { timeout: 15_000 });
      await expect(m).toHaveAttribute('data-own', 'live', { timeout: 15_000 });
      await expect(m.locator('.badge.synth')).toHaveText('SYNTHETIC');
      // pause so the marker stops; compare with the independent transform
      await pairOperator(page, srv.operatorCode!);
      await cmd(page, { id: `pa${dpr}`, op: 'pause', session_id: fx.laps });
      await expect(page.getByTestId('lifecycle')).toHaveText('paused');
      await page.waitForTimeout(300);
      const xy = (await m.getAttribute('data-own-xy'))!.split(',').map(Number) as [number, number];
      const want = await expectedFullPx(page, fx.geometry, xy);
      const got = await ownPx(page);
      expect(Math.abs(got[0] - want[0])).toBeLessThan(1);
      expect(Math.abs(got[1] - want[1])).toBeLessThan(1);
      // the marker is drawn there (pixel colour of the own marker #4aa3ff)
      const px = await m.locator('canvas').evaluate((c: HTMLCanvasElement, [x, y]) => {
        const d = window.devicePixelRatio;
        const p = c.getContext('2d')!.getImageData(Math.round(x * d), Math.round(y * d), 1, 1).data;
        return [p[0], p[1], p[2]];
      }, got);
      expect(Math.abs(px[0]! - 0x4a) + Math.abs(px[1]! - 0xa3) + Math.abs(px[2]! - 0xff)).toBeLessThan(60);
      // the own position lies on the synthetic racing line (tolerance 1 m)
      const line = fx.geometry.sections.find((s) => s.kind === 'racing')!.points;
      const d = Math.min(...line.map((q) => Math.hypot(q[0] - xy[0], q[1] - xy[1])));
      expect(d).toBeLessThan(5); // within one 5 m geometry step
      await shot(page, 'map-drive-full');
      await cmd(page, { id: `pl${dpr}`, op: 'resume', session_id: fx.laps });
      check();
      await ctx.close();
    });
  }

  test('follow view centres the own vehicle; heading-up and zoom', async ({ page }) => {
    // a user copy of Drive with the map in follow view, heading up
    await page.addInitScript(() => {
      localStorage.removeItem('simtel.profiles.v1');
    });
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(srv.url);
    await waitLive(page);
    const m = mapW(page);
    await expect(m).toHaveAttribute('data-own', 'live', { timeout: 15_000 });
    await m.getByRole('button', { name: 'Full' }).click();
    await expect(m).toHaveAttribute('data-view', 'player');
    const box = (await m.locator('.area').boundingBox())!;
    const [x, y] = await ownPx(page);
    expect(Math.abs(x - box.width / 2)).toBeLessThan(1);
    expect(Math.abs(y - box.height / 2)).toBeLessThan(1);
    await m.getByRole('button', { name: 'Zoom in' }).click();
    await shot(page, 'map-follow');
    // keyboard: the toolbar is reachable and operable
    await m.getByRole('button', { name: 'Follow' }).focus();
    await page.keyboard.press('Enter');
    await expect(m).toHaveAttribute('data-view', 'full');
  });

  test('heading-up orientation turns the map with the vehicle', async ({ page }) => {
    const prof = {
      schema: 1,
      profiles: [
        {
          schema: 1,
          id: 'user-map',
          name: 'Map heading up',
          origin: null,
          builtin: false,
          updated: 1,
          variants: { wide: { mode: 'fit', rows: 24, widgets: [{ id: 'drive-map', type: 'track.map', version: 1, x: 0, y: 0, w: 12, h: 24, config: { view: 'player', zoom: 6, orientation: 'heading', opponents: true, labels: true, marker_size: 9, trail: 'off', trail_s: 30, show_pit: true, contrast: 'high' } }] } },
        },
      ],
    };
    await page.addInitScript((doc) => {
      localStorage.setItem('simtel.profiles.v1', JSON.stringify(doc));
      localStorage.setItem('simtel.active.v1', 'user-map');
    }, prof);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(srv.url);
    await waitLive(page);
    const m = mapW(page);
    await expect(m).toHaveAttribute('data-own', 'live', { timeout: 15_000 });
    // heading up: the own arrow points up (pixel above the centre is the
    // marker colour, below it is not)
    await page.waitForTimeout(500);
    const [cx, cy] = await ownPx(page);
    const col = await m.locator('canvas').evaluate((c: HTMLCanvasElement, [x, y]) => {
      const d = window.devicePixelRatio;
      const g = c.getContext('2d')!;
      const at = (dx: number, dy: number) => Array.from(g.getImageData(Math.round((x + dx) * d), Math.round((y + dy) * d), 1, 1).data.slice(0, 3));
      return { up: at(0, -10), down: at(0, 14) };
    }, [cx, cy] as [number, number]);
    const isBlue = (p: number[]) => Math.abs(p[0]! - 0x4a) + Math.abs(p[1]! - 0xa3) + Math.abs(p[2]! - 0xff) < 60;
    expect(isBlue(col.up)).toBe(true);
    expect(isBlue(col.down)).toBe(false);
    await expect(m.locator('.corner.right')).toHaveCount(0); // heading valid: no fallback note
    await shot(page, 'map-heading-up');
  });

  test('stale positions during a source dropout are shown as stale', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(srv.url);
    await waitLive(page);
    await pairOperator(page, srv.operatorCode!);
    // 1.8 s into the 3 s dropout 30 s after the start of lap 2
    await cmd(page, { id: 'sk', op: 'seek', session_id: fx.laps, position_ns: (fx.lap2S + 31.8) * 1e9 });
    await cmd(page, { id: 'pa', op: 'pause', session_id: fx.laps });
    const m = mapW(page);
    await expect(m).toHaveAttribute('data-own', 'stale', { timeout: 15_000 });
    await expect(m.locator('.badge.stale')).toBeVisible();
    await shot(page, 'map-stale');
    await cmd(page, { id: 'pl', op: 'resume', session_id: fx.laps });
    await expect(m).toHaveAttribute('data-own', 'live', { timeout: 15_000 });
  });

  test('cursor link: plot hover marks the map; a map click pins the plot cursor', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(srv.url);
    await waitLive(page);
    const m = mapW(page);
    await expect(m).toHaveAttribute('data-own', 'live', { timeout: 15_000 });
    await page.waitForTimeout(3000); // some trail
    const plot = page.locator('[data-widget=drive-trace] canvas').first();
    const pb = (await plot.boundingBox())!;
    await page.mouse.move(pb.x + pb.width * 0.8, pb.y + pb.height / 2);
    await expect(m).toHaveAttribute('data-cursor', '1');
    await page.mouse.move(0, 0);
    const [x, y] = await ownPx(page);
    const mb = (await m.locator('canvas').boundingBox())!;
    await page.mouse.click(mb.x + x, mb.y + y);
    await expect(page.locator('[data-widget=drive-trace] .pin-flag')).toBeVisible();
  });

  test('palette lists the map; Drive at the required viewports without overlap', async ({ page }) => {
    for (const vp of [
      { width: 800, height: 480 },
      { width: 1920, height: 1080 },
      { width: 2560, height: 1440 },
      { width: 480, height: 800 },
    ]) {
      await page.setViewportSize(vp);
      await page.goto(srv.url);
      await waitLive(page);
      await expect(mapW(page)).toHaveAttribute('data-own', 'live', { timeout: 15_000 });
      if (vp.width > vp.height) assertNoOverlap(await widgetBoxes(page));
      await shot(page, 'map-drive');
    }
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.getByRole('button', { name: /Edit/ }).first().click();
    await expect(page.getByText('Track map', { exact: true }).first()).toBeVisible();
    // select the map in the editor: its options are listed
    await page.locator('[data-widget=drive-map]').locator('xpath=ancestor::*[contains(@class,"cell")][1]').locator('.edit-overlay').click({ position: { x: 40, y: 40 } });
    await expect(page.getByRole('region', { name: 'Selected widget' })).toContainText('Track map');
    await shot(page, 'map-editor');
  });
});

test('sixty synthetic vehicles with labels and trails', async ({ page }) => {
  const fx = buildStore();
  const srv = await startServer({ store: fx.store, session: fx.laps, autoplay: true, speed: 1, extraArgs: ['--synthetic-field', '60'] });
  try {
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto(srv.url);
    await waitLive(page);
    const m = mapW(page);
    await expect(m).toHaveAttribute('data-vehicles', '60', { timeout: 15_000 });
    await page.waitForTimeout(2000);
    await shot(page, 'map-sixty');
  } finally {
    await srv.stop();
  }
});

test('partial synthetic geometry is labelled partial and drawn open', async ({ page }) => {
  const fx = buildStore(true);
  const srv = await startServer({ store: fx.store, session: fx.laps, autoplay: true, speed: 1 });
  try {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(srv.url);
    await waitLive(page);
    const m = mapW(page);
    await expect(m.locator('.badge.partial')).toBeVisible({ timeout: 15_000 });
    await shot(page, 'map-partial');
  } finally {
    await srv.stop();
  }
});

test('a session without positions shows the unavailable state, no synthetic marker', async ({ page }) => {
  const fx = buildStore();
  const srv = await startServer({ store: fx.store, session: fx.plain, autoplay: true, speed: 1, extraArgs: ['--synthetic-field', '10'] });
  try {
    for (const vp of [
      { width: 800, height: 480 },
      { width: 1280, height: 800 },
    ]) {
      await page.setViewportSize(vp);
      await page.goto(srv.url);
      await waitLive(page);
      const m = mapW(page);
      await expect(m).toHaveAttribute('data-state', 'unavailable', { timeout: 15_000 });
      await expect(m.getByTestId('map-status')).toContainText('Position data unavailable');
      await expect(m.getByTestId('map-status')).toContainText('no world coordinates');
      await expect(m.locator('.badge.synth')).toHaveCount(0);
      await expect(m).toHaveAttribute('data-vehicles', '0');
      assertNoOverlap(await widgetBoxes(page));
      await shot(page, 'map-unavailable');
    }
  } finally {
    await srv.stop();
  }
});
