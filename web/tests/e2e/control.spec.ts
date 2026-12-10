// S05/S09/F210/F211 in the browser: read-only by default, operator pairing,
// replay controls, independent viewers, LAN pairing gate and logout.
import { test, expect, type Page } from '@playwright/test';
import { guard, pairOperator, sessions, shot, startServer, waitLifecycle, waitLive, openControls, type Server } from './helpers';

const st = (p: Page) => p.evaluate(() => (globalThis as { __simtel?: { tel: { srcState: unknown; positionNs: number } } }).__simtel!.tel.srcState as { lifecycle: string; epoch: number; speed: number; position_ns: number; session_id: string | null });

test.describe('local mode with browser control', () => {
  let srv: Server;
  test.beforeAll(async () => {
    srv = await startServer({ session: sessions().dash, control: true });
  });
  test.afterAll(async () => srv.stop());

  test('viewer is read-only; operator pairing enables controls; second viewer is independent', async ({ browser }) => {
    const opCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const op = await opCtx.newPage();
    const check = guard(op, srv.url.slice(0, -1), [/401|Unauthorized/]);
    await op.goto(srv.url);
    await waitLive(op);
    await waitLifecycle(op, /ready/);
    await openControls(op);
    await expect(op.getByRole('button', { name: 'Play replay' })).toBeDisabled();
    await expect(op.getByText('view only')).toBeVisible();
    // Wrong code is rejected.
    await op.getByRole('button', { name: 'Pair…' }).click();
    await op.getByLabel('Pairing code').fill('AAAA-BBBB-CCCC');
    await op.getByRole('button', { name: 'Pair', exact: true }).click();
    await expect(op.getByText('That code is not valid.')).toBeVisible();
    await op.getByRole('button', { name: 'Cancel' }).click();
    await pairOperator(op, srv.operatorCode!);
    await waitLive(op);
    await expect(op.getByRole('button', { name: 'Play replay' })).toBeEnabled();

    const viewCtx = await browser.newContext({ viewport: { width: 800, height: 480 } });
    const viewer = await viewCtx.newPage();
    await viewer.goto(srv.url);
    await waitLive(viewer);

    await op.getByRole('button', { name: 'Play replay' }).click();
    await waitLifecycle(op, /playing/);
    await waitLifecycle(viewer, /playing/);
    await op.getByRole('button', { name: 'Pause replay' }).click();
    await waitLifecycle(viewer, /paused/);
    // Paused values are labelled, never shown as current.
    await expect(viewer.locator('[data-widget=drive-speed] .badge')).toHaveText('paused');
    await op.getByRole('button', { name: 'Play replay' }).click();
    await waitLifecycle(op, /playing/);
    // Speed.
    await op.locator('#speed-select').selectOption('2');
    await expect.poll(async () => (await st(viewer)).speed).toBe(2);
    // Seek (applied on release) bumps the epoch for every viewer.
    const e0 = (await st(viewer)).epoch;
    await op.locator('.controlbar .seek').evaluate((el: HTMLInputElement, v) => {
    el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    el.value = v;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }, String(90e9));
    await expect.poll(async () => (await st(viewer)).epoch).toBeGreaterThan(e0);
    await expect.poll(async () => (await st(viewer)).position_ns).toBeGreaterThan(89e9);
    // Viewer freeze is local only.
    await viewer.getByRole('button', { name: 'Freeze' }).click();
    await expect(viewer.getByTestId('frozen')).toBeVisible();
    await expect(op.getByTestId('frozen')).toHaveCount(0);
    expect((await st(op)).lifecycle).toBe('playing');
    await shot(viewer, 'viewer-frozen');
    await viewer.getByRole('button', { name: 'Live', exact: true }).click();
    // Restart and stop.
    await op.getByRole('button', { name: 'Restart replay' }).click();
    await expect.poll(async () => (await st(viewer)).position_ns).toBeLessThan(30e9);
    await op.getByRole('button', { name: 'Stop replay' }).click();
    await waitLifecycle(viewer, /ready/);
    await shot(op, 'operator-controls');
    // Viewer still cannot control even though another browser can.
    await openControls(viewer);
    await expect(viewer.getByRole('button', { name: 'Play replay' })).toBeDisabled();
    check();
    await opCtx.close();
    await viewCtx.close();
  });

  test('operator selects another session from the catalog; history resets', async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
    const page = await ctx.newPage();
    await page.goto(srv.url);
    await waitLive(page);
    await pairOperator(page, srv.operatorCode!);
    await page.selectOption('#profile-select', 'preset-analysis');
    const catalog = page.locator('[data-widget=ana-catalog]');
    await expect(catalog.locator('li')).toHaveCount(2);
    await expect(catalog.getByText('3 intervals · 3 uncertain').first()).toBeVisible();
    const s = sessions();
    await catalog.locator('li', { hasNotText: 'loaded' }).getByRole('button', { name: /Select session/ }).click();
    await expect.poll(async () => (await st(page)).session_id).toBe(s.small);
    // The small fixture lacks the export-shaped channels the presets bind to.
    await page.selectOption('#profile-select', 'preset-drive');
    await expect(page.locator('[data-widget=drive-speed] .badge')).toHaveText('not in session');
    await expect(page.locator('[data-widget=drive-speed] .num')).toHaveText('—');
    await shot(page, 'unsupported-channels');
    // Back to the dashboard fixture.
    await page.selectOption('#profile-select', 'preset-analysis');
    await catalog.locator('li', { hasNotText: 'loaded' }).getByRole('button', { name: /Select session/ }).click();
    await expect.poll(async () => (await st(page)).session_id).toBe(s.dash);
    await ctx.close();
  });

  test('empty sessions are listed as empty and cannot be selected (catalog rendering)', async ({ page }) => {
    await page.route('**/api/v1/sessions?*', async (route) => {
      const res = await route.fetch();
      const body = await res.json();
      body.items.push({ ...body.items[0], id: 's-0000000000000000', non_empty: false, duration_ns: 0, total_samples: 0, laps: 0, uncertain_laps: 0, car: 'Header Only', overlap: { status: 'possible', with: [body.items[0].id], rule: 'same car and lap-0 boundaries' } });
      body.total += 1;
      await route.fulfill({ response: res, json: body });
    });
    await page.goto(srv.url);
    await waitLive(page);
    await pairOperator(page, srv.operatorCode!);
    await page.getByRole('button', { name: 'Sessions' }).click();
    const item = page.locator('.drawer li', { hasText: 'Header Only' });
    await expect(item.getByText('empty (header only)')).toBeVisible();
    await expect(item.getByText('possible overlap')).toBeVisible();
    await expect(item.getByRole('button', { name: /Select session/ })).toBeDisabled();
    // Escape closes the drawer; the toggle reopens it.
    await page.keyboard.press('Escape');
    await expect(page.getByRole('complementary', { name: 'Sessions drawer' })).toHaveCount(0);
    await page.getByRole('button', { name: 'Sessions' }).click();
    await expect(page.getByRole('complementary', { name: 'Sessions drawer' })).toBeVisible();
  });
});

test.describe('LAN mode', () => {
  let srv: Server;
  test.beforeAll(async () => {
    srv = await startServer({ lan: true, control: true, session: sessions().dash, autoplay: true });
  });
  test.afterAll(async () => srv.stop());

  test('pairing gate, no anonymous catalog, viewer vs operator, logout closes the stream', async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.slice(0, -1), [/401|Unauthorized/]);
    await page.goto(srv.url);
    await expect(page.getByRole('heading', { name: 'Pair this screen' })).toBeVisible();
    await expect(page.locator('[data-widget]')).toHaveCount(0);
    const anon = await page.evaluate(async () => (await fetch('/api/v1/sessions')).status);
    expect(anon).toBe(401);
    await shot(page, 'lan-pairing-gate');
    await page.getByLabel('Pairing code').fill(srv.viewerCode!);
    await page.getByRole('button', { name: 'Pair', exact: true }).click();
    await waitLive(page);
    await waitLifecycle(page, /playing/);
    // Cookie is HttpOnly: invisible to script; nothing secret in storage.
    expect(await page.evaluate(() => document.cookie)).toBe('');
    const storage = await page.evaluate(() => JSON.stringify({ ...localStorage }));
    expect(storage).not.toContain(srv.viewerCode!);
    // Viewer cannot control.
    await openControls(page);
    await expect(page.getByRole('button', { name: 'Pause replay' })).toBeDisabled();
    // Plain-HTTP warning is visible in settings.
    await page.getByRole('button', { name: 'Settings' }).click();
    await expect(page.getByText(/Plain HTTP on the LAN/)).toBeVisible();
    await page.getByRole('button', { name: 'Log out' }).click();
    await expect(page.getByRole('heading', { name: 'Pair this screen' })).toBeVisible();
    // Operator code grants control.
    await page.getByLabel('Pairing code').fill(srv.operatorCode!);
    await page.getByRole('button', { name: 'Pair', exact: true }).click();
    await waitLive(page);
    await openControls(page);
    await expect(page.getByRole('button', { name: 'Pause replay' })).toBeEnabled();
    await page.getByRole('button', { name: 'Pause replay' }).click();
    await waitLifecycle(page, /paused/);
    check();
    await ctx.close();
  });
});
