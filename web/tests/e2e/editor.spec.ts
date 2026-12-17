// S07 editor/profiles: add/configure/move/resize/remove every registry widget,
// keyboard + touch alternatives, collision policy, undo/redo, save/cancel/
// reset, duplicate/rename/delete, reload persistence, corrupt recovery,
// import/export. No replay command is ever sent by editing.
import { test, expect, type Page } from '@playwright/test';
import { assertNoOverlap, guard, sessions, shot, startServer, waitLive, widgetBoxes, type Server } from './helpers';

let srv: Server;
test.beforeAll(async () => {
  srv = await startServer({ session: sessions().dash, autoplay: true, control: true });
});
test.afterAll(async () => srv.stop());

const ALL = ['Numeric value', 'Gear', 'RPM bar', 'Pedal / input bar', 'Time-series plot', 'Source status', 'Session browser', 'Session timeline', 'Data quality', 'Delta (estimated)', 'Tyres', 'Suspension travel', 'G-G scatter'];
// SPEC-003B reference widgets (added in their own test: together with all
// of the above they do not fit the 64-row grid on top of Drive).
const REFERENCE = ['Reference trace', 'Reference events', 'Reference selection', 'Track map'];

async function open(page: Page) {
  await page.goto(srv.url);
  await waitLive(page);
}

async function startEdit(page: Page) {
  await page.getByRole('button', { name: 'Edit layout' }).click();
  await expect(page.getByRole('complementary', { name: 'Layout editor' })).toBeVisible();
}

function noCommands(page: Page): () => void {
  const cmds: string[] = [];
  page.on('request', (r) => {
    if (r.url().includes('/api/v1/replay/commands')) cmds.push(r.url());
  });
  return () => expect(cmds, 'editing must not send replay commands').toEqual([]);
}

test('the reference widgets can be added from the palette', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  const check = guard(page, srv.url.slice(0, -1), [/Failed to load resource/]);
  await open(page);
  await startEdit(page);
  await page.getByLabel('Height').selectOption('scroll');
  const before = (await widgetBoxes(page)).length;
  for (const title of REFERENCE) {
    await page.getByRole('button', { name: new RegExp(`^\\+ ${title}`) }).click();
  }
  const boxes = await widgetBoxes(page);
  expect(boxes.length).toBe(before + REFERENCE.length);
  assertNoOverlap(boxes);
  await expect(page.locator('.unsupported')).toHaveCount(0);
  check();
  await ctx.close();
});

test('editing a preset creates a user copy; every widget can be added, configured and removed', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const page = await ctx.newPage();
  const check = guard(page, srv.url.slice(0, -1), [/Failed to load resource/]);
  const noCmd = noCommands(page);
  await open(page);
  await startEdit(page);
  // Switch the draft to a scrollable layout so every widget fits.
  await page.getByLabel('Height').selectOption('scroll');
  const before = (await widgetBoxes(page)).length;
  for (const title of ALL) {
    await page.getByRole('button', { name: new RegExp(`^\\+ ${title.replace(/[()/]/g, '.')}`) }).click();
  }
  const boxes = await widgetBoxes(page);
  expect(boxes.length).toBe(before + ALL.length);
  assertNoOverlap(boxes);
  // No unsupported tiles: all registry widgets have renderers.
  await expect(page.locator('.unsupported')).toHaveCount(0);
  // Configure the last added widget (G-G) and an added numeric value.
  const numeric = page.locator('.cell').filter({ has: page.locator('[data-type="value.numeric"]') }).last();
  const selected = page.getByRole('region', { name: 'Selected widget' }).getByRole('heading', { level: 3 });
  await expect(async () => {
    await numeric.locator('.edit-overlay').click({ position: { x: 100, y: 60 } });
    await expect(selected).toHaveText('Numeric value', { timeout: 1000 });
  }).toPass();
  await page.getByLabel('Label').fill('Engine speed');
  await page.getByRole('combobox', { name: 'Channel', exact: true }).selectOption('motec.RPMS');
  await page.getByLabel('Decimals').fill('7');
  await page.getByRole('button', { name: 'Apply settings' }).click();
  await expect(page.getByText('number 0–3')).toBeVisible();
  await page.getByLabel('Decimals').fill('0');
  await page.getByRole('button', { name: 'Apply settings' }).click();
  await expect(numeric.locator('.label')).toHaveText('Engine speed');
  await shot(page, 'editor-palette-settings');
  // Remove via button, then undo/redo.
  const n = (await widgetBoxes(page)).length;
  await page.getByRole('button', { name: 'Remove' }).click();
  expect((await widgetBoxes(page)).length).toBe(n - 1);
  await page.getByRole('button', { name: 'Undo' }).click();
  expect((await widgetBoxes(page)).length).toBe(n);
  await page.getByRole('button', { name: 'Redo' }).click();
  expect((await widgetBoxes(page)).length).toBe(n - 1);
  await page.getByLabel('Name').fill('All widgets');
  await page.getByRole('button', { name: 'Save' }).click();
  await expect(page.locator('#profile-select')).toHaveValue(/^p-/);
  await expect(page.locator('#profile-select option:checked')).toHaveText('All widgets');
  // Persisted across reload; presets untouched.
  await page.reload();
  await waitLive(page);
  await expect(page.locator('#profile-select option:checked')).toHaveText('All widgets');
  expect((await widgetBoxes(page)).length).toBe(n - 1);
  await page.selectOption('#profile-select', 'preset-drive');
  expect((await widgetBoxes(page)).length).toBe(8); // Drive incl. the track map (CR-018)
  noCmd();
  check();
  await ctx.close();
});

test('keyboard: move, resize, collision rejection, delete; cancel discards', async ({ page }) => {
  await open(page);
  const initial = (await widgetBoxes(page)).find((b) => b.id === 'drive-speed')!;
  await startEdit(page);
  const speed = page.locator('.cell').filter({ has: page.locator('[data-widget=drive-speed]') }).locator('.edit-overlay');
  await speed.focus();
  const r0 = (await widgetBoxes(page)).find((b) => b.id === 'drive-speed')!;
  const place0 = await speed.getAttribute('aria-label');
  expect(place0).toMatch(/at column 1, row 1, /);
  // Moving right collides with Gear: rejected, grid placement retained.
  await page.keyboard.press('ArrowRight');
  await expect(page.getByText(/cannot place there/)).toBeVisible();
  expect(await speed.getAttribute('aria-label')).toBe(place0);
  // Shrink then move.
  await page.keyboard.press('Shift+ArrowLeft');
  await page.keyboard.press('Shift+ArrowUp');
  await page.keyboard.press('ArrowRight');
  const r1 = (await widgetBoxes(page)).find((b) => b.id === 'drive-speed')!;
  expect(r1.w).toBeLessThan(r0.w);
  expect(r1.x).toBeGreaterThan(r0.x);
  assertNoOverlap(await widgetBoxes(page));
  await page.keyboard.press('Delete');
  expect((await widgetBoxes(page)).some((b) => b.id === 'drive-speed')).toBe(false);
  page.once('dialog', (d) => d.accept());
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('complementary', { name: 'Layout editor' })).toHaveCount(0);
  // The grid re-measures its container after the panel closes (ResizeObserver;
  // WebKit delivers it a few frames later than Chromium), so poll for the
  // settled layout.
  await expect.poll(async () => (await widgetBoxes(page)).find((b) => b.id === 'drive-speed')).toEqual(initial);
  await expect(page.locator('#profile-select')).toHaveValue('preset-drive');
});

test('mouse drag move/resize with snap and invalid-drop rollback', async ({ page }) => {
  await open(page);
  await startEdit(page);
  const handle = (id: string, kind: string) => page.locator('.cell').filter({ has: page.locator(`[data-widget=${id}]`) }).getByRole('button', { name: `Drag to ${kind}` });
  // Make room: shrink the trace from 9 to 5 rows by dragging its resize handle up.
  const t0 = (await widgetBoxes(page)).find((b) => b.id === 'drive-trace')!;
  const rh = await handle('drive-trace', 'resize').boundingBox();
  await page.mouse.move(rh!.x + 10, rh!.y + 10);
  await page.mouse.down();
  // Distances from the cell (grid area): the widget box starts below the
  // edit bar (CR-007). 45 % of the 9-row cell snaps to 4 rows.
  const tc = (await page.locator('.cell').filter({ has: page.locator('[data-widget=drive-trace]') }).boundingBox())!;
  await page.mouse.move(rh!.x + 10, rh!.y + 10 - tc.height * 0.45, { steps: 8 });
  await expect(page.locator('.ghost')).toBeVisible();
  await page.mouse.up();
  const t1 = (await widgetBoxes(page)).find((b) => b.id === 'drive-trace')!;
  expect(t1.h).toBeLessThan(t0.h);
  // Drop the brake bar onto the throttle bar: invalid, rolled back.
  const b0 = (await widgetBoxes(page)).find((b) => b.id === 'drive-brake')!;
  const mh = await handle('drive-brake', 'move').boundingBox();
  await page.mouse.move(mh!.x + 10, mh!.y + 10);
  await page.mouse.down();
  await page.mouse.move(mh!.x - b0.w / 2, mh!.y + 10, { steps: 8 });
  await expect(page.locator('.ghost.bad')).toBeVisible();
  await page.mouse.up();
  expect((await widgetBoxes(page)).find((b) => b.id === 'drive-brake')).toEqual(b0);
  await expect(page.getByText(/returned to its original place/)).toBeVisible();
  // Valid move into the rows freed below the shortened trace. Measured
  // from the brake's cell top: in edit mode the widget starts below the
  // handle bar (CR-007), the cell (grid area) does not.
  const bc = (await page.locator('.cell').filter({ has: page.locator('[data-widget=drive-brake]') }).boundingBox())!;
  const dy = t1.y + t1.h + 6 - bc.y;
  await page.mouse.move(mh!.x + 10, mh!.y + 10);
  await page.mouse.down();
  await page.mouse.move(mh!.x + 10, mh!.y + 10 + dy, { steps: 8 });
  await expect(page.locator('.ghost:not(.bad)')).toBeVisible();
  await page.mouse.up();
  const b1 = (await widgetBoxes(page)).find((b) => b.id === 'drive-brake')!;
  expect(b1.y).toBeGreaterThan(b0.y);
  assertNoOverlap(await widgetBoxes(page));
});

test('touch: drag handles work with touch pointers; tap selects', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, hasTouch: true });
  const page = await ctx.newPage();
  await open(page);
  await startEdit(page);
  const cell = page.locator('.cell').filter({ has: page.locator('[data-widget=drive-trace]') });
  await cell.locator('.edit-overlay').tap({ position: { x: 200, y: 80 } });
  await expect(cell).toHaveClass(/selected/);
  const h = cell.getByRole('button', { name: 'Drag to resize' });
  const bb = (await h.boundingBox())!;
  const t0 = (await widgetBoxes(page)).find((b) => b.id === 'drive-trace')!;
  const at = (y: number) => ({ pointerId: 7, pointerType: 'touch', isPrimary: true, clientX: bb.x + 20, clientY: y, bubbles: true });
  await h.dispatchEvent('pointerdown', at(bb.y + 20));
  for (let k = 1; k <= 6; k++) await h.dispatchEvent('pointermove', at(bb.y + 20 - (k * t0.h * 0.4) / 6));
  await h.dispatchEvent('pointerup', at(bb.y + 20 - t0.h * 0.4));
  const t1 = (await widgetBoxes(page)).find((b) => b.id === 'drive-trace')!;
  expect(t1.h).toBeLessThan(t0.h);
  // Explicit button alternative (no drag needed).
  await page.getByRole('button', { name: 'Taller' }).tap();
  const t2 = (await widgetBoxes(page)).find((b) => b.id === 'drive-trace')!;
  expect(t2.h).toBeGreaterThan(t1.h);
  await ctx.close();
});

test('profiles: duplicate, rename, delete, export/import, malicious import rejected', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Settings' }).click();
  const panel = page.getByRole('complementary', { name: 'Settings' });
  await panel.locator('li', { hasText: 'Engineer (preset)' }).getByRole('button', { name: 'Duplicate' }).click();
  await expect(panel.locator('li', { hasText: 'Engineer copy' })).toBeVisible();
  const row = panel.locator('li', { hasText: 'Engineer copy' });
  await row.getByRole('button', { name: 'Rename' }).click();
  await panel.getByLabel('New name').fill('Pit wall');
  await panel.getByRole('button', { name: 'OK' }).click();
  await expect(panel.locator('li', { hasText: 'Pit wall' })).toBeVisible();
  await panel.locator('li', { hasText: 'Pit wall' }).getByRole('button', { name: 'Export' }).click();
  const text = await panel.locator('#export-text').inputValue();
  expect(text).toContain('"format": "simtel-layout"');
  expect(text).not.toMatch(/csrf|cookie|operator|\/home\/|\\\\Users/i);
  await panel.getByLabel('Layout JSON to import').fill(text);
  await panel.getByRole('button', { name: 'Import as new layout' }).click();
  await expect(panel.getByText('Imported as a new layout.')).toBeVisible();
  await expect(panel.locator('li', { hasText: 'Pit wall 2' })).toBeVisible();
  // Malicious payloads are rejected without side effects.
  const evil = JSON.parse(text);
  evil.profile.variants.wide.widgets[0].config = { title: '<img src=x onerror=alert(1)>', channels: ['motec.SPEED'], window_s: 20, legend: true, y_min: null, y_max: null, extra: { a: { b: { c: { d: 1 } } } } };
  await panel.getByLabel('Layout JSON to import').fill(JSON.stringify(evil));
  await panel.getByRole('button', { name: 'Import as new layout' }).click();
  await expect(panel.getByText(/nested too deeply/)).toBeVisible();
  await panel.getByLabel('Layout JSON to import').fill('{"format":"simtel-layout","schema":99,"profile":{}}');
  await panel.getByRole('button', { name: 'Import as new layout' }).click();
  await expect(panel.getByText(/schema 99 is not supported/)).toBeVisible();
  // XSS-shaped text is rendered as text, never HTML.
  evil.profile.variants.wide.widgets[0].config = { title: '<img src=x onerror=alert(1)>', channels: ['motec.SPEED'], window_s: 20, legend: true, y_min: null, y_max: null };
  evil.profile.name = '<b>bold</b>';
  await panel.getByLabel('Layout JSON to import').fill(JSON.stringify(evil));
  await panel.getByRole('button', { name: 'Import as new layout' }).click();
  await expect(panel.locator('li', { hasText: '<b>bold</b>' })).toBeVisible();
  await panel.locator('li', { hasText: '<b>bold</b>' }).getByRole('button', { name: 'Use' }).click();
  await page.setViewportSize({ width: 1920, height: 1080 });
  await expect(page.getByText('<img src=x onerror=alert(1)>')).toBeVisible();
  expect(await page.locator('img').count()).toBe(0);
  // Delete.
  page.once('dialog', (d) => d.accept());
  await panel.locator('li', { hasText: 'Pit wall 2' }).getByRole('button', { name: 'Delete' }).click();
  await expect(panel.locator('li', { hasText: 'Pit wall 2' })).toHaveCount(0);
});

test('corrupt stored profiles fall back to presets with recovery', async ({ page }) => {
  await page.goto(srv.url);
  await page.evaluate(() => {
    localStorage.setItem('simtel.profiles.v1', '{"schema":1,"profiles":[{"id":"p-bad"');
    localStorage.setItem('simtel.active.v1', 'p-bad');
  });
  await page.reload();
  await waitLive(page);
  await expect(page.locator('#profile-select')).toHaveValue('preset-drive');
  expect((await widgetBoxes(page)).length).toBe(8); // Drive incl. the track map (CR-018)
  await page.getByRole('button', { name: 'Settings' }).click();
  await expect(page.getByText(/Saved profiles could not be read/)).toBeVisible();
  await page.getByRole('button', { name: 'Show recovery data' }).click();
  await expect(page.locator('#export-text')).toHaveValue('{"schema":1,"profiles":[{"id":"p-bad"');
  await page.getByRole('button', { name: 'Discard recovery data' }).click();
  expect(await page.evaluate(() => localStorage.getItem('simtel.recovery.v1'))).toBeNull();
});

test('breakpoint variants: editing compact keeps wide; unknown widget keeps settings', async ({ page }) => {
  await page.goto(srv.url);
  await page.evaluate(() => {
    const p = {
      schema: 1,
      id: 'p-future',
      name: 'Future',
      origin: null,
      builtin: false,
      updated: 0,
      variants: {
        wide: { mode: 'scroll', rows: 12, widgets: [{ id: 'w-future', type: 'coach.corner', version: 3, x: 0, y: 0, w: 6, h: 6, config: { keep: true } }, { id: 'w-num', type: 'value.numeric', version: 1, x: 6, y: 0, w: 6, h: 6, config: { channel: 'motec.SPEED', label: 'Speed', unit: '', decimals: 0, min: null, max: null } }] },
      },
    };
    localStorage.setItem('simtel.profiles.v1', JSON.stringify({ schema: 1, profiles: [p] }));
    localStorage.setItem('simtel.active.v1', 'p-future');
  });
  await page.reload();
  await waitLive(page);
  await expect(page.locator('.unsupported')).toContainText('coach.corner');
  await shot(page, 'unsupported-widget');
  await startEdit(page);
  await page.getByRole('radio', { name: /compact/ }).click();
  await page.locator('.cell').filter({ has: page.locator('[data-widget=w-num]') }).locator('.edit-overlay').focus();
  await page.keyboard.press('Shift+ArrowLeft');
  await page.getByRole('button', { name: 'Save' }).click();
  const stored = await page.evaluate(() => JSON.parse(localStorage.getItem('simtel.profiles.v1')!).profiles[0]);
  expect(stored.variants.wide.widgets[1].w).toBe(6);
  expect(stored.variants.compact.widgets.find((w: { id: string }) => w.id === 'w-num').w).toBe(5);
  expect(stored.variants.wide.widgets[0].config).toEqual({ keep: true });
});
