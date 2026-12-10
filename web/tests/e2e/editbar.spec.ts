// CR-007: in edit mode the drag/resize handles and the widget name sit in a
// dedicated bar above each widget; they never cover the widget's own title,
// values or badges, at any required viewport, with mouse or touch sizing.
import { test, expect, type Page } from '@playwright/test';
import { guard, sessions, startServer, waitLive, type Server } from './helpers';

let srv: Server;
test.beforeAll(async () => {
  srv = await startServer({ session: sessions().dash, autoplay: true });
});
test.afterAll(async () => srv.stop());

interface R {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** For every widget in edit mode: handle/bar geometry vs. widget content. */
function measure(page: Page) {
  return page.evaluate(() => {
    const rect = (e: Element) => {
      const r = e.getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height };
    };
    return [...document.querySelectorAll('.cell')].map((cell) => {
      const wgt = cell.querySelector('[data-widget]')!;
      // Visible text-bearing elements of the widget (titles, labels, badges, values).
      const texts = [...wgt.querySelectorAll<HTMLElement>('*')]
        .filter((e) => [...e.childNodes].some((n) => n.nodeType === 3 && n.textContent!.trim()) && e.getClientRects().length)
        .map(rect)
        .filter((r) => r.w > 0 && r.h > 0);
      return {
        id: (wgt as HTMLElement).dataset.widget!,
        bar: rect(cell.querySelector('.edit-bar')!),
        move: rect(cell.querySelector('.handle.move')!),
        resize: rect(cell.querySelector('.handle.resize')!),
        title: rect(cell.querySelector('.edit-title')!),
        wgt: rect(wgt),
        texts,
      };
    });
  });
}

const inter = (a: R, b: R) => a.x < b.x + b.w - 0.5 && b.x < a.x + a.w - 0.5 && a.y < b.y + b.h - 0.5 && b.y < a.y + a.h - 0.5;

for (const [w, h, touch] of [
  [800, 480, false],
  [1280, 800, false],
  [1920, 1080, false],
  [2560, 1440, false],
  [1024, 768, true],
  [480, 800, true],
] as const) {
  test(`edit handles never cover widget content at ${w}x${h}${touch ? ' (touch)' : ''}`, async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, hasTouch: touch, isMobile: touch && w < h });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.slice(0, -1));
    await page.goto(srv.url);
    await waitLive(page);
    for (const profile of ['preset-drive', 'preset-engineer', 'preset-analysis']) {
      await page.selectOption('#profile-select', profile);
      await page.getByRole('button', { name: 'Edit layout' }).click();
      await expect(page.locator('.edit-bar').first()).toBeVisible();
      await page.waitForTimeout(300);
      const cells = await measure(page);
      expect(cells.length).toBeGreaterThan(4);
      for (const c of cells) {
        const where = `${profile} ${c.id}`;
        // The widget starts below the bar; the handles are inside the bar.
        expect(c.wgt.y, where).toBeGreaterThanOrEqual(c.bar.y + c.bar.h - 0.5);
        for (const hnd of [c.move, c.resize]) {
          expect(hnd.y, where).toBeGreaterThanOrEqual(c.bar.y - 0.5);
          expect(hnd.y + hnd.h, where).toBeLessThanOrEqual(c.bar.y + c.bar.h + 0.5);
          // Touch targets stay large enough for the input method.
          expect(hnd.h, where).toBeGreaterThanOrEqual(touch ? 44 : 30);
          expect(hnd.w, where).toBeGreaterThanOrEqual(touch ? 44 : 30);
          for (const t of c.texts) expect(inter(hnd, t), `${where}: handle over text`).toBe(false);
        }
        // The edit title never runs under either handle.
        expect(inter(c.title, c.move) || inter(c.title, c.resize), where).toBe(false);
      }
      await page.getByRole('button', { name: 'Cancel' }).first().click();
      await expect(page.locator('.edit-bar')).toHaveCount(0);
    }
    check();
    await ctx.close();
  });
}
