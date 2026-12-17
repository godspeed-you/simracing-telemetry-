// Versioned layout/profile schema (DASHBOARD-002 "Persistence contract").
// Pure functions only: validation, migration, collision handling, reflow.
// Everything coming from storage or import is untrusted.

export const LAYOUT_SCHEMA = 1;
export const COLUMNS = 12;
export const MAX_ROWS = 64;
export const MAX_WIDGETS = 32;
export const MAX_PROFILES = 20;
export const MAX_NAME = 64;
export const MAX_PROFILE_BYTES = 64 * 1024;
export const MAX_TOTAL_BYTES = 2 * 1024 * 1024;
/** Widest allowed sidebar region, in grid columns. */
export const MAX_SIDEBAR = 6;
const MAX_ID = 64;
const MAX_CONFIG_DEPTH = 4;
const MAX_CONFIG_KEYS = 32;
const MAX_CONFIG_STRING = 256;
const MAX_CONFIG_ARRAY = 16;

export type Breakpoint = 'compact' | 'wide' | 'portrait';
export const BREAKPOINTS: Breakpoint[] = ['compact', 'wide', 'portrait'];

export type ConfigValue = string | number | boolean | null | ConfigValue[] | { [k: string]: ConfigValue };
export type Config = Record<string, ConfigValue>;

export interface WidgetInstance {
  id: string;
  type: string;
  version: number;
  x: number;
  y: number;
  w: number;
  h: number;
  config: Config;
}

export interface Variant {
  /** `fit`: rows fill the content height (no page scroll); `scroll`: fixed row height. */
  mode: 'fit' | 'scroll';
  rows: number;
  widgets: WidgetInstance[];
  /**
   * Optional collapsible sidebar: the leftmost `sidebar` columns. Widgets
   * lie entirely inside or entirely outside it. Collapsing hides those
   * widgets and gives their width to the rest (the graph workspace); on
   * compact and portrait screens they open as a drawer instead. Absent in
   * older profiles, which therefore render unchanged.
   */
  sidebar?: number;
}

type Rect = Pick<WidgetInstance, 'x' | 'y' | 'w' | 'h'>;

/** True if `r` crosses the sidebar boundary (part inside, part outside). */
export function straddles(r: Rect, sidebar: number | undefined): boolean {
  return !!sidebar && r.x < sidebar && r.x + r.w > sidebar;
}

/** Widgets of the sidebar region (`side`) and of the main region. */
export function splitSidebar(v: Variant): { side: WidgetInstance[]; main: WidgetInstance[] } {
  const s = v.sidebar ?? 0;
  return { side: v.widgets.filter((w) => w.x < s), main: v.widgets.filter((w) => w.x >= s) };
}

export interface Profile {
  schema: number;
  id: string;
  name: string;
  /** Preset this profile was copied from, if any. */
  origin: string | null;
  builtin: boolean;
  variants: Partial<Record<Breakpoint, Variant>>;
  updated: number;
}

export class LayoutError extends Error {
  constructor(
    public readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

const ID_RE = /^[A-Za-z0-9_.-]{1,64}$/;

export function newId(prefix: string): string {
  const b = new Uint8Array(8);
  crypto.getRandomValues(b);
  return `${prefix}-${Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('')}`;
}

export function breakpointFor(width: number, height: number): Breakpoint {
  if (width < 700 && height > width) return 'portrait';
  return width < 1200 ? 'compact' : 'wide';
}

function isInt(v: unknown, lo: number, hi: number): v is number {
  return typeof v === 'number' && Number.isInteger(v) && v >= lo && v <= hi;
}

/** Validate an untrusted config object: JSON-safe, bounded, no prototype keys. */
export function sanitizeConfig(v: unknown, depth = 0): ConfigValue {
  if (v === null || typeof v === 'boolean') return v;
  if (typeof v === 'number') {
    if (!Number.isFinite(v)) throw new LayoutError('invalid_config', 'non-finite number in config');
    return v;
  }
  if (typeof v === 'string') {
    if (v.length > MAX_CONFIG_STRING) throw new LayoutError('invalid_config', 'config string too long');
    return v;
  }
  if (depth >= MAX_CONFIG_DEPTH) throw new LayoutError('invalid_config', 'config nested too deeply');
  if (Array.isArray(v)) {
    if (v.length > MAX_CONFIG_ARRAY) throw new LayoutError('invalid_config', 'config array too long');
    return v.map((x) => sanitizeConfig(x, depth + 1));
  }
  if (typeof v === 'object') {
    const keys = Object.keys(v as object);
    if (keys.length > MAX_CONFIG_KEYS) throw new LayoutError('invalid_config', 'too many config keys');
    const out: Record<string, ConfigValue> = {};
    for (const k of keys) {
      if (k === '__proto__' || k === 'constructor' || k === 'prototype' || k.length > MAX_ID) {
        throw new LayoutError('invalid_config', 'invalid config key');
      }
      out[k] = sanitizeConfig((v as Record<string, unknown>)[k], depth + 1);
    }
    return out;
  }
  throw new LayoutError('invalid_config', 'unsupported config value');
}

export function validateWidget(v: unknown): WidgetInstance {
  if (typeof v !== 'object' || v === null || Array.isArray(v)) throw new LayoutError('invalid_widget', 'widget must be an object');
  const o = v as Record<string, unknown>;
  if (typeof o.id !== 'string' || !ID_RE.test(o.id)) throw new LayoutError('invalid_widget', 'invalid widget id');
  if (typeof o.type !== 'string' || !ID_RE.test(o.type)) throw new LayoutError('invalid_widget', 'invalid widget type');
  if (!isInt(o.version, 1, 1000)) throw new LayoutError('invalid_widget', 'invalid widget version');
  if (!isInt(o.x, 0, COLUMNS - 1) || !isInt(o.w, 1, COLUMNS) || o.x + o.w > COLUMNS) {
    throw new LayoutError('invalid_geometry', `widget ${o.id}: columns out of range`);
  }
  if (!isInt(o.y, 0, MAX_ROWS - 1) || !isInt(o.h, 1, MAX_ROWS) || o.y + o.h > MAX_ROWS) {
    throw new LayoutError('invalid_geometry', `widget ${o.id}: rows out of range`);
  }
  const config = sanitizeConfig(o.config ?? {});
  if (typeof config !== 'object' || config === null || Array.isArray(config)) {
    throw new LayoutError('invalid_config', 'config must be an object');
  }
  return migrateWidget({ id: o.id, type: o.type, version: o.version, x: o.x, y: o.y, w: o.w, h: o.h, config });
}

/**
 * Widget-level migrations (ADR-0008 §2). The SPEC-002 `reference.delta` v1
 * placeholder becomes v2 with default config. Other widgets are returned
 * unchanged, so profiles without reference widgets stay byte-identical.
 */
export function migrateWidget(w: WidgetInstance): WidgetInstance {
  if (w.type === 'reference.delta' && w.version === 1) {
    return { ...w, version: 2, config: { show_speed: true, show_overlays: true } };
  }
  return w;
}

export function overlaps(a: Pick<WidgetInstance, 'x' | 'y' | 'w' | 'h'>, b: Pick<WidgetInstance, 'x' | 'y' | 'w' | 'h'>): boolean {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

export function validateVariant(v: unknown): Variant {
  if (typeof v !== 'object' || v === null) throw new LayoutError('invalid_variant', 'variant must be an object');
  const o = v as Record<string, unknown>;
  if (o.mode !== 'fit' && o.mode !== 'scroll') throw new LayoutError('invalid_variant', 'invalid variant mode');
  if (!isInt(o.rows, 1, MAX_ROWS)) throw new LayoutError('invalid_variant', 'invalid row count');
  if (!Array.isArray(o.widgets) || o.widgets.length > MAX_WIDGETS) throw new LayoutError('too_many_widgets', `at most ${MAX_WIDGETS} widgets`);
  const widgets = o.widgets.map(validateWidget);
  const ids = new Set<string>();
  for (const w of widgets) {
    if (ids.has(w.id)) throw new LayoutError('duplicate_id', `duplicate widget id ${w.id}`);
    ids.add(w.id);
    if (w.y + w.h > o.rows) throw new LayoutError('invalid_geometry', `widget ${w.id} exceeds row count`);
  }
  for (let i = 0; i < widgets.length; i++) {
    for (let j = i + 1; j < widgets.length; j++) {
      if (overlaps(widgets[i]!, widgets[j]!)) throw new LayoutError('overlap', `widgets ${widgets[i]!.id} and ${widgets[j]!.id} overlap`);
    }
  }
  if (o.sidebar === undefined || o.sidebar === null) return { mode: o.mode, rows: o.rows, widgets };
  if (!isInt(o.sidebar, 1, MAX_SIDEBAR)) throw new LayoutError('invalid_variant', `sidebar must be 1–${MAX_SIDEBAR} columns`);
  const sidebar = o.sidebar;
  for (const w of widgets) {
    if (straddles(w, sidebar)) throw new LayoutError('invalid_geometry', `widget ${w.id} crosses the sidebar boundary`);
  }
  return { mode: o.mode, rows: o.rows, widgets, sidebar };
}

/** Migrate an older schema object in place-free fashion. Unknown future versions are rejected. */
export function migrate(o: Record<string, unknown>): Record<string, unknown> {
  const schema = o.schema;
  if (schema === LAYOUT_SCHEMA) return o;
  if (schema === 0) {
    // Schema 0 (pre-release draft): single `widgets` list without variants.
    const { widgets, rows, ...rest } = o;
    return { ...rest, schema: 1, variants: { wide: { mode: 'scroll', rows: rows ?? MAX_ROWS, widgets } } };
  }
  throw new LayoutError('unsupported_schema', `layout schema ${String(schema)} is not supported by this version`);
}

export function validateProfile(v: unknown): Profile {
  if (typeof v !== 'object' || v === null || Array.isArray(v)) throw new LayoutError('invalid_profile', 'profile must be an object');
  const o = migrate(v as Record<string, unknown>);
  if (typeof o.id !== 'string' || !ID_RE.test(o.id)) throw new LayoutError('invalid_profile', 'invalid profile id');
  const name = typeof o.name === 'string' ? o.name.trim() : '';
  if (!name || name.length > MAX_NAME) throw new LayoutError('invalid_name', `name must be 1–${MAX_NAME} characters`);
  // eslint-disable-next-line no-control-regex -- rejecting control characters is the point
  if (/[\u0000-\u001f\u007f]/.test(name)) throw new LayoutError('invalid_name', 'name contains control characters');
  const origin = o.origin === null || o.origin === undefined ? null : typeof o.origin === 'string' && ID_RE.test(o.origin) ? o.origin : null;
  if (typeof o.variants !== 'object' || o.variants === null) throw new LayoutError('invalid_profile', 'missing variants');
  const variants: Partial<Record<Breakpoint, Variant>> = {};
  for (const [k, val] of Object.entries(o.variants as Record<string, unknown>)) {
    if (!BREAKPOINTS.includes(k as Breakpoint)) throw new LayoutError('invalid_profile', `unknown breakpoint ${k}`);
    variants[k as Breakpoint] = validateVariant(val);
  }
  if (!variants.compact && !variants.wide && !variants.portrait) throw new LayoutError('invalid_profile', 'profile has no layout variant');
  const updated = typeof o.updated === 'number' && Number.isFinite(o.updated) ? o.updated : 0;
  const p: Profile = { schema: LAYOUT_SCHEMA, id: o.id, name, origin, builtin: o.builtin === true, variants, updated };
  if (serializedSize(p) > MAX_PROFILE_BYTES) throw new LayoutError('too_large', 'profile exceeds 64 KiB');
  return p;
}

export function serializedSize(v: unknown): number {
  return new TextEncoder().encode(JSON.stringify(v)).length;
}

// ------------------------------------------------------------ grid helpers

export function maxRow(ws: WidgetInstance[]): number {
  return ws.reduce((m, w) => Math.max(m, w.y + w.h), 0);
}

export function fits(ws: WidgetInstance[], cand: Rect, rows: number, ignore?: string, sidebar?: number): boolean {
  if (cand.x < 0 || cand.y < 0 || cand.w < 1 || cand.h < 1) return false;
  if (cand.x + cand.w > COLUMNS || cand.y + cand.h > rows) return false;
  if (straddles(cand, sidebar)) return false;
  return ws.every((w) => w.id === ignore || !overlaps(w, cand));
}

/** First free area (row-major) for a w×h widget; null if none within `rows`. */
export function findFree(ws: WidgetInstance[], w: number, h: number, rows: number, sidebar?: number): { x: number; y: number } | null {
  for (let y = 0; y + h <= rows; y++) {
    for (let x = 0; x + w <= COLUMNS; x++) {
      if (fits(ws, { x, y, w, h }, rows, undefined, sidebar)) return { x, y };
    }
  }
  return null;
}

/**
 * Move/resize with deterministic collision policy: the target rectangle must
 * be free of other widgets and inside the grid, otherwise the change is
 * rejected and the original layout is retained (never overlap, never lose a
 * widget).
 */
export function tryPlace(v: Variant, id: string, rect: Pick<WidgetInstance, 'x' | 'y' | 'w' | 'h'>, min: { w: number; h: number }): Variant | null {
  const cur = v.widgets.find((w) => w.id === id);
  if (!cur) return null;
  if (rect.w < min.w || rect.h < min.h) return null;
  // Scrollable layouts may grow up to MAX_ROWS.
  const rows = v.mode === 'scroll' ? Math.max(v.rows, Math.min(MAX_ROWS, rect.y + rect.h)) : v.rows;
  if (!fits(v.widgets, rect, rows, id, v.sidebar)) return null;
  return { ...v, rows, widgets: v.widgets.map((w) => (w.id === id ? { ...w, ...rect } : w)) };
}

/**
 * Derive a variant for a breakpoint that has none (predictable auto-reflow,
 * never written back unless the user saves an edit for that breakpoint).
 * Portrait: stack every widget at full width in reading order.
 */
export function reflow(src: Variant, target: Breakpoint, minH: (type: string) => number): Variant {
  const order = [...src.widgets].sort((a, b) => a.y - b.y || a.x - b.x);
  if (target !== 'portrait') return { ...src, widgets: order.map((w) => ({ ...w })) };
  // Main and sidebar regions stack separately and keep their columns, so
  // the sidebar still opens as a drawer on a portrait screen.
  const s = src.sidebar ?? 0;
  const widgets: WidgetInstance[] = [];
  let rows = 1;
  for (const [x, w, part] of [
    [s, COLUMNS - s, order.filter((v) => v.x >= s)],
    [0, s, order.filter((v) => v.x < s)],
  ] as const) {
    let y = 0;
    for (const v of part) {
      const h = Math.max(minH(v.type), Math.min(v.h, 8));
      if (y + h > MAX_ROWS) break;
      widgets.push({ ...v, x, w, y, h });
      y += h;
    }
    rows = Math.max(rows, y);
  }
  return s ? { mode: 'scroll', rows, widgets, sidebar: s } : { mode: 'scroll', rows, widgets };
}

/** A copy of `v` with a sidebar of `cols` columns (0 removes it), or an error. */
export function withSidebar(v: Variant, cols: number): Variant | string {
  if (!Number.isInteger(cols) || cols < 0 || cols > MAX_SIDEBAR) return `sidebar must be 0–${MAX_SIDEBAR} columns`;
  if (cols === 0) {
    const { sidebar: _drop, ...rest } = v;
    void _drop;
    return rest;
  }
  const bad = v.widgets.find((w) => straddles(w, cols));
  if (bad) return `widget ${bad.id} crosses column ${cols}: move or resize it first`;
  return { ...v, sidebar: cols };
}

export function variantFor(p: Profile, bp: Breakpoint, minH: (type: string) => number): { variant: Variant; derived: boolean } {
  const own = p.variants[bp];
  if (own) return { variant: own, derived: false };
  const src = bp === 'wide' ? (p.variants.compact ?? p.variants.portrait) : bp === 'compact' ? (p.variants.wide ?? p.variants.portrait) : (p.variants.compact ?? p.variants.wide);
  return { variant: reflow(src!, bp, minH), derived: true };
}
