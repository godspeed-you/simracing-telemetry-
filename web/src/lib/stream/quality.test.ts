import { describe, expect, it } from 'vitest';
import { V_INVALID, V_STALE, V_VALID } from '../protocol/frame';
import type { ChannelInfo } from '../protocol/messages';
import { valueState, type StateInputs } from './quality';

const ch = { index: 0, id: 'acevo.speed', status: 'available', nominal_hz: null, quality: [], unsupported_reason: null } as unknown as ChannelInfo;
const base: StateInputs = { conn: 'live', lifecycle: 'playing', hasSchema: true, frozen: false, positionNs: 1_000_000_000 };
const at = (t: number, v = 12.5, q = V_VALID) => ({ t, v, q });

describe('valueState', () => {
  it('keeps a valid zero distinct from every non-value state', () => {
    const z = valueState(ch, at(990_000_000, 0), base);
    expect(z.kind).toBe('valid');
    expect(z.value).toBe(0);
    expect(valueState(ch, undefined, base).kind).toBe('nodata');
    expect(valueState(undefined, undefined, base).kind).toBe('missing');
    expect(valueState(ch, at(990_000_000, 0, V_INVALID), base).kind).toBe('invalid');
    expect(Number.isNaN(valueState(ch, at(990_000_000, 0, V_INVALID), base).value)).toBe(true);
    expect(valueState(ch, at(990_000_000, 3, V_STALE), base).kind).toBe('stale');
  });

  it('ages a silent channel into stale (irregular cadence: 1 s window)', () => {
    expect(valueState(ch, at(100_000_000), base).kind).toBe('valid');
    expect(valueState(ch, at(100_000_000), { ...base, positionNs: 1_200_000_000 }).kind).toBe('stale');
  });

  it('names the reason when a live source is not delivering', () => {
    // waiting and unsupported: no value at all, whatever was received before
    const w = valueState(ch, at(990_000_000), { ...base, lifecycle: 'idle', hasSchema: false, live: 'waiting' });
    expect([w.kind, w.label, Number.isNaN(w.value)]).toEqual(['idle', 'waiting for game', true]);
    const u = valueState(ch, at(990_000_000), { ...base, lifecycle: 'error', live: 'unsupported' });
    expect([u.kind, u.label]).toEqual(['idle', 'unsupported game version']);
    // disconnected and paused: the last value is held and labelled, never current
    const d = valueState(ch, at(990_000_000), { ...base, lifecycle: 'ended', live: 'disconnected' });
    expect([d.kind, d.label, d.value]).toEqual(['held', 'game disconnected', 12.5]);
    const p = valueState(ch, at(990_000_000), { ...base, lifecycle: 'paused', live: 'paused' });
    expect([p.kind, p.label]).toEqual(['held', 'game paused']);
    // live: a current value is valid; the browser link still wins
    expect(valueState(ch, at(990_000_000), { ...base, live: 'live' }).kind).toBe('valid');
    expect(valueState(ch, at(990_000_000), { ...base, live: 'live', conn: 'disconnected' }).kind).toBe('noconn');
    // replay is unchanged
    expect(valueState(ch, at(990_000_000), { ...base, lifecycle: 'ended' }).label).toBe('ended');
  });
});
