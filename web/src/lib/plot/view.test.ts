import { describe, expect, it } from 'vitest';
import { ViewState } from './view.svelte';
import { Ring } from '../stream/ring';
import type { Telemetry } from '../stream/telemetry.svelte';

function fakeTel() {
  const ring = new Ring();
  ring.push(1e9, 10, 0);
  return { rings: new Map([[0, ring]]), latest: new Map([[0, { t: 1e9, v: 10, q: 0 }]]), positionNs: 1e9 } as unknown as Telemetry & {
    latest: Map<number, { t: number; v: number; q: number }>;
  };
}

describe('ViewState freeze (review finding: frozen numbers must not update)', () => {
  it('snapshots latest values with the rings and releases them on unfreeze', () => {
    const tel = fakeTel();
    const v = new ViewState();
    v.freeze(tel);
    // New live data arrives after the freeze.
    tel.latest.set(0, { t: 2e9, v: 99, q: 0 });
    tel.rings.get(0)!.push(2e9, 99, 0);
    expect(v.latest(tel, 0)!.v).toBe(10);
    expect(v.ring(tel, 0)!.length).toBe(1);
    expect(v.endNs(tel)).toBe(1e9);
    v.unfreeze();
    expect(v.latest(tel, 0)!.v).toBe(99);
    expect(v.ring(tel, 0)!.length).toBe(2);
  });
});
