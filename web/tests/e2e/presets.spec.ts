// S03 responsive UI: presets at the required CSS viewports and DPRs.
import { test, expect, type Page } from '@playwright/test';
import { assertNoOverlap, expectDarkScheme, guard, sessions, shot, startServer, waitLifecycle, waitLive, widgetBoxes, type Server } from './helpers';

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
      await expectDarkScheme(page);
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
      expect(boxes.map((b) => b.id).sort()).toEqual(['drive-brake', 'drive-delta', 'drive-gear', 'drive-map', 'drive-rpm', 'drive-speed', 'drive-throttle', 'drive-trace']);
      assertNoOverlap(boxes);
      for (const b of boxes) {
        expect(b.y + b.h, `${b.id} bottom`).toBeLessThanOrEqual(h);
        expect(b.x + b.w, `${b.id} right`).toBeLessThanOrEqual(w);
      }
      // Without a selected reference the delta never shows a number.
      await expect(page.locator('[data-widget=drive-delta]')).toContainText('Select a reference');
      await expect(page.locator('[data-widget=drive-delta] .num')).toHaveCount(0);
      await shot(page, 'drive');
      check();
      await ctx.close();
    });
  }

  for (const dpr of [1, 2]) {
    test(`Engineer and Analysis at ${w}x${h} @${dpr}x`, async ({ browser }) => {
      const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: dpr });
      const page = await ctx.newPage();
      const check = guard(page, srv.url.slice(0, -1));
      await page.goto(srv.url);
      await waitLive(page);
      for (const p of ['preset-engineer', 'preset-analysis']) {
        await page.selectOption('#profile-select', p);
        await page.waitForTimeout(1500);
        await layoutChecks(page, w);
        if (p === 'preset-analysis' && w >= 1280) {
          // Plots take >= 70 % of the width next to the session sidebar.
          const boxes = await widgetBoxes(page);
          const plot = boxes.find((b) => b.id === 'ana-speed')!;
          const cat = boxes.find((b) => b.id === 'ana-catalog')!;
          expect(plot.w / (plot.w + cat.w)).toBeGreaterThanOrEqual(0.7);
        }
        await shot(page, p.replace('preset-', ''));
      }
      await sidebarStates(page, w);
      check();
      await ctx.close();
    });
  }
}

/** Geometry shared by every preset screenshot: no overlap, no horizontal
 *  overflow, every widget inside the viewport width, readable text. */
async function layoutChecks(page: Page, w: number): Promise<void> {
  const boxes = await widgetBoxes(page);
  expect(boxes.length).toBeGreaterThan(4);
  assertNoOverlap(boxes);
  for (const b of boxes) expect(b.x + b.w, `${b.id} right`).toBeLessThanOrEqual(w + 0.5);
  const m = await page.evaluate(() => {
    const gs = document.querySelector('#dash-grid')!;
    let min = Infinity;
    for (const e of document.querySelectorAll<HTMLElement>('#dash-grid [data-widget] *')) {
      if (![...e.childNodes].some((n) => n.nodeType === 3 && n.textContent!.trim())) continue;
      if (!e.getClientRects().length) continue;
      min = Math.min(min, parseFloat(getComputedStyle(e).fontSize));
    }
    return { sw: document.documentElement.scrollWidth, gx: gs.scrollWidth - gs.clientWidth, minText: min };
  });
  expect(m.sw).toBeLessThanOrEqual(w);
  expect(m.gx).toBeLessThanOrEqual(1);
  expect(m.minText).toBeGreaterThanOrEqual(11);
}

/** Analysis with the sidebar expanded and collapsed (wide), or with the
 *  drawer closed and open (compact/portrait). */
async function sidebarStates(page: Page, w: number): Promise<void> {
  const toggle = page.getByTestId('sidebar-toggle');
  await expect(toggle).toBeVisible();
  if (w >= 1200) {
    await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await expect(page.locator('[data-widget=ana-catalog]')).toHaveCount(0);
    await page.waitForTimeout(500);
    await layoutChecks(page, w);
    const g = (await page.locator('#dash-grid').boundingBox())!;
    const sp = (await widgetBoxes(page)).find((b) => b.id === 'ana-speed')!;
    expect(sp.x - g.x).toBeLessThanOrEqual(2);
    await shot(page, 'analysis-sidebar-collapsed');
    await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  } else {
    await toggle.click();
    const drawer = page.getByRole('complementary', { name: 'Sidebar drawer' });
    await expect(drawer.locator('[data-widget=ana-catalog]')).toBeVisible();
    await page.waitForTimeout(500);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(w);
    await shot(page, 'analysis-sidebar-drawer');
    await page.keyboard.press('Escape');
    await expect(drawer).toHaveCount(0);
  }
}

for (const dpr of [1, 2]) {
  test(`portrait 480x800 @${dpr}x: every preset is functional (scrolls)`, async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 480, height: 800 }, deviceScaleFactor: dpr, hasTouch: true, isMobile: true });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.slice(0, -1));
    await page.goto(srv.url);
    await waitLive(page);
    await waitLifecycle(page, /playing/);
    await page.waitForTimeout(1000);
    await expect(page.locator('[data-widget=drive-speed]')).toBeVisible();
    await layoutChecks(page, 480);
    // Critical values stay large and inside their widget.
    const sz = await page.locator('[data-widget=drive-speed] .num').evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
    expect(sz).toBeGreaterThanOrEqual(32);
    await shot(page, 'drive');
    for (const p of ['preset-engineer', 'preset-analysis']) {
      await page.selectOption('#profile-select', p);
      await page.waitForTimeout(1200);
      // No portrait variant: auto-reflowed single column.
      await expect(page.getByText('Auto-arranged for this screen size.')).toBeVisible();
      await layoutChecks(page, 480);
      await shot(page, p.replace('preset-', ''));
    }
    await sidebarStates(page, 480);
    check();
    await ctx.close();
  });
}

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
