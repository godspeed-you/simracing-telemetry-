// R11 (CR-017, ADR-0009): four-digit PIN pairing in the browser: keypad
// and physical keyboard, correction, automatic submission, wrong / locked
// / expired feedback, local rearm, the LAN gate and reconnection without
// a new PIN. Screenshots show only masked digits (no PIN is visible).

import { test, expect, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { enterPin, guard, privateIpv4, sessions, shot, startServer, waitLive, openControls, type Server } from './helpers';
import { simtelBin } from './bin';

function otherPin(...used: (string | null)[]): string {
  for (let n = 0; n < 10_000; n++) {
    const p = String(n).padStart(4, '0');
    if (!used.includes(p)) return p;
  }
  throw new Error('no PIN');
}

async function openPin(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Pair…' }).click();
  await expect(page.getByTestId('pin-slots')).toBeVisible();
}

// Chrome reports that COOP is ignored on a plain-HTTP LAN address (not on
// localhost); expected for the documented plain-HTTP LAN mode.
const ALLOW = [/Failed to load resource/, /Cross-Origin-Opener-Policy header has been ignored/];

// PIN tests share the fixture store and its admin file: one at a time.
test.describe.configure({ mode: 'serial' });

test.describe('operator PIN (loopback, --browser-control)', () => {
  let srv: Server;
  test.beforeEach(async () => {
    srv = await startServer({ control: true, pairing: 'pin', session: sessions().dash });
    expect(srv.pairingMode).toBe('pin');
    expect(srv.operatorCode).toMatch(/^\d{4}$/);
  });
  test.afterEach(async () => {
    await srv.stop();
  });

  test('keypad entry with correction, wrong PIN, then the operator PIN', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    const check = guard(page, srv.url.slice(0, -1), ALLOW);
    await page.goto(srv.url);
    await waitLive(page);
    await openPin(page);
    const pad = page.getByRole('dialog');
    // touch-size keys
    const box = await pad.getByRole('button', { name: '5', exact: true }).boundingBox();
    expect(box!.height).toBeGreaterThanOrEqual(44);
    // three digits, delete one: two remain
    await enterPin(page, '123');
    await pad.getByRole('button', { name: 'Delete last digit' }).click();
    await expect(pad.getByTestId('pin-slots')).toHaveAttribute('aria-label', /2 of 4/);
    await shot(page, 'pairing-entry');
    await pad.getByRole('button', { name: 'Clear' }).click();
    await expect(pad.getByTestId('pin-slots')).toHaveAttribute('aria-label', /0 of 4/);
    // a wrong PIN submits automatically at the fourth digit and is refused
    await enterPin(page, otherPin(srv.operatorCode));
    await expect(pad.getByTestId('pin-error')).toContainText('Wrong PIN');
    await expect(pad.getByTestId('pin-slots')).toHaveAttribute('aria-label', /0 of 4/);
    await shot(page, 'pairing-wrong');
    // the operator PIN pairs (the role comes from the PIN)
    await enterPin(page, srv.operatorCode!);
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await openControls(page);
    await expect(page.getByRole('button', { name: 'Play replay' })).toBeEnabled();
    // a reload reuses the session: no new PIN
    await page.reload();
    await waitLive(page);
    await openControls(page);
    await expect(page.getByRole('button', { name: 'Play replay' })).toBeEnabled();
    check();
  });

  test('physical keyboard entry, per-device limit and local rearm', async ({ page }) => {
    const check = guard(page, srv.url.slice(0, -1), ALLOW);
    await page.goto(srv.url);
    await waitLive(page);
    await openPin(page);
    const pad = page.getByRole('dialog');
    const wrong = otherPin(srv.operatorCode);
    for (let k = 1; k <= 3; k++) {
      await enterPin(page, wrong, 'keyboard');
      // wait until this attempt has been answered before the next one
      await expect(pad).toHaveAttribute('data-attempts', String(k));
      await expect(pad.getByTestId('pin-error')).toContainText('Wrong PIN');
    }
    // fourth attempt from this device: refused before evaluation
    await enterPin(page, srv.operatorCode!, 'keyboard');
    await expect(pad).toHaveAttribute('data-attempts', '4');
    await expect(pad.getByTestId('pin-error')).toContainText('Too many wrong PINs');
    // the owner starts pairing again on the server computer
    const out = execFileSync(simtelBin(), ['pairing', 'rearm', '--store', srv.store, '--json'], { encoding: 'utf8' });
    const pin = (JSON.parse(out) as { operator_pin: string }).operator_pin;
    expect(pin).toMatch(/^\d{4}$/);
    await enterPin(page, pin, 'keyboard');
    await expect(page.getByRole('dialog')).toHaveCount(0);
    check();
  });

  test('locked and expired pairing are explained; keypad disabled', async ({ page }) => {
    for (const state of ['locked', 'expired'] as const) {
      await page.route('**/api/v1/auth/session', async (route) => {
        const r = await route.fetch();
        const j = (await r.json()) as Record<string, unknown>;
        j.pairing = { mode: 'pin', state, expires_in_s: null };
        await route.fulfill({ response: r, json: j });
      });
      await page.setViewportSize({ width: 800, height: 480 });
      await page.goto(srv.url);
      await waitLive(page);
      await openPin(page);
      const pad = page.getByRole('dialog');
      await expect(pad.getByTestId('pin-error')).toContainText(state === 'locked' ? 'locked' : 'ended');
      await expect(pad.getByTestId('pin-error')).toContainText('simtel pairing rearm');
      await expect(pad.getByRole('button', { name: '1', exact: true })).toBeDisabled();
      await shot(page, `pairing-${state}`);
      await page.unroute('**/api/v1/auth/session');
    }
  });
});

test.describe('viewer PIN gate (private LAN bind)', () => {
  const ip = privateIpv4();
  test.skip(!ip, 'this machine has no private IPv4 address');
  let srv: Server;
  test.beforeEach(async () => {
    srv = await startServer({ lanPrivate: ip!, control: true, pairing: 'pin' });
  });
  test.afterEach(async () => {
    await srv.stop();
  });

  for (const vp of [
    { width: 800, height: 480 },
    { width: 1280, height: 800 },
    { width: 1920, height: 1080 },
    { width: 480, height: 800 },
  ]) {
    test(`gate at ${vp.width}x${vp.height}: screenshots (DPR 1 and 2)`, async ({ browser }) => {
      for (const dpr of [1, 2]) {
        const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: dpr });
        const page = await ctx.newPage();
        await page.goto(srv.url);
        await expect(page.getByRole('heading', { name: 'Pair this screen' })).toBeVisible();
        // the whole pad is visible without scrolling
        const keys = page.getByRole('group', { name: 'Keypad' });
        const kb = await keys.boundingBox();
        expect(kb!.y + kb!.height).toBeLessThanOrEqual(vp.height + 1);
        await enterPin(page, '12');
        await shot(page, 'pairing-gate');
        await ctx.close();
      }
    });
  }

  test('viewer PIN pairs, the session survives reloads, the PIN is single-use', async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.slice(0, -1), ALLOW);
    await page.goto(srv.url);
    await expect(page.getByRole('heading', { name: 'Pair this screen' })).toBeVisible();
    await enterPin(page, srv.viewerCode!, 'keyboard');
    await waitLive(page);
    // viewer: no replay control
    await openControls(page);
    await expect(page.getByRole('button', { name: 'Play replay' })).toBeDisabled();
    for (let k = 0; k < 2; k++) {
      await page.reload();
      await waitLive(page);
    }
    check();
    // a second device cannot reuse the viewer PIN
    const ctx2 = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const p2 = await ctx2.newPage();
    await p2.goto(srv.url);
    await enterPin(p2, srv.viewerCode!);
    await expect(p2.getByTestId('pin-error')).toContainText('Wrong PIN');
    await ctx.close();
    await ctx2.close();
  });
});
