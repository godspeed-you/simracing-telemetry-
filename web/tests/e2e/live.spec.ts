// SPEC-005A A-N04 (CI part): the existing dashboard on the live native
// source, driven by the SYNTHETIC game (`--acevo-synthetic`). This proves
// the live path of the application; it is not evidence for the real game.
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test, expect, type Page } from '@playwright/test';
import { guard, shot, startServer, waitLifecycle, waitLive, type Server } from './helpers';

type Sim = { tel: { byId: Map<string, { id: string; index: number; canonical_id: string | null; mapping_verified: boolean }>; epoch: number; srcState: { mode: string; source?: { state: string; recording: string } } | null } };
const sim = (p: Page) => p.evaluateHandle(() => (globalThis as unknown as { __simtel: Sim }).__simtel);

test.describe('live native source (synthetic game)', () => {
  let srv: Server;
  let dir: string;
  test.beforeAll(async () => {
    dir = mkdtempSync(join(tmpdir(), 'simtel-e2e-live-'));
    // The "game" starts 4 s after the server, exits at 14 s and returns at 18 s.
    srv = await startServer({
      store: join(dir, 'store'),
      extraArgs: ['--source', 'acevo', '--acevo-synthetic', 'start=4,exit=14,restart=18', '--record', join(dir, 'rec')],
    });
  });
  test.afterAll(async () => srv.stop());

  test('waiting, live values through the existing widgets, disconnect and reconnect', async ({ browser }) => {
    test.setTimeout(90_000);
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const check = guard(page, srv.url.replace(/\/$/, ''));
    await page.goto(srv.url);
    await waitLive(page);
    // --- before the game: live mode, explicit waiting, no value, no replay controls
    await expect(page.getByTestId('source-badge')).toHaveText('LIVE');
    await waitLifecycle(page, 'waiting');
    await expect(page.getByTestId('source-banner')).toContainText('Waiting for the simulator');
    const speed = page.getByRole('group', { name: 'Speed' }).first();
    await expect(speed.locator('.num').first()).toHaveText('—');
    await expect(speed.locator('.badge')).toHaveText('waiting for game');
    await expect(page.getByTestId('live-note')).toContainText('no playback controls');
    await expect(page.getByTestId('recording')).toHaveText('REC');
    await shot(page, 'live-waiting');
    // --- the game runs: the stock Drive layout (motec.* ids) shows native channels
    await waitLifecycle(page, 'live');
    await expect(page.getByTestId('source-banner')).toHaveCount(0);
    await expect.poll(async () => Number(await speed.locator('.num').first().innerText()), { timeout: 10_000 }).toBeGreaterThan(55);
    const v = Number(await speed.locator('.num').first().innerText());
    expect(v).toBeGreaterThan(55);
    expect(v).toBeLessThan(245);
    const info = await (await sim(page)).evaluate((a) => {
      const c = a.tel.byId.get('motec.SPEED');
      const g = a.tel.byId.get('motec.GEAR');
      return { speed: c?.id, canon: c?.canonical_id, verified: c?.mapping_verified, gear: g?.id, steer: a.tel.byId.has('motec.STEERANGLE'), mode: a.tel.srcState?.mode, epoch: a.tel.epoch };
    });
    // resolved by canonical role; the channel keeps its own identity
    expect(info).toMatchObject({ speed: 'acevo.speed', canon: 'vehicle.speed', verified: true, gear: 'acevo.gear', steer: false, mode: 'live' });
    const gear = page.getByRole('group', { name: 'Gear' }).first();
    await expect(gear.locator('.num').first()).toHaveText(/^[1-6]$/);
    // the gear mapping is cross-checked in the ledger: no caveat
    await expect(gear).not.toContainText('unverified');
    // the live map says why it is not available; nothing synthetic is drawn
    const map = page.getByTestId('map-status');
    if (await map.count()) await expect(map.first()).toContainText(/not validated/i);
    await shot(page, 'live-drive');
    // --- the game exits: held values are labelled, never shown as current
    await waitLifecycle(page, 'disconnected');
    await expect(page.getByTestId('source-banner')).toContainText('The simulator is gone');
    await expect(speed.locator('.badge')).toHaveText('game disconnected');
    await shot(page, 'live-disconnected');
    // --- it returns: a new epoch, live values again
    await waitLifecycle(page, 'live');
    const epoch2 = await (await sim(page)).evaluate((a) => a.tel.epoch);
    expect(epoch2).toBeGreaterThan(info.epoch);
    await expect.poll(async () => Number(await speed.locator('.num').first().innerText()), { timeout: 10_000 }).toBeGreaterThan(55);
    await expect(speed.locator('.badge')).toHaveCount(0);
    check();
    await ctx.close();
  });
});
