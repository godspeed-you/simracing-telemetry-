import { describe, expect, it } from 'vitest';
import { converter, formatDuration, formatNumber, unitsFor } from './units';

describe('units', () => {
  it('formats durations without 60-second overflow', () => {
    expect(formatDuration(59_970_000_000)).toBe('1:00.0');
    expect(formatDuration(119_960_000_000)).toBe('2:00.0');
    expect(formatDuration(3_725_000_000_000)).toBe('1:02:05.0');
    expect(formatDuration(NaN)).toBe('—');
  });
  it('never prints -0 and keeps non-finite as a dash', () => {
    expect(formatNumber(-0.0001, 1)).toBe('0.0');
    expect(formatNumber(NaN, 1)).toBe('—');
  });
  it('converts verified units and leaves unknown units raw', () => {
    const speed = { si_unit: 'm/s', to_si: [1, 0] as [number, number], source_unit: 'm/s' };
    expect(converter(speed as never, 'km/h').f(10)).toBeCloseTo(36);
    const pct = { si_unit: 'ratio', to_si: [0.01, 0] as [number, number], source_unit: '%' };
    expect(converter(pct as never, '%').f(42)).toBeCloseTo(42);
    const gear = { si_unit: null, to_si: null, source_unit: 'no' };
    const c = converter(gear as never, 'km/h');
    expect(c.raw).toBe(true);
    expect(c.f(3)).toBe(3);
    expect(unitsFor(gear as never)[0]!.label).toBe('no (raw)');
    const psi = { si_unit: 'Pa', to_si: [6894.757293168361, 0] as [number, number], source_unit: 'psi' };
    expect(converter(psi as never, 'psi').f(26.5)).toBeCloseTo(26.5);
    expect(converter(psi as never, 'bar').f(14.5038)).toBeCloseTo(1.0, 3);
  });
});
