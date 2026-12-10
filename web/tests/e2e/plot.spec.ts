// S08 plot interaction: shared cursor, transient cursor cleanup on
// pointerleave/cancel/touch end/Escape, pinned cursor, freeze/zoom/reset.
import { test, expect, type Page } from '@playwright/test';
import { sessions, shot, startServer, waitLive, type Server } from './helpers';

let srv: Server;
test.beforeAll(async () => {
  srv = await startServer({ session: sessions().dash, autoplay: true });
});
test.afterAll(async () => srv.stop());

const cursor = (p: Page) => p.evaluate(() => (globalThis as unknown as { __simtel: { view: { cursor: { t: number; pinned: boolean } | null } } }).__simtel.view.cursor);

async function engineer(page: Page) {
  await page.goto(srv.url);
  await waitLive(page);
  await page.selectOption('#profile-select', 'preset-engineer');
  await page.waitForTimeout(2500);
}

test('mouse: shared transient cursor clears on pointerleave and Escape; pinned cursor is explicit', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  await engineer(page);
  const speed = page.locator('[data-widget=eng-speed-trace] canvas');
  const bb = (await speed.boundingBox())!;
  await page.mouse.move(bb.x + bb.width * 0.9, bb.y + bb.height / 2);
  await expect.poll(() => cursor(page)).not.toBeNull();
  // Shared: other plots show a cursor value in their legends.
  await expect(page.locator('[data-widget=eng-pedal-trace] .lval').first()).not.toHaveText('—');
  await shot(page, 'plot-cursor');
  await page.mouse.move(bb.x + bb.width / 2, bb.y - 40); // leave
  await expect.poll(() => cursor(page)).toBeNull();
  await page.mouse.move(bb.x + bb.width * 0.8, bb.y + bb.height / 2);
  await expect.poll(() => cursor(page)).not.toBeNull();
  await page.keyboard.press('Escape');
  await expect.poll(() => cursor(page)).toBeNull();
  // Pin with double click: survives pointerleave, cleared explicitly.
  await page.mouse.dblclick(bb.x + bb.width * 0.85, bb.y + bb.height / 2);
  await page.mouse.move(bb.x + bb.width / 2, bb.y - 40);
  await expect.poll(async () => (await cursor(page))?.pinned).toBe(true);
  await expect(page.locator('[data-widget=eng-speed-trace] .pin-flag')).toHaveText('pinned cursor');
  await page.getByRole('button', { name: 'Clear cursor' }).click();
  await expect.poll(() => cursor(page)).toBeNull();
  await ctx.close();
});

test('touch: cursor follows drag and clears on touch end and cancel', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, hasTouch: true });
  const page = await ctx.newPage();
  await engineer(page);
  const c = page.locator('[data-widget=eng-pedal-trace] canvas');
  const bb = (await c.boundingBox())!;
  const ev = (x: number) => ({ pointerId: 3, pointerType: 'touch', isPrimary: true, clientX: bb.x + x, clientY: bb.y + bb.height / 2, bubbles: true });
  await c.dispatchEvent('pointerdown', ev(bb.width * 0.7));
  await c.dispatchEvent('pointermove', ev(bb.width * 0.75));
  await expect.poll(() => cursor(page)).not.toBeNull();
  await c.dispatchEvent('pointerup', ev(bb.width * 0.75));
  await expect.poll(() => cursor(page)).toBeNull();
  await c.dispatchEvent('pointerdown', ev(bb.width * 0.7));
  await expect.poll(() => cursor(page)).not.toBeNull();
  await c.dispatchEvent('pointercancel', ev(bb.width * 0.7));
  await expect.poll(() => cursor(page)).toBeNull();
  await ctx.close();
});

test('freeze is local, zoom/pan within retained data, reset returns to live', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  await engineer(page);
  const view = () => page.evaluate(() => { const a = (globalThis as unknown as { __simtel: { view: { frozen: boolean; spanNs: number | null; panEndNs: number | null; frozenAt: number }; tel: { positionNs: number } } }).__simtel; return { frozen: a.view.frozen, span: a.view.spanNs, pan: a.view.panEndNs, at: a.view.frozenAt, pos: a.tel.positionNs }; });
  await page.getByRole('button', { name: 'Freeze' }).click();
  const v1 = await view();
  expect(v1.frozen).toBe(true);
  await page.waitForTimeout(1500);
  const v2 = await view();
  expect(v2.pos).toBeGreaterThan(v1.pos); // shared replay continues
  expect(v2.at).toBe(v1.at); // local view does not
  await page.getByRole('button', { name: 'Zoom in' }).click();
  expect((await view()).span).toBe(10e9);
  await page.getByRole('button', { name: 'Pan earlier' }).click();
  const v3 = await view();
  expect(v3.pan).toBeLessThan(v3.at);
  await shot(page, 'plot-frozen-zoomed');
  await page.getByRole('button', { name: 'Reset view to live' }).click();
  const v4 = await view();
  expect(v4.frozen).toBe(false);
  expect(v4.span).toBeNull();
  await ctx.close();
});
