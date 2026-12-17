import { describe, expect, it, vi } from 'vitest';

vi.mock('../api', () => ({ api2: { trackGeometry: vi.fn(async () => ({ sections: [], markers: [] })) } }));

import { MAX_TRAIL_POINTS, TrackStore, type TrackStateMsg } from './track.svelte';
import type { PositionFrame, VehiclePos } from '../track/posframe';

const GID = 'deadbeef' + '0'.repeat(56);

function state(epoch: number, over: Partial<TrackStateMsg> = {}): TrackStateMsg {
  return {
    type: 'track_state',
    epoch,
    session_id: 's-1',
    status: 'available',
    reason: null,
    geometry: { id: GID } as TrackStateMsg['geometry'],
    source: null,
    rate_hz: 20,
    stale_after_ms: 1000,
    ...over,
  };
}

function veh(id: number, x: number | null, o: Partial<VehiclePos> = {}): VehiclePos {
  return { id, xy: x === null ? null : [x, 0], heading: 0, progress: null, racePos: null, inPit: null, ageMs: 0, stale: false, discontinuity: false, quality: 1, ...o };
}

function frame(epoch: number, tS: number, vs: VehiclePos[], o: Partial<PositionFrame> = {}): PositionFrame {
  return { epoch, geometryTag: 0xdeadbeef, seq: 1n, tNs: tS * 1e9, reset: false, own: 0, vehicles: vs, ...o };
}

describe('track store', () => {
  it('accepts frames only for the current state, epoch and geometry', () => {
    const t = new TrackStore();
    expect(t.applyFrame(frame(1, 0, [veh(0, 0)]))).toBe(false); // no state yet
    t.applyState(state(1));
    expect(t.applyFrame(frame(2, 0, [veh(0, 0)]))).toBe(false); // other epoch
    expect(t.applyFrame(frame(1, 0, [veh(0, 0)], { geometryTag: 7 }))).toBe(false); // other geometry
    expect(t.applyFrame(frame(1, 0, [veh(0, 0)], { reset: true }))).toBe(true);
    t.applyState(state(1, { status: 'unavailable', geometry: null }));
    expect(t.vehicles.size).toBe(0);
    expect(t.applyFrame(frame(1, 0.05, [veh(0, 1)]))).toBe(false); // unavailable: nothing drawn
  });

  it('interpolates only between continuous valid samples', () => {
    const t = new TrackStore();
    t.applyState(state(1));
    t.applyFrame(frame(1, 0, [veh(0, 0)], { reset: true }), 0);
    const tr = t.vehicles.get(0)!;
    expect(t.render(tr, 10, 50)).toEqual({ x: 0, y: 0, h: 0, stale: false }); // no previous: last sample
    t.applyFrame(frame(1, 0.05, [veh(0, 10)]), 100);
    expect(t.render(tr, 125, 50)!.x).toBeCloseTo(5, 6); // halfway
    // discontinuity (teleport): no interpolation, a new trail segment
    t.applyFrame(frame(1, 0.1, [veh(0, 500, { discontinuity: true })]), 200);
    expect(t.render(tr, 210, 50)!.x).toBe(500);
    expect(tr.trail[tr.trail.length - 1]!.gap).toBe(true);
    // stale: drawn as stale, never interpolated or added to the trail
    const n = tr.trail.length;
    t.applyFrame(frame(1, 0.15, [veh(0, 510, { stale: true })]), 300);
    expect(t.render(tr, 310, 50)).toEqual({ x: 510, y: 0, h: 0, stale: true });
    expect(tr.trail).toHaveLength(n);
    // after stale: the next sample starts a new segment
    t.applyFrame(frame(1, 0.2, [veh(0, 512)]), 400);
    expect(tr.prev).toBeNull();
    expect(tr.trail[tr.trail.length - 1]!.gap).toBe(true);
    // missing position: nothing to draw
    t.applyFrame(frame(1, 0.25, [veh(0, null)]), 500);
    expect(t.render(tr, 510, 50)).toBeNull();
  });

  it('reset frames and new epochs clear trails; trails are bounded', () => {
    const t = new TrackStore();
    t.applyState(state(1));
    for (let k = 0; k < MAX_TRAIL_POINTS + 300; k++) t.applyFrame(frame(1, k * 0.01, [veh(0, k * 0.1)]), k);
    const tr = t.vehicles.get(0)!;
    expect(tr.trail.length).toBeLessThanOrEqual(MAX_TRAIL_POINTS);
    expect(tr.trail[0]!.gap).toBe(true);
    // a long run: the 60 s bound
    for (let k = 0; k < 900; k++) t.applyFrame(frame(1, 20 + k * 0.1, [veh(0, k)]), 2000 + k);
    expect(tr.trail[tr.trail.length - 1]!.t - tr.trail[0]!.t).toBeLessThanOrEqual(60e9);
    t.applyState(state(2));
    expect(t.vehicles.size).toBe(0);
    t.applyFrame(frame(2, 200, [veh(0, 1)], { reset: true }));
    expect(t.vehicles.get(0)!.trail).toHaveLength(1);
  });

  it('own position at a cursor time from the trail, never across gaps', () => {
    const t = new TrackStore();
    t.applyState(state(1));
    t.applyFrame(frame(1, 1, [veh(0, 0)], { reset: true }));
    t.applyFrame(frame(1, 2, [veh(0, 10)]));
    t.applyFrame(frame(1, 3, [veh(0, 900, { discontinuity: true })]));
    expect(t.ownAt(1.5e9)!.x).toBeCloseTo(5, 6);
    expect(t.ownAt(2.5e9)!.x).toBe(10); // the gap is not bridged
    expect(t.ownAt(0.5e9)).toBeNull();
    expect(t.ownAt(9e9)).toBeNull();
    expect(t.ownTimeNear(9, 0, 5)).toBe(2e9);
    expect(t.ownTimeNear(400, 0, 5)).toBeNull();
  });

  it('opponents are separate vehicles; vanished vehicles are removed', () => {
    const t = new TrackStore();
    t.applyState(state(1));
    t.applyFrame(frame(1, 0, [veh(0, 0), veh(1, 5, { racePos: 2 }), veh(2, 9, { racePos: 1 })], { reset: true }));
    expect(t.vehicles.size).toBe(3);
    expect(t.vehicles.get(0)!.own).toBe(true);
    expect(t.vehicles.get(1)!.own).toBe(false);
    t.applyFrame(frame(1, 0.05, [veh(0, 1), veh(2, 10)]));
    expect([...t.vehicles.keys()].sort()).toEqual([0, 2]);
  });
});
