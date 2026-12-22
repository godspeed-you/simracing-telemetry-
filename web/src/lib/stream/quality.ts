// Per-value display state (SPEC-002 §3, F209). Every widget value goes
// through `valueState` so unsupported, missing, invalid, stale, paused,
// ended, disconnected and a valid zero can never look alike.

import { V_INVALID, V_STALE } from '../protocol/frame';
import type { ChannelInfo, Lifecycle, LiveSourceState } from '../protocol/messages';
import type { ConnState, Latest } from './telemetry.svelte';

export type ValueKind =
  | 'valid' // current measurement
  | 'held' // valid, but source paused/ended/frozen: not a new measurement
  | 'stale' // no new sample within the channel stale window while playing
  | 'invalid' // source marked the sample invalid
  | 'nodata' // channel present, no sample received yet
  | 'missing' // channel not in this session's schema
  | 'unsupported' // descriptor present but unsupported
  | 'noconn' // stream disconnected or not ready
  | 'idle'; // no session selected

export interface ValueState {
  kind: ValueKind;
  value: number;
  /** Age of the shown sample in source ns (position − sample time). */
  ageNs: number;
  label: string;
}

/** Unknown cadence fallback: 1 s (documented in docs/WIDGETS-002.md). */
export const UNKNOWN_CADENCE_STALE_NS = 1_000_000_000;

export function staleWindowNs(ch: ChannelInfo | undefined): number {
  const hz = ch?.nominal_hz;
  if (!hz || hz <= 0) return UNKNOWN_CADENCE_STALE_NS;
  return Math.max(3 * (1e9 / hz), 250_000_000);
}

export interface StateInputs {
  conn: ConnState;
  lifecycle: Lifecycle | null;
  hasSchema: boolean;
  frozen: boolean;
  positionNs: number;
  /** State of the live source; undefined for replay. */
  live?: LiveSourceState;
}

/** What a value of a live source is called while the source is not live. */
const LIVE_LABELS: Partial<Record<LiveSourceState, string>> = {
  waiting: 'waiting for game',
  disconnected: 'game disconnected',
  unsupported: 'unsupported game version',
  paused: 'game paused',
  stale: 'no new data',
};

const LABELS: Record<ValueKind, string> = {
  valid: '',
  held: 'held',
  stale: 'stale',
  invalid: 'invalid',
  nodata: 'no data',
  missing: 'not in session',
  unsupported: 'unsupported',
  noconn: 'disconnected',
  idle: 'no session',
};

export function valueState(ch: ChannelInfo | undefined, latest: Latest | undefined, s: StateInputs): ValueState {
  const mk = (kind: ValueKind, value = NaN, ageNs = NaN, label = LABELS[kind]): ValueState => ({ kind, value, ageNs, label });
  if (s.conn === 'disconnected' || s.conn === 'failed' || s.conn === 'connecting') return mk('noconn');
  // A live source that is not delivering: say why, never show a value as current.
  if (s.live === 'waiting' || s.live === 'unsupported') return mk('idle', NaN, NaN, LIVE_LABELS[s.live]);
  if (!s.lifecycle || s.lifecycle === 'idle' || !s.hasSchema) return mk('idle');
  if (!ch) return mk('missing');
  if (ch.status !== 'available') return mk('unsupported', NaN, NaN, ch.unsupported_reason ? `unsupported: ${ch.unsupported_reason}` : 'unsupported');
  // Source-specific: exported as all zero in this session (ADR-0008 §4).
  if (ch.quality.includes('all_zero_unavailable')) return mk('unsupported', NaN, NaN, 'not exported in this session (all zero)');
  if (!latest) return mk('nodata');
  const age = s.positionNs - latest.t;
  if (latest.q === V_INVALID) return mk('invalid', NaN, age);
  if (latest.q === V_STALE) return mk('stale', latest.v, age);
  if (s.conn === 'stale') return mk('stale', latest.v, age, 'connection stale');
  if (s.frozen) return mk('held', latest.v, age, 'frozen');
  if (s.live === 'disconnected') return mk('held', latest.v, age, LIVE_LABELS.disconnected);
  if (s.live === 'paused') return mk('held', latest.v, age, LIVE_LABELS.paused);
  if (s.lifecycle === 'paused') return mk('held', latest.v, age, 'paused');
  if (s.lifecycle === 'ended') return mk('held', latest.v, age, 'ended');
  if (s.lifecycle !== 'playing') return mk('held', latest.v, age, s.lifecycle);
  if (age > staleWindowNs(ch)) return mk('stale', latest.v, age);
  return mk('valid', latest.v, age);
}
