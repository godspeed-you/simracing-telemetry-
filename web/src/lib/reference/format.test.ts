import { describe, expect, it } from 'vitest';
import { deltaResolution, deltaView, directional, fmtSigned, speedResolution } from './format';
import type { CmpPoint } from '../protocol/cmpframe';

const p = (o: Partial<CmpPoint>): CmpPoint => ({ t: 1, u: 10, delta: 0.42, dv: 0, h: 3, q: 2, r: 0, st: 0.04, sv: 0.04, ...o });

describe('reference formatter', () => {
  it('uses the engine resolution thresholds', () => {
    expect(deltaResolution(0.03)).toBe(0.1);
    expect(deltaResolution(0.2)).toBe(0.5);
    expect(deltaResolution(0.9)).toBe(1);
    expect(deltaResolution(2)).toBeNull();
    expect(speedResolution(NaN)).toBeNull();
    expect(fmtSigned(0.26, 0.5, 's')).toBe('+0.5 s');
    expect(fmtSigned(-0.04, 0.1, 's')).toBe('0.0 s');
    expect(fmtSigned(1.2, null, 's')).toBeNull();
  });

  it('never shows a number without a selection, when stale or unavailable', () => {
    expect(deltaView(p({}), { selected: false, live: true }).main).toBe('Select a reference');
    expect(deltaView(p({}), { selected: true, live: false }).main).toBe('—');
    const u = deltaView(p({ q: 0, r: 2 }), { selected: true, live: true });
    expect(u.main).toBe('—');
    expect(u.detail).toContain('horizon');
    expect(deltaView(p({}), { selected: true, live: true, slotReason: 'layout differs' }).detail).toBe('layout differs');
  });

  it('labels every state in text and only gives a direction when anchored and significant', () => {
    const a = deltaView(p({}), { selected: true, live: true });
    expect(a.main).toBe('+0.4 s');
    expect(a.label).toBe('Estimated · unverified timing');
    expect(a.direction).toBe('slower');
    const prov = deltaView(p({ q: 1 }), { selected: true, live: true });
    expect(prov.label).toBe('provisional');
    expect(prov.direction).toBeNull();
    const small = deltaView(p({ delta: 0.05 }), { selected: true, live: true });
    expect(small.direction).toBeNull();
    const norm = deltaView(p({ q: 3 }), { selected: true, live: true });
    expect(norm.kind).toBe('lower');
    expect(norm.direction).toBeNull();
    expect(directional(2, -0.2, 0.05)).toBe(true);
    expect(directional(1, -10, 0.05)).toBe(false);
  });

  it('contains no PB, valid-lap or BTG wording', () => {
    const texts = [0, 1, 2, 3, 4].flatMap((q) => {
      const v = deltaView(p({ q }), { selected: true, live: true });
      return [v.main, v.label, v.detail];
    });
    for (const t of texts) expect(t).not.toMatch(/\b(PB|personal best|valid lap|bridge|BTG)\b/i);
  });
});

describe('time scale', () => {
  it('derives v_ref from the current speed and the speed delta', async () => {
    const { sigmaOf } = await import('./format');
    const pt = { t: 1, u: 1, delta: 0.3, dv: -2, h: 3, q: 2, r: 0, st: NaN, sv: NaN };
    expect(sigmaOf(pt, 40)).toBeCloseTo(3 / 42);
    expect(sigmaOf(pt)).toBeCloseTo(3 / 5);
    expect(sigmaOf({ ...pt, st: 0.01 }, 40)).toBe(0.01);
  });
});
