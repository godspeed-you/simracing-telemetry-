// S09 with REAL private recordings, run locally only (never in CI):
//   SIMTEL_REAL_STORE=<store with >= 2 real sessions> SIMTEL_REAL_SHOTS=<private dir> \
//   SIMTEL_BIN=../target/release/simtel npx playwright test real.spec.ts --project=chromium
// Skipped when SIMTEL_REAL_STORE is unset. Screenshots go to SIMTEL_REAL_SHOTS
// (outside the repository) because they show private telemetry.
import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { test, expect, type Locator, type Page } from '@playwright/test';
import { simtelBin } from './bin';
import { guard, openControls, pairOperator, startServer, waitLifecycle, waitLive, type Server } from './helpers';

const STORE = process.env.SIMTEL_REAL_STORE;
const SHOTS = process.env.SIMTEL_REAL_SHOTS ?? '';
test.skip(!STORE, 'private real-data run (set SIMTEL_REAL_STORE)');

type St = { lifecycle: string; epoch: number; speed: number; position_ns: number; session_id: string | null };
const st = (p: Page) => p.evaluate(() => (globalThis as unknown as { __simtel: { tel: { srcState: St } } }).__simtel.tel.srcState);

async function privShot(page: Page, name: string): Promise<void> {
  if (!SHOTS) return;
  mkdirSync(SHOTS, { recursive: true });
  const vp = page.viewportSize();
  await page.screenshot({ path: join(SHOTS, `${name}_${vp?.width}x${vp?.height}_real.png`) });
}

/** The catalog item of session `id`, paging forward through the open drawer. */
async function findSession(page: Page, id: string, total: number): Promise<Locator> {
  const item = page.locator(`.drawer li[data-session-id="${id}"]`);
  const pager = page.locator('.drawer .pager');
  if (total > 50) {
    // back to the first page
    while (await pager.getByRole('button', { name: 'Previous' }).isEnabled()) await pager.getByRole('button', { name: 'Previous' }).click();
    await expect(pager).toContainText('1–');
  }
  for (let p = 50; (await item.count()) === 0 && p < total; p += 50) {
    await pager.getByRole('button', { name: 'Next' }).click();
    await expect(pager).toContainText(`${p + 1}–`);
  }
  await expect(item).toHaveCount(1);
  return item;
}

test('real sessions: catalog, authorized controls, independent viewer, source switch', async ({ browser }) => {
  test.setTimeout(240_000);
  const list = JSON.parse(execFileSync(simtelBin(), ['list', '--store', STORE!, '--json'], { encoding: 'utf8' })) as unknown;
  const items = ((Array.isArray(list) ? list : (list as { sessions: unknown[] }).sessions) as { id: string; duration_s: number }[]).sort((a, b) => b.duration_s - a.duration_s);
  expect(items.length).toBeGreaterThanOrEqual(2);
  const [long, other] = [items[0]!, items[1]!];
  const srv: Server = await startServer({ store: STORE, control: true });
  try {
    const opCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const op = await opCtx.newPage();
    const check = guard(op, srv.url.slice(0, -1), [/401|Unauthorized/]);
    await op.goto(srv.url);
    await waitLive(op);
    await waitLifecycle(op, /idle/);
    await expect(op.getByText('No session loaded.')).toBeVisible();
    await pairOperator(op, srv.operatorCode!);
    // Catalog drawer lists the real sessions with uncertain intervals.
    await op.getByRole('button', { name: 'Sessions' }).click();
    // The catalog pages at 50 sessions (SessionCatalog page_size).
    const PAGE = 50;
    await expect(op.locator('.drawer li')).toHaveCount(Math.min(items.length, PAGE));
    if (items.length > PAGE) await expect(op.locator('.drawer .pager')).toContainText(`1–${PAGE} of ${items.length}`);
    await expect(op.locator('.drawer').getByText(/uncertain/).first()).toBeVisible();
    await privShot(op, 'catalog');
    const longItem = await findSession(op, long.id, items.length);
    await longItem.getByRole('button', { name: /Select session/ }).click();
    await expect.poll(async () => (await st(op)).session_id, { timeout: 30_000 }).toBe(long.id);
    await waitLifecycle(op, /ready/);
    await op.keyboard.press('Escape');
    // Anonymous local viewer: read-only.
    const viewCtx = await browser.newContext({ viewport: { width: 800, height: 480 } });
    const viewer = await viewCtx.newPage();
    await viewer.goto(srv.url);
    await waitLive(viewer);
    await openControls(viewer);
    await expect(viewer.getByRole('button', { name: 'Play replay' })).toBeDisabled();
    await openControls(op);
    await op.getByRole('button', { name: 'Play replay' }).click();
    await waitLifecycle(viewer, /playing/);
    // Real values arrive and are current.
    await expect(viewer.locator('[data-widget=drive-speed] .num')).not.toHaveText('—', { timeout: 10_000 });
    await viewer.waitForTimeout(3000);
    // CR-018: real MoTeC recordings have no position source: the map says
    // so and never shows a synthetic track or marker
    const map = viewer.locator('[data-widget=drive-map] .trackmap');
    await expect(map).toHaveAttribute('data-state', 'unavailable', { timeout: 10_000 });
    await expect(map).toContainText('Position data unavailable');
    await expect(map).toHaveAttribute('data-vehicles', '0');
    await expect(map.locator('.badge.synth')).toHaveCount(0);
    await privShot(viewer, 'drive-playing');
    await op.getByRole('button', { name: 'Pause replay' }).click();
    await waitLifecycle(viewer, /paused/);
    await expect(viewer.locator('[data-widget=drive-speed] .badge')).toHaveText('paused');
    await op.getByRole('button', { name: 'Play replay' }).click();
    await op.locator('#speed-select').selectOption('2');
    await expect.poll(async () => (await st(viewer)).speed).toBe(2);
    const e0 = (await st(viewer)).epoch;
    await op.locator('.controlbar .seek').evaluate((el: HTMLInputElement, v) => {
      el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
      el.value = v;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    }, String(600e9));
    await expect.poll(async () => (await st(viewer)).epoch).toBeGreaterThan(e0);
    await expect.poll(async () => (await st(viewer)).position_ns).toBeGreaterThan(599e9);
    // Viewer freeze is local.
    await viewer.getByRole('button', { name: 'Freeze' }).click();
    await expect(viewer.getByTestId('frozen')).toBeVisible();
    expect((await st(op)).lifecycle).toBe('playing');
    await viewer.getByRole('button', { name: 'Live', exact: true }).click();
    // Engineer/Analysis on a desktop viewport with real data.
    const deskCtx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
    const desk = await deskCtx.newPage();
    await desk.goto(srv.url);
    await waitLive(desk);
    for (const p of ['preset-engineer', 'preset-analysis']) {
      await desk.selectOption('#profile-select', p);
      await desk.waitForTimeout(4000);
      await privShot(desk, p);
    }
    // Restart, stop.
    await op.getByRole('button', { name: 'Restart replay' }).click();
    await expect.poll(async () => (await st(viewer)).position_ns).toBeLessThan(60e9);
    await op.getByRole('button', { name: 'Stop replay' }).click();
    await waitLifecycle(viewer, /ready/);
    // Source switch to the second real session.
    await op.getByRole('button', { name: 'Sessions' }).click();
    await (await findSession(op, other.id, items.length)).getByRole('button', { name: /Select session/ }).click();
    await expect.poll(async () => (await st(viewer)).session_id, { timeout: 30_000 }).toBe(other.id);
    await waitLifecycle(viewer, /ready/);
    check();
    await opCtx.close();
    await viewCtx.close();
    await deskCtx.close();
  } finally {
    await srv.stop();
  }
});
