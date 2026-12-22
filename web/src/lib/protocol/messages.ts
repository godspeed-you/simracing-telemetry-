import type { TrackStateMsg } from '../stream/track.svelte';
// JSON message types of protocol v1 (docs/PROTOCOL-002.md §2–§4) and the
// comparison messages of protocol v2 (docs/PROTOCOL-003.md).

export type Lifecycle = 'idle' | 'loading' | 'ready' | 'playing' | 'paused' | 'seeking' | 'ended' | 'error';
export type Role = 'viewer' | 'operator';

export interface ChannelInfo {
  index: number;
  id: string;
  name: string;
  source_unit: string;
  si_unit: string | null;
  to_si: [number, number] | null;
  unit_caveat: string | null;
  nominal_hz: number | null;
  cadence: 'uniform' | 'irregular' | 'unknown';
  scope: string;
  provenance: 'measured' | 'derived';
  status: 'available' | 'unsupported';
  unsupported_reason: string | null;
  canonical_id: string | null;
  mapping_verified: boolean;
  quality: string[];
  sample_count: number;
  kind: 'continuous' | 'discrete';
  /** Explicit unit interpretation rule (ADR-0008 §4), e.g. acevo-motec-g-1. */
  unit_interpretation?: { unit: string; status: string; rule: string; evidence: string } | null;
}

export interface Overlap {
  status: 'unknown' | 'possible';
  with: string[];
  rule: string;
}

export interface CatalogItem {
  id: string;
  status: string;
  synthetic: boolean;
  non_empty: boolean;
  car: string | null;
  venue: string | null;
  layout: string | null;
  duration_ns: number;
  channel_count: number;
  available_channels: number;
  total_samples: number;
  laps: number;
  uncertain_laps: number;
  rates_hz: number[];
  overlap: Overlap;
}

export interface LapInfo {
  index: number;
  start_ns: number;
  end_ns: number;
  boundary_source: string;
  certainty: 'verified' | 'uncertain';
  reasons: string[];
  valid: string;
  complete: string;
  pb_candidate: boolean;
}

export interface SessionDetail extends CatalogItem {
  schema_version: string;
  simulator: string | null;
  source_kind: string;
  parser: string;
  mapping_version: string;
  notes: string[];
  laps_detail: LapInfo[];
  channels: ChannelInfo[];
}

/** State of a live source (ADR-0014 §3); replay has none. */
export type LiveSourceState = 'waiting' | 'live' | 'paused' | 'game_replay' | 'stale' | 'disconnected' | 'unsupported';

export interface LiveSource {
  kind: string;
  state: LiveSourceState;
  detail: string;
  compat: string | null;
  abi: string | null;
  decoder: string | null;
  /** `off`, `on` or `stopped: <reason>`. */
  recording: string;
  synthetic: boolean;
}

export interface StateMsg {
  type: 'state';
  lifecycle: Lifecycle;
  generation: number;
  epoch: number;
  session_id: string | null;
  position_ns: number;
  duration_ns: number;
  speed: number;
  mode: 'replay' | 'live';
  synthetic: boolean;
  source_connected: boolean;
  /** Present only with a live source. */
  source?: LiveSource | null;
  control: { enabled: boolean; operators: number; viewers: number };
  last_command: { id: string; op: string; result: string } | null;
  error: string | null;
}

export interface SchemaMsg {
  type: 'schema';
  epoch: number;
  generation: number;
  session: CatalogItem;
  channels: ChannelInfo[];
  subscribed: number[];
  unavailable: string[];
  /** Requested id -> channel index, for ids resolved by canonical role (ADR-0014 §8). */
  aliases?: Record<string, number>;
}

export interface SnapshotMsg {
  type: 'snapshot';
  epoch: number;
  position_ns: number;
  latest: { ch: number; t_ns: number; v: number | null; validity: 'valid' | 'invalid' | 'stale' }[];
}

export interface WelcomeMsg {
  type: 'welcome';
  protocol: number;
  build_id: string;
  role: Role;
  rate_hz: number;
  heartbeat_ms: number;
  limits: { max_channels: number; max_points_per_block: number; frame_queue: number; reliable_queue: number; max_references?: number };
  comparison?: boolean;
}

export interface CmpSlotState {
  slot: number;
  role: 'primary' | 'overlay';
  reference_id: string;
  version: number;
  label: string;
  car: string;
  layout: string;
  kind: string;
  status: 'active' | 'unavailable';
  reason: string | null;
  length_m: number | null;
  duration_s: number | null;
  tag: number;
}

export interface ComparisonStateMsg {
  type: 'comparison_state';
  epoch: number;
  generation: number;
  status: 'inactive' | 'active' | 'unavailable' | 'store_not_migrated';
  session_id: string | null;
  reasons: string[];
  slots: CmpSlotState[];
  run: number | null;
  method: string;
  horizon_m: number;
  rules: [string, string][];
}

export interface ComparisonSnapshotMsg {
  type: 'comparison_snapshot';
  epoch: number;
  generation: number;
  slot: number;
  reference_id: string;
  run: number | null;
  revision: number;
  decimated: boolean;
  points: unknown[];
}

export interface ComparisonCorrectionMsg {
  type: 'comparison_correction';
  epoch: number;
  generation: number;
  slot: number;
  reference_id: string;
  run: number;
  revision: number;
  seq: number;
  t_from_ns: number;
  t_to_ns: number;
  truncated: boolean;
  decimated: boolean;
  points: unknown[];
}

export interface ComparisonRunMsg {
  type: 'comparison_run';
  epoch: number;
  generation: number;
  run: number;
  event: 'start' | 'end';
  t_ns: number;
  reason?: string;
  end_pair?: boolean;
  final?: { slot: number; delta_s: number | null; sigma_t_s: number | null; quality: string | null }[];
}

export interface HeartbeatMsg {
  type: 'heartbeat';
  epoch: number;
  position_ns: number;
  frame_seq: number;
  server_us: number;
  lifecycle: Lifecycle;
}

export interface ErrorMsg {
  type: 'error';
  code: string;
  message: string;
  fatal: boolean;
}

export interface PongMsg {
  type: 'pong';
  nonce: number;
  server_us: number;
}

export type ComparisonMsg = ComparisonStateMsg | ComparisonSnapshotMsg | ComparisonCorrectionMsg | ComparisonRunMsg;

export type ServerMsg =
  | WelcomeMsg
  | StateMsg
  | SchemaMsg
  | SnapshotMsg
  | HeartbeatMsg
  | ErrorMsg
  | PongMsg
  | ComparisonMsg
  | TrackStateMsg
  | { type: 'notice'; code: string; message: string };

/** Minimal structural validation of untrusted JSON before use. */
export function parseServerMsg(text: string): ServerMsg | null {
  if (text.length > 1 << 20) return null;
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof v !== 'object' || v === null) return null;
  const t = (v as { type?: unknown }).type;
  if (typeof t !== 'string') return null;
  switch (t) {
    case 'schema': {
      const s = v as SchemaMsg;
      if (!Array.isArray(s.channels) || s.channels.length > 4096 || !Array.isArray(s.subscribed)) return null;
      return s;
    }
    case 'snapshot':
      return Array.isArray((v as SnapshotMsg).latest) ? (v as SnapshotMsg) : null;
    case 'comparison_state': {
      const c = v as ComparisonStateMsg;
      return Array.isArray(c.slots) && c.slots.length <= 4 && Array.isArray(c.reasons) ? c : null;
    }
    case 'comparison_snapshot':
    case 'comparison_correction': {
      const c = v as ComparisonSnapshotMsg;
      return Array.isArray(c.points) && c.points.length <= 4096 && Number.isInteger(c.slot) && c.slot >= 0 && c.slot < 4 ? (v as ComparisonMsg) : null;
    }
    case 'comparison_run':
      return v as ComparisonRunMsg;
    case 'track_state': {
      const tsm = v as TrackStateMsg;
      return Number.isInteger(tsm.epoch) && ['available', 'unavailable', 'inactive'].includes(tsm.status) ? tsm : null;
    }
    case 'welcome':
    case 'state':
    case 'heartbeat':
    case 'error':
    case 'pong':
    case 'notice':
      return v as ServerMsg;
    default:
      return null;
  }
}
