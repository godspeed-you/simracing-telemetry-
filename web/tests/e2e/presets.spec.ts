// S03 responsive UI: presets at the required CSS viewports and DPRs.
import { test, expect } from '@playwright/test';
import { assertNoOverlap, guard, sessions, shot, startServer, waitLifecycle, waitLive, widgetBoxes, type Server } from './helpers';

let srv: Server;
test.beforeAll(async () => {
  srv = await startServer({ session: sessions().dash, autoplay: true });
});
test.afterAll(async () => srv.stop());

const LANDSCAPE = [
  [800, 480],
  [1280, 800],
  [1920, 1080],
  [2560, 1440],
] as const;

for (const [w, h] of LANDSCAPE) {
  for (const dpr of [1, 2]) {
    test(`Drive fits ${w}x${h} @${dpr}x without scroll, overlap or clipping`, async ({ browser }) => {
      const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: dpr });
      const page = await ctx.newPage();
      const check = guard(page, srv.url.slice(0, -1));
      await page.goto(srv.url);
      await waitLive(page);
      await waitLifecycle(page, /playing/);
      await page.waitForTimeout(1200);
      const m = await page.evaluate(() => {
        const gs = document.querySelector('.grid-scroll')!;
        const num = (sel: string) => {
          const e = document.querySelector<HTMLElement>(sel)!;
          const r = e.getBoundingClientRect();
          const host = e.closest('[data-widget]')!.getBoundingClientRect();
          return { size: parseFloat(getComputedStyle(e).fontSize), inside: r.left >= host.left - 0.5 && r.right <= host.right + 0.5 && r.top >= host.top - 0.5 && r.bottom <= host.bottom + 0.5 };
        };
        const labels = [...document.querySelectorAll<HTMLElement>('[data-widget] .label')].map((e) => parseFloat(getComputedStyle(e).fontSize));
        return {
          docScrollW: document.documentElement.scrollWidth,
          docScrollH: document.documentElement.scrollHeight,
          gridScroll: gs.scrollHeight - gs.clientHeight,
          gridScrollable: gs.classList.contains('scroll'),
          speed: num('[data-widget=drive-speed] .num'),
          gear: num('[data-widget=drive-gear] .num'),
          minLabel: Math.min(...labels),
        };
      });
      expect(m.docScrollW).toBeLessThanOrEqual(w);
      expect(m.docScrollH).toBeLessThanOrEqual(h);
      expect(m.gridScrollable).toBe(false);
      expect(m.gridScroll).toBeLessThanOrEqual(1);
      expect(m.speed.size).toBeGreaterThanOrEqual(44);
      expect(m.gear.size).toBeGreaterThanOrEqual(44);
      expect(m.speed.inside && m.gear.inside).toBe(true);
      expect(m.minLabel).toBeGreaterThanOrEqual(12);
      const boxes = await widgetBoxes(page);
      expect(boxes.map((b) => b.id).sort()).toEqual(['drive-brake', 'drive-delta', 'drive-gear', 'drive-rpm', 'drive-speed', 'drive-throttle', 'drive-trace']);
      assertNoOverlap(boxes);
      for (const b of boxes) {
        expect(b.y + b.h, `${b.id} bottom`).toBeLessThanOrEqual(h);
        expect(b.x + b.w, `${b.id} right`).toBeLessThanOrEqual(w);
      }
      // Delta placeholder is never a number.
      await expect(page.locator('[data-widget=drive-delta] .num')).toHaveText('—');
      if (dpr === 1 || w === 1280) await shot(page, 'drive');
      check();
      await ctx.close();
    });
  }

  test(`Engineer and Analysis at ${w}x${h}`, async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: w, height: h } });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.slice(0, -1));
    await page.goto(srv.url);
    await waitLive(page);
    for (const p of ['preset-engineer', 'preset-analysis']) {
      await page.selectOption('#profile-select', p);
      await page.waitForTimeout(1500);
      const boxes = await widgetBoxes(page);
      expect(boxes.length).toBeGreaterThan(4);
      assertNoOverlap(boxes);
      const over = await page.evaluate(() => ({ sw: document.documentElement.scrollWidth, gx: document.querySelector('.grid-scroll')!.scrollWidth - document.querySelector('.grid-scroll')!.clientWidth }));
      expect(over.sw).toBeLessThanOrEqual(w);
      expect(over.gx).toBeLessThanOrEqual(1);
      if (p === 'preset-analysis' && w >= 1280) {
        // Plots take >= 70 % of the width next to the session sidebar.
        const plot = boxes.find((b) => b.id === 'ana-speed')!;
        const cat = boxes.find((b) => b.id === 'ana-catalog')!;
        expect(plot.w / (plot.w + cat.w)).toBeGreaterThanOrEqual(0.7);
      }
      await shot(page, p.replace('preset-', ''));
    }
    check();
    await ctx.close();
  });
}

test('portrait 480x800 fallback is functional (scrolls)', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 480, height: 800 }, hasTouch: true, isMobile: true });
  const page = await ctx.newPage();
  const check = guard(page, srv.url.slice(0, -1));
  await page.goto(srv.url);
  await waitLive(page);
  await page.waitForTimeout(1000);
  await expect(page.locator('[data-widget=drive-speed]')).toBeVisible();
  const sw = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(sw).toBeLessThanOrEqual(480);
  assertNoOverlap(await widgetBoxes(page));
  await shot(page, 'drive-portrait');
  await page.selectOption('#profile-select', 'preset-engineer');
  await page.waitForTimeout(800);
  // Engineer has no portrait variant: auto-reflowed single column.
  await expect(page.getByText('Auto-arranged for this screen size.')).toBeVisible();
  const boxes = await widgetBoxes(page);
  assertNoOverlap(boxes);
  for (const b of boxes) expect(b.x + b.w).toBeLessThanOrEqual(480);
  await shot(page, 'engineer-portrait');
  check();
  await ctx.close();
});

test('resize between breakpoints keeps the layout valid', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  await page.goto(srv.url);
  await waitLive(page);
  for (const [w, h] of [[800, 480], [1280, 800], [2560, 1440], [800, 480]] as const) {
    await page.setViewportSize({ width: w, height: h });
    await page.waitForTimeout(300);
    assertNoOverlap(await widgetBoxes(page));
    const sh = await page.evaluate(() => document.documentElement.scrollHeight);
    expect(sh).toBeLessThanOrEqual(h);
  }
  // Canvas backing store follows DPR (clipped to 2) and CSS size.
  const c = await page.evaluate(() => {
    const cv = document.querySelector<HTMLCanvasElement>('[data-widget=drive-trace] canvas')!;
    return { w: cv.width, cw: cv.getBoundingClientRect().width, dpr: Math.min(2, devicePixelRatio) };
  });
  expect(Math.abs(c.w - Math.round(c.cw * c.dpr))).toBeLessThanOrEqual(1);
  await ctx.close();
});
