import { describe, expect, it } from 'vitest';
import { Ring } from './ring';
import { V_GAP, V_INVALID } from '../protocol/frame';

const MS = 1_000_000;

function dump(r: Ring) {
  return Array.from({ length: r.length }, (_, i) => r.at(i));
}

describe('Ring', () => {
  it('is bounded and counts evictions', () => {
    const r = new Ring(8, 1); // 1 ns buckets: no thinning
    for (let i = 0; i < 20; i++) r.push(i * MS, i, 0);
    expect(r.length).toBe(8);
    expect(r.evicted).toBe(12);
    expect(r.first()).toBe(12 * MS);
    expect(r.last()).toBe(19 * MS);
    expect(r.lowerBound(15 * MS)).toBe(3);
  });
  it('rejects out-of-order samples', () => {
    const r = new Ring(8, 1);
    r.push(5, 1, 0);
    r.push(4, 2, 0);
    expect(r.length).toBe(1);
  });
  it('keeps every sample of slow channels (60 s fits 4096 points up to ~34 Hz)', () => {
    const r = new Ring();
    for (let i = 0; i < 20 * 60; i++) r.push(i * 50 * MS, Math.sin(i), 0); // 20 Hz, 60 s
    expect(r.length).toBe(1200);
    expect(r.merged).toBe(0);
  });
  it('envelope keeps timestamped min and max per bucket for dense channels', () => {
    const r = new Ring();
    // 200 Hz for 60 s: 12000 samples.
    for (let i = 0; i < 12000; i++) r.push(i * 5 * MS, (i * 37) % 101, 0);
    expect(r.length).toBeLessThanOrEqual(4096);
    expect(r.evicted).toBe(0);
    expect(r.merged).toBe(12000 - r.length);
    // Every retained sample is an actual input sample at its original time.
    for (const s of dump(r)) expect(s.v).toBe(((s.t / (5 * MS)) * 37) % 101);
    // Bucket extremes preserved.
    const b = r.bucketNs;
    const inBucket0 = Array.from({ length: 12000 }, (_, i) => ({ t: i * 5 * MS, v: (i * 37) % 101 })).filter((s) => s.t < b);
    const kept0 = dump(r).filter((s) => s.t < b);
    expect(Math.min(...kept0.map((s) => s.v))).toBe(Math.min(...inBucket0.map((s) => s.v)));
    expect(Math.max(...kept0.map((s) => s.v))).toBe(Math.max(...inBucket0.map((s) => s.v)));
    // Time order holds.
    const ts = dump(r).map((s) => s.t);
    expect([...ts].sort((a, c) => a - c)).toEqual(ts);
  });
  it('never merges invalid samples or gaps', () => {
    const r = new Ring();
    r.push(0, 1, 0);
    r.push(1, 2, 0);
    r.push(2, NaN, V_INVALID);
    r.push(3, 3, 0);
    r.gap(4);
    r.gap(5); // consecutive gaps collapse
    r.push(6, 4, 0);
    expect(dump(r).map((s) => s.q)).toEqual([0, 0, V_INVALID, 0, V_GAP, 0]);
  });
  it('clone is independent', () => {
    const r = new Ring(8, 1);
    r.push(1, 1, 0);
    const c = r.clone();
    r.push(2, 2, 0);
    expect(c.length).toBe(1);
    expect(r.length).toBe(2);
  });
});
