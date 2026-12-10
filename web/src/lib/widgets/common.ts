// Helpers shared by widget renderers.

import type { AppCtx } from '../app.svelte';
import type { Config } from '../layout/schema';
import type { ChannelInfo } from '../protocol/messages';
import { valueState, type ValueState } from '../stream/quality';
import { converter, formatNumber, type DisplayUnit } from '../units';

export interface Reading {
  ch: ChannelInfo | undefined;
  state: ValueState;
  text: string;
  unit: DisplayUnit;
  raw: boolean;
  display: number;
}

export function cfgStr(c: Config, k: string, d = ''): string {
  const v = c[k];
  return typeof v === 'string' ? v : d;
}

export function cfgNum(c: Config, k: string, d: number): number {
  const v = c[k];
  return typeof v === 'number' && Number.isFinite(v) ? v : d;
}

export function cfgOptNum(c: Config, k: string): number | null {
  const v = c[k];
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
}

/** Read one channel for display; call inside a $derived that reads app.tel.tick. */
export function read(app: AppCtx, id: string, unitId: string, decimals: number): Reading {
  const ch = id ? app.tel.byId.get(id) : undefined;
  const latest = ch ? app.view.latest(app.tel, ch.index) : undefined;
  const state = valueState(ch, latest, app.stateInputs());
  const conv = converter(ch, unitId);
  const display = conv.f(state.value);
  const text = Number.isFinite(display) && ['valid', 'held', 'stale'].includes(state.kind) ? formatNumber(display, decimals) : '—';
  return { ch, state, text, unit: conv.unit, raw: conv.raw, display };
}

export function rateLabel(ch: ChannelInfo | undefined): string {
  if (!ch) return '';
  return ch.nominal_hz ? `${ch.nominal_hz} Hz native` : `${ch.cadence} cadence`;
}
