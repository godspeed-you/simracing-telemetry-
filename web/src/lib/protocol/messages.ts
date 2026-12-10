// JSON message types of protocol v1 (docs/PROTOCOL-002.md §2–§4).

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

export interface StateMsg {
  type: 'state';
  lifecycle: Lifecycle;
  generation: number;
  epoch: number;
  session_id: string | null;
  position_ns: number;
  duration_ns: number;
  speed: number;
  mode: 'replay';
  synthetic: boolean;
  source_connected: boolean;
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
  limits: { max_channels: number; max_points_per_block: number; frame_queue: number; reliable_queue: number };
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

export type ServerMsg = WelcomeMsg | StateMsg | SchemaMsg | SnapshotMsg | HeartbeatMsg | ErrorMsg | PongMsg | { type: 'notice'; code: string; message: string };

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
