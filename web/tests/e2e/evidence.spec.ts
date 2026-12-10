// DASHBOARD-002 "Evidence deliverables": editor (palette + settings),
// unsupported-channel and reconnect states at every required landscape
// viewport. Geometry and behaviour are asserted in the other specs; this one
// asserts the visible state of each screenshot.
import { test, expect } from '@playwright/test';
import { sessions, shot, startServer, waitLifecycle, waitLive } from './helpers';

for (const [w, h] of [
  [800, 480],
  [1280, 800],
  [1920, 1080],
  [2560, 1440],
] as const) {
  test(`editor, unsupported and reconnect states at ${w}x${h}`, async ({ browser }) => {
    test.setTimeout(90_000);
    const ctx = await browser.newContext({ viewport: { width: w, height: h } });
    const page = await ctx.newPage();
    // Small fixture: Drive's export-shaped channels are not in this session.
    const srv = await startServer({ session: sessions().small, autoplay: true });
    try {
      await page.goto(srv.url);
      await waitLive(page);
      await waitLifecycle(page, /playing/);
      await expect(page.locator('[data-widget=drive-speed] .badge')).toHaveText('not in session');
      await shot(page, 'state-unsupported-channels');
      // Editor with palette and the selected widget's settings.
      await page.getByRole('button', { name: 'Edit layout' }).click();
      await expect(page.getByRole('complementary', { name: 'Layout editor' })).toBeVisible();
      await page.locator('.cell .edit-overlay').first().click({ position: { x: 20, y: 20 } });
      await expect(page.getByRole('region', { name: 'Selected widget' })).toBeVisible();
      await shot(page, 'state-editor');
      // On short screens the panel scrolls: capture palette and settings too.
      const panel = page.getByRole('complementary', { name: 'Layout editor' });
      // Scroll so the first palette category list sits at the top of the panel.
      await panel.locator('ul.palette').first().evaluate((el) => el.scrollIntoView({ block: 'start' }));
      await expect(panel.locator('ul.palette').first()).toBeInViewport();
      await shot(page, 'state-editor-palette');
      await panel.getByRole('region', { name: 'Selected widget' }).evaluate((el) => el.scrollIntoView({ block: 'start' }));
      await expect(panel.getByRole('region', { name: 'Selected widget' }).getByRole('heading', { level: 3 })).toBeInViewport();
      await shot(page, 'state-editor-settings');
      await page.getByRole('button', { name: 'Cancel' }).first().click();
      // Reconnect state.
      await srv.stop();
      await expect(page.getByText(/Disconnected — reconnecting automatically/)).toBeVisible({ timeout: 10_000 });
      await expect(page.getByTestId('conn')).toHaveText('Reconnecting…');
      await expect(page.getByRole('banner', { name: 'Status' })).not.toContainText('data ok');
      await expect(page.getByRole('banner', { name: 'Status' })).toContainText('no current data');
      await shot(page, 'state-reconnecting');
    } finally {
      await srv.stop();
      await ctx.close();
    }
  });
}
