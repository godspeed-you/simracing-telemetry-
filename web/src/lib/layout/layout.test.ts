import { describe, expect, it } from 'vitest';
import {
  COLUMNS,
  LayoutError,
  MAX_PROFILES,
  MAX_WIDGETS,
  breakpointFor,
  findFree,
  migrate,
  overlaps,
  reflow,
  splitSidebar,
  straddles,
  fits,
  tryPlace,
  validateProfile,
  validateVariant,
  variantFor,
  type Profile,
  type Variant,
} from './schema';
import { presets } from './presets';
import { Profiles, STORE_KEY, RECOVERY_KEY, ACTIVE_KEY, validateStoredProfile, type KV } from './profiles.svelte';
import { Editor, UNDO_LIMIT } from './editor.svelte';
import { REGISTRY, WIDGET_TYPES, capability, layoutChannels, minHeight, validateConfig } from '../widgets/registry';

function kv(init: Record<string, string> = {}, opts: { failWrites?: boolean } = {}): KV & { m: Map<string, string> } {
  const m = new Map(Object.entries(init));
  return {
    m,
    getItem: (k) => m.get(k) ?? null,
    setItem: (k, v) => {
      if (opts.failWrites) throw new Error('QuotaExceededError');
      m.set(k, v);
    },
    removeItem: (k) => void m.delete(k),
  };
}

const drive = () => presets().find((p) => p.id === 'preset-drive')!;

describe('presets', () => {
  it('validate against the same schema as user profiles', () => {
    for (const p of presets()) expect(() => validateProfile(p)).not.toThrow();
  });
  it('pass the full stored-profile validation (typed configs)', () => {
    for (const p of presets()) expect(() => validateStoredProfile(structuredClone(p))).not.toThrow();
  });
  it('only use registry widgets with valid default configs and sizes', () => {
    for (const p of presets()) {
      for (const v of Object.values(p.variants)) {
        for (const w of v!.widgets) {
          const d = REGISTRY.get(w.type)!;
          expect(d, w.type).toBeDefined();
          expect(validateConfig(d, w.config).issues, `${p.id}/${w.id}`).toEqual([]);
          expect(w.w).toBeGreaterThanOrEqual(d.min.w);
          expect(w.h).toBeGreaterThanOrEqual(d.min.h);
        }
      }
    }
  });
  it('Drive landscape: 3/2/3 metrics, track map beside them, 4/4 pedals, full-width trace, 24 fit rows', () => {
    const v = drive().variants.wide!;
    expect(v.mode).toBe('fit');
    expect(v.rows).toBe(24);
    const by = Object.fromEntries(v.widgets.map((w) => [w.id, w]));
    expect([by['drive-speed']!.w, by['drive-gear']!.w, by['drive-delta']!.w]).toEqual([3, 2, 3]);
    expect([by['drive-throttle']!.w, by['drive-brake']!.w]).toEqual([4, 4]);
    expect(by['drive-trace']!.w).toBe(COLUMNS);
    expect(by['drive-delta']!.type).toBe('reference.delta');
    // CR-018: the map is part of the default driving layout
    const map = by['drive-map']!;
    expect(map.type).toBe('track.map');
    expect([map.x, map.y, map.w, map.h]).toEqual([8, 0, 4, 15]);
    expect(drive().variants.portrait!.widgets.some((w) => w.type === 'track.map')).toBe(true);
  });
  it('subscribe to stable channel IDs only', () => {
    const ch = layoutChannels(drive().variants.wide!.widgets);
    expect(ch).toEqual(expect.arrayContaining(['motec.SPEED', 'motec.GEAR', 'motec.RPMS', 'motec.THROTTLE', 'motec.BRAKE']));
    for (const c of ch) expect(c).toMatch(/^motec\.[A-Z0-9_]+$/);
  });
});

describe('schema validation', () => {
  const base = (): Variant => ({ mode: 'fit', rows: 10, widgets: [{ id: 'a', type: 'gear', version: 1, x: 0, y: 0, w: 4, h: 4, config: {} }] });
  it('rejects overlap, duplicates, out-of-grid, non-integers', () => {
    const v = base();
    expect(() => validateVariant({ ...v, widgets: [...v.widgets, { ...v.widgets[0]!, id: 'b', x: 2 }] })).toThrow(/overlap/);
    expect(() => validateVariant({ ...v, widgets: [...v.widgets, { ...v.widgets[0]!, x: 6 }] })).toThrow(/duplicate/);
    expect(() => validateVariant({ ...v, widgets: [{ ...v.widgets[0]!, x: 10 }] })).toThrow(LayoutError);
    expect(() => validateVariant({ ...v, widgets: [{ ...v.widgets[0]!, y: -1 }] })).toThrow(LayoutError);
    expect(() => validateVariant({ ...v, widgets: [{ ...v.widgets[0]!, w: 1.5 }] })).toThrow(LayoutError);
    expect(() => validateVariant({ ...v, widgets: [{ ...v.widgets[0]!, h: 20 }] })).toThrow(/row count/);
    expect(() => validateVariant({ ...v, rows: 65 })).toThrow(LayoutError);
  });
  it('rejects unsafe config: prototype keys, non-finite, deep nesting, long strings', () => {
    const w = (config: unknown) => ({ ...base(), widgets: [{ ...base().widgets[0]!, config }] });
    expect(() => validateVariant(w(JSON.parse('{"__proto__":{"x":1}}')))).toThrow(/key/);
    expect(() => validateVariant(w({ a: Infinity }))).toThrow(/finite/);
    expect(() => validateVariant(w({ a: { b: { c: { d: { e: 1 } } } } }))).toThrow(/deep/);
    expect(() => validateVariant(w({ a: 'x'.repeat(300) }))).toThrow(/long/);
  });
  it('bounds widgets, names and profile size', () => {
    const many = Array.from({ length: MAX_WIDGETS + 1 }, (_, i) => ({ id: `w${i}`, type: 'gear', version: 1, x: 0, y: i, w: 1, h: 1, config: {} }));
    expect(() => validateVariant({ mode: 'scroll', rows: 64, widgets: many })).toThrow(/at most/);
    const p = drive();
    expect(() => validateProfile({ ...p, name: 'x'.repeat(65) })).toThrow(/name/);
    expect(() => validateProfile({ ...p, name: '  ' })).toThrow(/name/);
    expect(() => validateProfile({ ...p, name: 'a\u0007b' })).toThrow(/control/);
    expect(() => validateProfile({ ...p, variants: {} })).toThrow(/no layout variant/);
    expect(() => validateProfile({ ...p, variants: { tv: p.variants.wide } })).toThrow(/breakpoint/);
  });
  it('migrates schema 0 and rejects unknown future schemas', () => {
    const v0 = { schema: 0, id: 'old', name: 'Old', widgets: [{ id: 'a', type: 'gear', version: 1, x: 0, y: 0, w: 4, h: 4, config: {} }], rows: 8 };
    const p = validateProfile(v0);
    expect(p.schema).toBe(1);
    expect(p.variants.wide?.widgets).toHaveLength(1);
    expect(() => migrate({ schema: 99 })).toThrow(/not supported/);
    expect(() => validateProfile({ ...drive(), schema: 2 })).toThrow(/not supported/);
  });
  it('keeps unknown widget types/versions (unsupported tile) without data loss', () => {
    const p = drive();
    const v = structuredClone(p.variants.wide!);
    v.widgets.push({ id: 'future', type: 'coach.corner', version: 7, x: 0, y: 23, w: 1, h: 1, config: { keep: [1, 2] } });
    v.widgets = v.widgets.map((w) => (w.id === 'drive-trace' ? { ...w, h: 8 } : w));
    const out = validateProfile({ ...p, variants: { wide: v } });
    expect(out.variants.wide!.widgets.find((w) => w.id === 'future')!.config).toEqual({ keep: [1, 2] });
  });
});

describe('grid', () => {
  const v: Variant = { mode: 'fit', rows: 8, widgets: [{ id: 'a', type: 'gear', version: 1, x: 0, y: 0, w: 6, h: 4, config: {} }] };
  it('overlap and free-slot search', () => {
    expect(overlaps({ x: 0, y: 0, w: 2, h: 2 }, { x: 2, y: 0, w: 2, h: 2 })).toBe(false);
    expect(overlaps({ x: 0, y: 0, w: 3, h: 2 }, { x: 2, y: 1, w: 2, h: 2 })).toBe(true);
    expect(findFree(v.widgets, 6, 4, 8)).toEqual({ x: 6, y: 0 });
    expect(findFree(v.widgets, 12, 4, 8)).toEqual({ x: 0, y: 4 });
    expect(findFree(v.widgets, 12, 5, 8)).toBeNull();
  });
  it('rejects colliding/out-of-bounds placement and retains the original', () => {
    const v2: Variant = { ...v, widgets: [...v.widgets, { id: 'b', type: 'gear', version: 1, x: 6, y: 0, w: 6, h: 4, config: {} }] };
    expect(tryPlace(v2, 'a', { x: 3, y: 0, w: 6, h: 4 }, { w: 2, h: 2 })).toBeNull();
    expect(tryPlace(v2, 'a', { x: 0, y: 5, w: 6, h: 4 }, { w: 2, h: 2 })).toBeNull(); // fit: exceeds rows
    expect(tryPlace(v2, 'a', { x: 0, y: 4, w: 1, h: 4 }, { w: 2, h: 2 })).toBeNull(); // below min
    expect(tryPlace(v2, 'a', { x: 0, y: 4, w: 6, h: 4 }, { w: 2, h: 2 })!.widgets[0]).toMatchObject({ x: 0, y: 4 });
    const s = tryPlace({ ...v2, mode: 'scroll' }, 'a', { x: 0, y: 6, w: 6, h: 4 }, { w: 2, h: 2 })!;
    expect(s.rows).toBe(10);
  });
  it('breakpoints and portrait reflow', () => {
    expect(breakpointFor(800, 480)).toBe('compact');
    expect(breakpointFor(1280, 800)).toBe('wide');
    expect(breakpointFor(480, 800)).toBe('portrait');
    const r = reflow(presets()[1]!.variants.wide!, 'portrait', minHeight);
    expect(r.mode).toBe('scroll');
    expect(r.widgets.every((w) => w.x === 0 && w.w === COLUMNS)).toBe(true);
    expect(() => validateVariant(r)).not.toThrow();
    const eng = presets()[1]!;
    expect(variantFor(eng, 'portrait', minHeight).derived).toBe(true);
    expect(variantFor(eng, 'wide', minHeight).derived).toBe(false);
  });
});

describe('registry', () => {
  it('declares every DASHBOARD-002 widget and the SPEC-003 reference widgets', () => {
    expect(WIDGET_TYPES.sort()).toEqual(
      ['data.quality', 'gear', 'input.bar', 'plot.gg', 'plot.timeseries', 'reference.delta', 'reference.events', 'reference.select', 'reference.trace', 'rpm', 'session.catalog', 'session.status', 'session.timeline', 'track.map', 'value.numeric', 'wheel.suspension', 'wheel.tyre'].sort(),
    );
    expect(REGISTRY.get('reference.delta')!.version).toBe(2);
    for (const d of REGISTRY.values()) {
      expect(validateConfig(d, d.defaults).issues, d.type).toEqual([]);
      expect(d.min.w).toBeLessThanOrEqual(d.size.w);
      expect(d.size.w).toBeLessThanOrEqual(d.max.w);
    }
  });
  it('typed config validation', () => {
    const plot = REGISTRY.get('plot.timeseries')!;
    expect(validateConfig(plot, { channels: [] }).issues[0]!.key).toBe('channels');
    expect(validateConfig(plot, { channels: ['a', 'b', 'c', 'd', 'e'] }).issues[0]!.key).toBe('channels');
    expect(validateConfig(plot, { window_s: 7 }).issues[0]!.key).toBe('window_s');
    expect(validateConfig(plot, { y_min: 5, y_max: 1 }).issues[0]!.key).toBe('y_max');
    expect(validateConfig(plot, { channels: ['motec.A', 'motec.A'] }).config.channels).toEqual(['motec.A']);
    const num = REGISTRY.get('value.numeric')!;
    expect(validateConfig(num, { channel: '<img src=x>' }).issues[0]!.key).toBe('channel');
    expect(validateConfig(num, { decimals: 9 }).issues[0]!.key).toBe('decimals');
    expect(validateConfig(num, { extra: 1 }).config).not.toHaveProperty('extra');
  });
  it('capability splits usable / missing / unsupported channels', () => {
    const plot = REGISTRY.get('plot.timeseries')!;
    const byId = new Map([
      ['motec.THROTTLE', { status: 'available' }],
      ['motec.BRAKE', { status: 'unsupported' }],
    ]) as never;
    expect(capability(plot, { channels: ['motec.THROTTLE', 'motec.BRAKE', 'motec.X'] }, byId)).toEqual({
      usable: ['motec.THROTTLE'],
      unsupported: ['motec.BRAKE'],
      missing: ['motec.X'],
    });
  });
});

describe('profiles persistence', () => {
  it('saves, reloads, duplicates, renames and deletes', () => {
    const s = kv();
    const a = new Profiles(s);
    const copy = a.duplicate('preset-drive');
    expect(copy.builtin).toBe(false);
    expect(copy.origin).toBe('preset-drive');
    a.setActive(copy.id);
    a.rename(copy.id, 'My Drive');
    const b = new Profiles(s);
    expect(b.user.map((p) => p.name)).toEqual(['My Drive']);
    expect(b.activeId).toBe(copy.id);
    b.remove(copy.id);
    expect(new Profiles(s).user).toEqual([]);
    expect(b.activeId).toBe('preset-drive');
    expect(() => b.remove('preset-drive')).toThrow();
    expect(() => b.save(drive())).toThrow(/built-in/);
  });
  it('corrupted storage falls back to presets and keeps a recovery copy', () => {
    const s = kv({ [STORE_KEY]: '{not json', [ACTIVE_KEY]: 'p-gone' });
    const p = new Profiles(s);
    expect(p.user).toEqual([]);
    expect(p.active.id).toBe('preset-drive');
    expect(p.issues[0]!.code).toBe('corrupt');
    expect(s.m.get(RECOVERY_KEY)).toBe('{not json');
    p.discardRecovery();
    expect(s.m.has(RECOVERY_KEY)).toBe(false);
  });
  it('skips individual invalid profiles but keeps valid ones', () => {
    const good = { ...drive(), id: 'p-good', name: 'Good', builtin: false };
    const bad = { ...drive(), id: 'p-bad', name: 'Bad', variants: { wide: { mode: 'fit', rows: 2, widgets: [{ id: 'x', type: 'gear', version: 1, x: 0, y: 0, w: 4, h: 4, config: {} }] } } };
    const s = kv({ [STORE_KEY]: JSON.stringify({ schema: 1, profiles: [good, bad] }) });
    const p = new Profiles(s);
    expect(p.user.map((u) => u.id)).toEqual(['p-good']);
    expect(p.issues).toHaveLength(1);
  });
  it('quota failure keeps the previous saved state', () => {
    const s = kv();
    const p = new Profiles(s);
    const c = p.duplicate('preset-drive');
    const before = s.m.get(STORE_KEY);
    const failing = new Profiles({ ...s, setItem: () => { throw new Error('quota'); } });
    expect(() => failing.rename(c.id, 'X')).toThrow(/refused/);
    expect(failing.user[0]!.name).toBe(c.name);
    expect(s.m.get(STORE_KEY)).toBe(before);
  });
  it('enforces the profile count bound', () => {
    const p = new Profiles(kv());
    for (let i = 0; i < MAX_PROFILES; i++) p.duplicate('preset-drive');
    expect(() => p.duplicate('preset-drive')).toThrow(/at most/);
  });
  it('export/import round-trips as a new profile and rejects malicious input', () => {
    const p = new Profiles(kv());
    const text = p.exportText('preset-engineer');
    expect(text).not.toMatch(/csrf|cookie|session_id|\/home\//i);
    const imported = p.importText(text);
    expect(imported.id).not.toBe('preset-engineer');
    expect(imported.variants).toEqual(presets()[1]!.variants);
    expect(() => p.importText('x'.repeat(70 * 1024))).toThrow(/64 KiB/);
    expect(() => p.importText('{"format":"other"}')).toThrow(/not a simtel/);
    expect(() => p.importText('{"format":"simtel-layout","schema":9,"profile":{}}')).toThrow(/not supported/);
    const evil = JSON.parse(text);
    evil.profile.variants.wide.widgets[0].config = JSON.parse('{"__proto__":{"polluted":true}}');
    expect(() => p.importText(JSON.stringify(evil))).toThrow(/key/);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    evil.profile.variants.wide.widgets[0].config = {};
    evil.profile.variants.wide.widgets[0].x = 11;
    expect(() => p.importText(JSON.stringify(evil))).toThrow();
  });
  it('import and load apply typed widget config validation (review finding)', () => {
    const store = kv();
    const p = new Profiles(store);
    const doc = JSON.parse(p.exportText('preset-drive'));
    const rpm = doc.profile.variants.wide.widgets.find((w: { type: string }) => w.type === 'rpm');
    rpm.config.segments = 1e8;
    expect(() => p.importText(JSON.stringify(doc))).toThrow(/segments/);
    rpm.config.segments = 20;
    const num = doc.profile.variants.wide.widgets.find((w: { type: string }) => w.type === 'value.numeric');
    num.config.channel = 'x'.repeat(200);
    expect(() => p.importText(JSON.stringify(doc))).toThrow(/channel/);
    num.config.channel = 'motec.SPEED';
    num.config.extra = 'dropped';
    const ok = p.importText(JSON.stringify(doc));
    const w = ok.variants.wide!.widgets.find((x) => x.type === 'value.numeric')!;
    expect(w.config.extra).toBeUndefined();
    // A stored profile with a bad config is skipped on load and kept for recovery.
    const saved = JSON.parse(store.getItem(STORE_KEY)!);
    saved.profiles[0].variants.wide.widgets.find((x: { type: string }) => x.type === 'rpm').config.segments = 1e8;
    store.setItem(STORE_KEY, JSON.stringify(saved));
    const again = new Profiles(store);
    expect(again.user).toHaveLength(0);
    expect(again.issues[0]!.code).toBe('invalid_config');
    expect(again.recoveryText()).toContain('1' + '00000000');
  });
  it('keeps every skipped document for recovery, bounded', () => {
    const store = kv();
    store.setItem(RECOVERY_KEY, 'older unreadable data');
    store.setItem(STORE_KEY, JSON.stringify({ schema: 1, profiles: [{ id: 'bad' }] }));
    const p = new Profiles(store);
    expect(p.issues).toHaveLength(1);
    expect(p.recoveryText()).toContain('older unreadable data');
    expect(p.recoveryText()).toContain('"bad"');
  });
});

describe('editor', () => {
  const user = (): Profile => ({ ...structuredClone(drive()), id: 'p-x', name: 'X', builtin: false });
  it('add/move/resize/configure/remove with undo and redo', () => {
    const e = new Editor(user(), 'wide');
    expect(e.add('plot.gg')).toBeNull(); // fit layout is full
    e.remove('drive-delta');
    const id = e.add('reference.delta')!;
    expect(id).toBeTruthy();
    expect(e.variant.widgets).toHaveLength(8);
    expect(e.move('drive-speed', 1, 0)).toBe(false); // collides with gear
    expect(e.resize('drive-speed', 0, -1)).toBe(true);
    expect(e.configure('drive-speed', { channel: 'motec.RPMS', label: 'Engine', decimals: 0, unit: '', min: null, max: null })).toEqual([]);
    expect(e.configure('drive-speed', { decimals: 12 })[0]!.key).toBe('decimals');
    expect(e.variant.widgets.find((w) => w.id === 'drive-speed')!.config.label).toBe('Engine');
    e.undo();
    expect(e.variant.widgets.find((w) => w.id === 'drive-speed')!.config.label).toBe('Speed');
    e.redo();
    expect(e.variant.widgets.find((w) => w.id === 'drive-speed')!.config.label).toBe('Engine');
    e.reset();
    expect(e.variant).toEqual(user().variants.wide);
  });
  it('bounds undo history and never overlaps', () => {
    const e = new Editor(user(), 'wide');
    for (let i = 0; i < 30; i++) e.resize('drive-trace', 0, i % 2 ? 1 : -1);
    expect(e.undoDepth).toBe(UNDO_LIMIT);
    const ws = e.variant.widgets;
    for (let i = 0; i < ws.length; i++) for (let j = i + 1; j < ws.length; j++) expect(overlaps(ws[i]!, ws[j]!)).toBe(false);
  });
  it('editing one breakpoint keeps the other variants', () => {
    const e = new Editor(user(), 'compact');
    e.resize('drive-trace', 0, -1);
    expect(e.draft.variants.wide).toEqual(user().variants.wide);
    expect(e.draft.variants.compact!.widgets.find((w) => w.id === 'drive-trace')!.h).toBe(8);
  });
});

describe('sidebar (CR-006)', () => {
  const analysis = () => presets().find((p) => p.id === 'preset-analysis')!;
  const user = (): Profile => ({ ...structuredClone(analysis()), id: 'p-a', name: 'A', builtin: false });

  it('Analysis puts catalog and quality in a 3-column sidebar on every variant', () => {
    for (const bp of ['wide', 'compact'] as const) {
      const v = analysis().variants[bp]!;
      expect(v.sidebar).toBe(3);
      const { side, main } = splitSidebar(v);
      expect(side.map((w) => w.type).sort()).toEqual(['data.quality', 'session.catalog']);
      expect(main.every((w) => w.x === 3 && w.w === 9)).toBe(true);
      expect(() => validateVariant(v)).not.toThrow();
    }
    // Portrait (derived) keeps the regions apart, so the sidebar can still
    // open as a drawer, and the plots span the whole main region.
    const p = variantFor(analysis(), 'portrait', minHeight);
    expect(p.derived).toBe(true);
    expect(p.variant.sidebar).toBe(3);
    expect(() => validateVariant(p.variant)).not.toThrow();
    expect(splitSidebar(p.variant).main.every((w) => w.x === 3 && w.w === 9)).toBe(true);
  });

  it('validates the boundary and keeps older profiles valid', () => {
    const v = analysis().variants.wide!;
    expect(() => validateVariant({ ...v, sidebar: 0 })).toThrow(LayoutError);
    expect(() => validateVariant({ ...v, sidebar: 7 })).toThrow(LayoutError);
    expect(() => validateVariant({ ...v, sidebar: 2.5 })).toThrow(LayoutError);
    // Column 2 cuts through the 3-wide catalog.
    expect(() => validateVariant({ ...v, sidebar: 2 })).toThrow(/crosses the sidebar boundary/);
    // A profile without the field (all SPEC-002 v0.0.2-candidate and older
    // profiles) validates unchanged and has no sidebar.
    const { sidebar: _s, ...old } = v;
    void _s;
    const back = validateVariant(JSON.parse(JSON.stringify(old)));
    expect(back.sidebar).toBeUndefined();
    expect(back).toEqual(old);
    // null (e.g. hand-edited export) is the same as absent.
    expect(validateVariant({ ...old, sidebar: null }).sidebar).toBeUndefined();
    // The field round-trips through a stored profile.
    const prof = validateProfile(JSON.parse(JSON.stringify(user())));
    expect(prof.variants.wide!.sidebar).toBe(3);
  });

  it('collision checks reject placements across the sidebar edge', () => {
    const v = analysis().variants.wide!;
    expect(straddles({ x: 2, y: 0, w: 2, h: 1 }, 3)).toBe(true);
    expect(straddles({ x: 3, y: 0, w: 2, h: 1 }, 3)).toBe(false);
    expect(straddles({ x: 2, y: 0, w: 2, h: 1 }, undefined)).toBe(false);
    expect(fits([], { x: 1, y: 0, w: 4, h: 2 }, 32, undefined, 3)).toBe(false);
    expect(fits([], { x: 1, y: 0, w: 4, h: 2 }, 32)).toBe(true);
    // Widen the catalog into the main region: rejected, layout retained.
    expect(tryPlace(v, 'ana-catalog', { x: 0, y: 0, w: 4, h: 20 }, { w: 3, h: 6 })).toBeNull();
    const freed = v.widgets.filter((w) => w.id !== 'ana-catalog');
    const spot = findFree(freed, 2, 6, 32, 3)!;
    expect(spot).toEqual({ x: 0, y: 0 });
    expect(findFree(freed, 4, 6, 32, 3)).toBeNull();
  });

  it('editor: set/remove the sidebar, keyboard moves jump the edge', () => {
    const e = new Editor(user(), 'wide');
    expect(e.setSidebar(2)).toBe(false); // would cut the catalog
    expect(e.variant.sidebar).toBe(3);
    expect(e.setSidebar(0)).toBe(true);
    expect(e.variant.sidebar).toBeUndefined();
    e.undo();
    expect(e.variant.sidebar).toBe(3);
    // Free the main region next to the quality panel (rows 20–32), then
    // move it across the edge with one key press each way: it lands right
    // of the sidebar or back inside it, never on the boundary.
    e.remove('ana-steer');
    e.remove('ana-g');
    e.remove('ana-extra');
    expect(e.move('ana-quality', 1, 0)).toBe(true);
    expect(e.variant.widgets.find((w) => w.id === 'ana-quality')!.x).toBe(3);
    expect(e.move('ana-quality', -1, 0)).toBe(true);
    expect(e.variant.widgets.find((w) => w.id === 'ana-quality')!.x).toBe(0);
    // Added widgets never straddle the edge.
    const id = e.add('plot.gg')!;
    const g = e.variant.widgets.find((w) => w.id === id)!;
    expect(straddles(g, 3)).toBe(false);
    expect(() => validateVariant(JSON.parse(JSON.stringify(e.variant)))).not.toThrow();
  });
});

describe('SPEC-003 profile compatibility (ADR-0008 §2)', () => {
  const legacy = (widgets: unknown[]) => ({
    schema: 1,
    id: 'user-legacy',
    name: 'Legacy',
    origin: 'preset-drive',
    builtin: false,
    updated: 1,
    variants: { wide: { mode: 'fit', rows: 24, widgets } },
  });
  it('migrates the v1 delta placeholder to v2 with default config', () => {
    const p = validateProfile(legacy([{ id: 'd', type: 'reference.delta', version: 1, x: 0, y: 0, w: 4, h: 6, config: {} }]));
    const w = p.variants.wide!.widgets[0]!;
    expect(w.version).toBe(2);
    expect(w.config).toEqual({ show_speed: true, show_overlays: true });
  });
  it('leaves profiles without reference widgets byte-for-byte unchanged', () => {
    const raw = legacy([{ id: 's', type: 'value.numeric', version: 1, x: 0, y: 0, w: 4, h: 6, config: { channel: 'motec.SPEED', label: 'Speed', unit: '', decimals: 0, min: null, max: null } }]);
    const before = JSON.stringify(raw);
    const p = validateProfile(structuredClone(raw));
    expect(JSON.stringify({ ...raw, variants: p.variants })).toBe(before);
  });
  it('ships an editable Compare preset and keeps Drive at 24 fit rows', () => {
    const cmp = presets().find((p) => p.id === 'preset-compare')!;
    expect(cmp).toBeTruthy();
    expect(() => validateProfile(cmp)).not.toThrow();
    const types = new Set(Object.values(cmp.variants).flatMap((v) => v!.widgets.map((w) => w.type)));
    for (const t of ['reference.select', 'reference.delta', 'reference.trace', 'reference.events']) expect(types.has(t)).toBe(true);
    const d = presets().find((p) => p.id === 'preset-drive')!;
    expect(d.variants.wide!.mode).toBe('fit');
    expect(d.variants.wide!.rows).toBe(24);
  });
});
