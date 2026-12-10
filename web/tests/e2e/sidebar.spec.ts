// CR-006 (DASHBOARD-002): collapsible sidebar. Collapsing gives the width
// to the graph workspace without a placeholder column; the state persists
// per profile; compact and portrait screens use a drawer; keyboard and touch
// work; session, plot history, zoom and cursor survive; custom profiles get
// the same behaviour through the generic layout field.
import { test, expect, type Page } from '@playwright/test';
import { assertNoOverlap, guard, sessions, startServer, waitLifecycle, waitLive, widgetBoxes, type Server } from './helpers';

let srv: Server;
test.beforeAll(async () => {
  srv = await startServer({ session: sessions().dash, autoplay: true });
});
test.afterAll(async () => srv.stop());

type Sim = {
  view: { spanNs: number | null; cursor: { t: number; pinned: boolean } | null; frozen: boolean; zoom: (f: number, w: number) => void };
  tel: { rings: Map<number, { length?: number; len?: number; size?: number }>; srcState: { session_id: string | null; epoch: number } | null };
  profiles: { activeId: string };
};

/** View state that must survive a sidebar toggle. */
function viewState(page: Page) {
  return page.evaluate(() => {
    const s = (globalThis as unknown as { __simtel: Sim }).__simtel;
    return { spanNs: s.view.spanNs, cursor: s.view.cursor, frozen: s.view.frozen, session: s.tel.srcState?.session_id ?? null, epoch: s.tel.srcState?.epoch ?? null };
  });
}

async function analysis(page: Page) {
  await page.goto(srv.url);
  await waitLive(page);
  await waitLifecycle(page, /playing/);
  await page.selectOption('#profile-select', 'preset-analysis');
  await expect(page.locator('[data-widget=ana-speed] canvas')).toBeVisible();
  await page.waitForTimeout(800);
}

const box = async (page: Page, id: string) => (await widgetBoxes(page)).find((b) => b.id === id);
const gridBox = (page: Page) => page.locator('#dash-grid').boundingBox();

test('wide: collapse widens the plots, keeps state and DOM, persists per profile', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  const check = guard(page, srv.url.slice(0, -1));
  await analysis(page);
  const toggle = page.getByTestId('sidebar-toggle');
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await expect(toggle).toHaveAccessibleName('Hide sidebar');
  const speed0 = (await box(page, 'ana-speed'))!;
  expect(await box(page, 'ana-catalog')).toBeTruthy();
  // Zoom, pin a cursor and freeze: all must survive the toggle.
  const canvas = page.locator('[data-widget=ana-speed] canvas');
  const cb = (await canvas.boundingBox())!;
  await page.mouse.dblclick(cb.x + cb.width * 0.8, cb.y + cb.height / 2);
  await page.evaluate(() => (globalThis as unknown as { __simtel: Sim }).__simtel.view.zoom(0.5, 60e9));
  await page.getByRole('button', { name: 'Freeze' }).click();
  const before = await viewState(page);
  expect(before.cursor?.pinned).toBe(true);
  expect(before.spanNs).not.toBeNull();
  expect(before.frozen).toBe(true);
  // Mark the plot's DOM node: it must not be re-created (history and
  // canvas state stay with the same component instance).
  await page.locator('[data-widget=ana-speed]').evaluate((e) => ((e as unknown as { __mark: number }).__mark = 42));
  // Keyboard operation.
  await toggle.focus();
  await page.keyboard.press('Enter');
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await expect(toggle).toHaveAccessibleName('Show sidebar');
  await expect(page.locator('[data-widget=ana-catalog]')).toHaveCount(0);
  await expect(page.locator('[data-widget=ana-quality]')).toHaveCount(0);
  await page.waitForTimeout(300);
  const g = (await gridBox(page))!;
  const speed1 = (await box(page, 'ana-speed'))!;
  // The plots take the whole width: no empty placeholder column on the left.
  expect(speed1.w).toBeGreaterThan(speed0.w * 1.2);
  expect(speed1.x - g.x).toBeLessThanOrEqual(2);
  expect(g.x + g.width - (speed1.x + speed1.w)).toBeLessThanOrEqual(2);
  assertNoOverlap(await widgetBoxes(page));
  expect(await page.locator('[data-widget=ana-speed]').evaluate((e) => (e as unknown as { __mark?: number }).__mark)).toBe(42);
  // The canvas backing store follows the new width.
  await expect.poll(async () => page.locator('[data-widget=ana-speed] canvas').evaluate((c: HTMLCanvasElement) => Math.abs(c.width - Math.round(c.getBoundingClientRect().width * Math.min(2, devicePixelRatio))))).toBeLessThanOrEqual(1);
  expect(await viewState(page)).toEqual(before);
  // Expand again: same layout as before, state still intact.
  await page.keyboard.press('Enter');
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('[data-widget=ana-catalog]')).toBeVisible();
  await expect.poll(async () => (await box(page, 'ana-speed'))!.w).toBeCloseTo(speed0.w, 0);
  expect(await viewState(page)).toEqual(before);
  // Collapse, reload: the state is remembered for this profile only.
  await page.getByRole('button', { name: 'Live', exact: true }).click();
  await toggle.click();
  await page.reload();
  await waitLive(page);
  await expect(page.locator('#profile-select')).toHaveValue('preset-analysis');
  await expect(page.getByTestId('sidebar-toggle')).toHaveAttribute('aria-expanded', 'false');
  await expect(page.locator('[data-widget=ana-catalog]')).toHaveCount(0);
  // Profiles without a sidebar show no toggle.
  await page.selectOption('#profile-select', 'preset-engineer');
  await expect(page.getByTestId('sidebar-toggle')).toHaveCount(0);
  await page.selectOption('#profile-select', 'preset-analysis');
  await expect(page.getByTestId('sidebar-toggle')).toHaveAttribute('aria-expanded', 'false');
  // Editing shows the full layout including the sidebar, then restores.
  await page.getByRole('button', { name: 'Edit layout' }).click();
  await expect(page.locator('[data-widget=ana-catalog]')).toBeVisible();
  await expect(page.locator('#ed-sidebar')).toHaveValue('3');
  await page.getByRole('button', { name: 'Cancel' }).first().click();
  await expect(page.locator('[data-widget=ana-catalog]')).toHaveCount(0);
  check();
  await ctx.close();
});

test('custom profile: the editor adds a sidebar to any layout; state is per profile', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await ctx.newPage();
  const check = guard(page, srv.url.slice(0, -1));
  await page.goto(srv.url);
  await waitLive(page);
  await page.selectOption('#profile-select', 'preset-engineer');
  await page.getByRole('button', { name: 'Edit layout' }).click();
  // Engineer's traces span the left 8 columns: any left sidebar (at most 6
  // columns) would cut them, so the editor refuses and keeps the layout.
  await page.selectOption('#ed-sidebar', '4');
  await expect(page.getByText(/crosses column 4/)).toBeVisible();
  await expect(page.locator('#ed-sidebar')).toHaveValue('0');
  await page.getByRole('button', { name: 'Cancel' }).first().click();
  // Start from Analysis, remove its sidebar, save as a custom layout, then
  // add it back in a second edit: the generic field drives everything.
  await page.selectOption('#profile-select', 'preset-analysis');
  await page.getByRole('button', { name: 'Edit layout' }).click();
  await page.locator('#ed-name').fill('Analysis custom');
  await page.selectOption('#ed-sidebar', '0');
  await page.getByRole('button', { name: 'Save' }).click();
  await expect(page.getByRole('complementary', { name: 'Layout editor' })).toHaveCount(0);
  await expect(page.getByTestId('sidebar-toggle')).toHaveCount(0);
  await page.getByRole('button', { name: 'Edit layout' }).click();
  await page.selectOption('#ed-sidebar', '3');
  await page.getByRole('button', { name: 'Save' }).click();
  const toggle = page.getByTestId('sidebar-toggle');
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await toggle.click();
  await expect(page.locator('[data-widget=ana-catalog]')).toHaveCount(0);
  // The preset keeps its own (expanded) state.
  await page.selectOption('#profile-select', 'preset-analysis');
  await expect(page.getByTestId('sidebar-toggle')).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('[data-widget=ana-catalog]')).toBeVisible();
  check();
  await ctx.close();
});

for (const [w, h, label] of [
  [1024, 768, 'tablet'],
  [800, 480, 'compact'],
  [480, 800, 'portrait'],
] as const) {
  test(`${label} ${w}x${h}: plots use the full width, sidebar opens as a drawer by touch`, async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, hasTouch: true, isMobile: label === 'portrait' });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.slice(0, -1));
    await analysis(page);
    const toggle = page.getByTestId('sidebar-toggle');
    await expect(toggle).toBeVisible();
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    // Drawer closed: the session list is not taking width from the plots.
    await expect(page.locator('#dash-grid [data-widget=ana-catalog]')).toHaveCount(0);
    const g = (await gridBox(page))!;
    const sp = (await box(page, 'ana-speed'))!;
    expect(sp.x - g.x).toBeLessThanOrEqual(2);
    expect(sp.w).toBeGreaterThanOrEqual(g.width - 4 - 20); // minus a possible scrollbar
    const before = await viewState(page);
    await toggle.tap();
    const drawer = page.getByRole('complementary', { name: 'Sidebar drawer' });
    await expect(drawer).toBeVisible();
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await expect(drawer.locator('[data-widget=ana-catalog]')).toBeVisible();
    await expect(drawer.locator('[data-widget=ana-quality]')).toBeVisible();
    const sw = await page.evaluate(() => document.documentElement.scrollWidth);
    expect(sw).toBeLessThanOrEqual(w);
    // Close by touch, reopen, close with Escape (keyboard).
    await drawer.getByRole('button', { name: 'Close' }).tap();
    await expect(drawer).toHaveCount(0);
    await toggle.tap();
    await expect(drawer).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(drawer).toHaveCount(0);
    const after = await viewState(page);
    expect(after.session).toBe(before.session);
    expect(after.epoch).toBe(before.epoch);
    // Growing to a wide screen closes the drawer and shows the sidebar inline.
    await toggle.tap();
    await expect(drawer).toBeVisible();
    await page.setViewportSize({ width: 1600, height: 900 });
    await expect(drawer).toHaveCount(0);
    await expect(page.locator('#dash-grid [data-widget=ana-catalog]')).toBeVisible();
    check();
    await ctx.close();
  });
}
