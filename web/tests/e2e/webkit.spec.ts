// WebKit smoke (S03): load, stream, render Drive without console errors.
import { test, expect } from '@playwright/test';
import { guard, sessions, startServer, waitLifecycle, waitLive, widgetBoxes, assertNoOverlap, shot, expectDarkScheme } from './helpers';

test('WebKit renders Drive and streams', async ({ page }) => {
  const srv = await startServer({ session: sessions().dash, autoplay: true });
  const check = guard(page, srv.url.slice(0, -1));
  await page.goto(srv.url);
  await waitLive(page);
  await waitLifecycle(page, /playing/);
  await expect(page.locator('[data-widget=drive-speed] .num')).not.toHaveText('—');
  assertNoOverlap(await widgetBoxes(page));
  await expectDarkScheme(page);
  // Check console and requests before the screenshot: Playwright's WebKit
  // screenshotter injects a <style> element into the page, which the strict
  // CSP (style-src 'self') correctly refuses and logs as a console error.
  check();
  await shot(page, 'drive');
  await srv.stop();
});
