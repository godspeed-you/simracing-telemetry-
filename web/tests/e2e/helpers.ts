import { spawn, type ChildProcess, execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { networkInterfaces } from 'node:os';
import { createInterface } from 'node:readline';
import { expect, type Page, type BrowserContext } from '@playwright/test';
import { simtelBin } from './bin';

export interface Fixture {
  store: string;
  sessions: string[];
}

export function fixture(): Fixture {
  const dir = process.env.SIMTEL_E2E_DIR;
  if (!dir) throw new Error('global setup did not run');
  return JSON.parse(readFileSync(join(dir, 'fixture.json'), 'utf8')) as Fixture;
}

/** Session IDs: dashboard fixture (export-shaped names) and small fixture. */
export function sessions(): { dash: string; small: string } {
  const f = fixture();
  const bin = simtelBin();
  const out = JSON.parse(execFileSync(bin, ['list', '--store', f.store, '--json'], { encoding: 'utf8' })) as unknown;
  const items = (Array.isArray(out) ? out : (out as { sessions: unknown[] }).sessions) as { id: string; duration_s?: number }[];
  // The dashboard fixture is the longer one (120 s vs 12 s).
  const sorted = [...items].sort((a, b) => (b.duration_s ?? 0) - (a.duration_s ?? 0));
  return { dash: sorted[0]!.id, small: sorted[1]!.id };
}

export interface ServerOpts {
  lan?: boolean;
  control?: boolean;
  session?: string | null;
  autoplay?: boolean;
  speed?: number;
  port?: number;
  maxClients?: number;
  /** Store directory override (private real-data runs only). */
  store?: string;
  /** Pairing mode (default `code`: the SPEC-002/003 suites pair several
   * browsers with one code; PIN mode is tested in pairing.spec.ts). */
  pairing?: 'pin' | 'code';
  /** LAN mode on this machine's private IPv4 address (PIN-capable). */
  lanPrivate?: string;
  /** Further `simtel serve` arguments (e.g. --synthetic-field). */
  extraArgs?: string[];
}

/** A private IPv4 address of this machine, or null. */
export function privateIpv4(): string | null {
  for (const list of Object.values(networkInterfaces())) {
    for (const a of list ?? []) {
      if (a.family !== 'IPv4' || a.internal) continue;
      const [x, y] = a.address.split('.').map(Number) as [number, number];
      if (x === 10 || (x === 172 && y >= 16 && y <= 31) || (x === 192 && y === 168)) return a.address;
    }
  }
  return null;
}

export interface Server {
  url: string;
  port: number;
  viewerCode: string | null;
  operatorCode: string | null;
  pairingMode: 'pin' | 'code';
  store: string;
  proc: ChildProcess;
  stop(): Promise<void>;
}

export async function startServer(o: ServerOpts = {}): Promise<Server> {
  const store = o.store ?? fixture().store;
  const port = o.port ?? 0;
  const args = ['serve', '--store', store, '--json'];
  if (o.lanPrivate) args.push('--lan', '--bind', `${o.lanPrivate}:${port}`);
  else if (o.lan) args.push('--lan', '--bind', `0.0.0.0:${port}`, '--allow-wildcard-bind', '--allowed-host', '127.0.0.1');
  else args.push('--bind', `127.0.0.1:${port}`);
  args.push('--pairing', o.pairing ?? 'code');
  if (o.extraArgs) args.push(...o.extraArgs);
  if (o.control) args.push('--browser-control');
  if (o.session) args.push('--session', o.session);
  if (o.autoplay) args.push('--autoplay');
  if (o.speed) args.push('--speed', String(o.speed));
  if (o.maxClients) args.push('--max-clients', String(o.maxClients));
  const proc = spawn(simtelBin(), args, { stdio: ['ignore', 'pipe', 'pipe'] });
  const rl = createInterface({ input: proc.stdout! });
  const line = await new Promise<string>((res, rej) => {
    const t = setTimeout(() => rej(new Error('server did not start')), 15_000);
    rl.once('line', (l) => {
      clearTimeout(t);
      res(l);
    });
    proc.once('exit', (c) => rej(new Error(`server exited ${c}`)));
  });
  const j = JSON.parse(line) as { addr: string; viewer_code: string | null; operator_code: string | null; pairing: { mode: 'pin' | 'code' } };
  const p = Number(j.addr.split(':').pop());
  const host = o.lanPrivate ?? '127.0.0.1';
  return {
    url: `http://${host}:${p}/`,
    port: p,
    viewerCode: j.viewer_code,
    operatorCode: j.operator_code,
    pairingMode: j.pairing.mode,
    store,
    proc,
    async stop() {
      if (proc.exitCode !== null) return;
      const done = new Promise((r) => proc.once('exit', r));
      proc.kill('SIGTERM');
      await Promise.race([done, new Promise((r) => setTimeout(r, 6000))]);
      if (proc.exitCode === null) proc.kill('SIGKILL');
    },
  };
}

/** Fail the test on console errors/CSP violations and off-origin requests. */
// Playwright's WebKit screenshotter injects a <style> element into the page
// (animation sync, caret hiding). The dashboard's CSP (style-src 'self')
// refuses it and WebKit logs that as a console error. It comes from the test
// harness, not the app, so it is ignored only while a shot() is in flight.
const SHOT_CSP = /^Refused to apply a stylesheet because its hash, its nonce, or 'unsafe-inline' does not appear in the style-src directive/;
const shooting = new WeakMap<Page, number>();

export function guard(page: Page, origin: string, allow: RegExp[] = []): () => void {
  const problems: string[] = [];
  page.on('console', (m) => {
    if (m.type() !== 'error') return;
    const t = m.text();
    if ((shooting.get(page) ?? 0) > 0 && SHOT_CSP.test(t)) return;
    if (!allow.some((a) => a.test(t))) problems.push(`console: ${t}`);
  });
  page.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
  page.on('request', (r) => {
    const u = r.url();
    if (!u.startsWith(origin) && !u.startsWith(origin.replace('http', 'ws')) && !u.startsWith('data:')) problems.push(`off-origin request: ${u}`);
  });
  return () => expect(problems, problems.join('\n')).toEqual([]);
}

export async function waitLive(page: Page): Promise<void> {
  await expect(page.getByTestId('conn')).toHaveText('Live link', { timeout: 15_000 });
}

export async function waitLifecycle(page: Page, s: string | RegExp): Promise<void> {
  await expect(page.getByTestId('lifecycle')).toHaveText(s, { timeout: 15_000 });
}

export const SHOT_DIR = join('test-results', 'screens');
mkdirSync(SHOT_DIR, { recursive: true });

export async function shot(page: Page, name: string): Promise<void> {
  const vp = page.viewportSize();
  const dpr = await page.evaluate(() => devicePixelRatio);
  const browser = page.context().browser()?.browserType().name() ?? 'browser';
  shooting.set(page, (shooting.get(page) ?? 0) + 1);
  try {
    await page.screenshot({ path: join(SHOT_DIR, `${name}_${vp?.width}x${vp?.height}_dpr${dpr}_${browser}_synthetic.png`) });
  } finally {
    // Console events can arrive just after the screenshot resolves.
    setTimeout(() => shooting.set(page, (shooting.get(page) ?? 1) - 1), 1000);
  }
}

export interface Box {
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Bounding boxes of all rendered widgets. */
export async function widgetBoxes(page: Page): Promise<Box[]> {
  return page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>('[data-widget]')].map((e) => {
      const r = e.getBoundingClientRect();
      return { id: e.dataset.widget!, x: r.x, y: r.y, w: r.width, h: r.height };
    }),
  );
}

export function assertNoOverlap(boxes: Box[]): void {
  for (let i = 0; i < boxes.length; i++) {
    for (let j = i + 1; j < boxes.length; j++) {
      const a = boxes[i]!;
      const b = boxes[j]!;
      const ov = a.x < b.x + b.w - 0.5 && b.x < a.x + a.w - 0.5 && a.y < b.y + b.h - 0.5 && b.y < a.y + a.h - 0.5;
      expect(ov, `${a.id} overlaps ${b.id}`).toBe(false);
    }
  }
}

/** Enter a PIN on the PIN screen: by on-screen keypad or physical keys. */
export async function enterPin(page: Page, pin: string, how: 'keypad' | 'keyboard' = 'keypad'): Promise<void> {
  const pad = page.getByRole('dialog');
  await expect(pad.getByTestId('pin-slots')).toBeVisible();
  for (const d of pin) {
    if (how === 'keypad') await pad.getByRole('button', { name: d, exact: true }).click();
    else await page.keyboard.press(d);
  }
}

export async function pairOperator(page: Page, code: string): Promise<void> {
  await page.getByRole('button', { name: 'Pair…' }).click();
  await page.getByLabel('Pairing code').fill(code);
  await page.getByRole('button', { name: 'Pair', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
}

export async function newPage(ctx: BrowserContext, url: string): Promise<Page> {
  const p = await ctx.newPage();
  await p.goto(url);
  return p;
}

/** Open the playback controls strip if it is collapsed. */
export async function openControls(page: Page): Promise<void> {
  const show = page.getByRole('button', { name: 'Show playback controls' });
  if (await show.isVisible()) await show.click();
  await expect(page.getByRole('button', { name: 'Hide playback controls' })).toBeVisible();
}

/**
 * The page uses the dark color scheme for UA-styled parts (form controls,
 * scrollbars). It is set by `<meta name="color-scheme">` only (CR-009: no CSS
 * `color-scheme`, so the minifier emits no polyfill properties), so the
 * computed property reads `normal`; check the resolved system color instead.
 */
export async function expectDarkScheme(page: Page): Promise<void> {
  const rgb = await page.evaluate(() => {
    const d = document.createElement('div');
    d.style.color = 'CanvasText'; // CSSOM, allowed under the style-src CSP
    document.body.append(d);
    const c = getComputedStyle(d).color;
    d.remove();
    return c.match(/\d+(\.\d+)?/g)!.slice(0, 3).map(Number);
  });
  // Dark scheme: CanvasText is light. Light scheme: it is black.
  expect(Math.min(...rgb)).toBeGreaterThan(200);
}
