// Same-origin HTTP API client (docs/PROTOCOL-002.md §1). The CSRF token is
// kept in memory only (never localStorage); the session itself is an
// HttpOnly cookie the script cannot read.

import type { CatalogItem, Role, SessionDetail, StateMsg } from './protocol/messages';

export interface AuthInfo {
  authenticated: boolean;
  role: Role | null;
  csrf: string | null;
  expires_at_unix: number | null;
  mode: 'local' | 'lan';
  pairing_required: boolean;
  control_enabled: boolean;
  /** Pairing mode and state (ADR-0009); never contains PINs. */
  pairing?: PairingStatus;
}

export interface PairingStatus {
  mode: 'pin' | 'code';
  state: 'open' | 'expired' | 'locked' | 'closed' | 'not_required';
  expires_in_s: number | null;
}

export interface Capabilities {
  server: string;
  version: string;
  build_id: string;
  protocols: number[];
  mode: 'local' | 'lan';
  tls: boolean;
  pairing_required: boolean;
  control_enabled: boolean;
  role: Role | null;
  rates_hz: number[];
  speeds: number[];
  limits: Record<string, number>;
}

export interface CatalogPage {
  total: number;
  offset: number;
  limit: number;
  items: CatalogItem[];
}

export type CommandOp = 'select' | 'play' | 'pause' | 'resume' | 'seek' | 'speed' | 'restart' | 'stop';

export interface CommandResult {
  id: string;
  result: 'accepted' | 'applied' | 'rejected';
  reason: string | null;
  state?: StateMsg;
}

export class ApiError extends Error {
  constructor(
    public readonly status: number,
    public readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

let csrf: string | null = null;
let cmdSeq = 0;

async function call<T>(method: 'GET' | 'POST', path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (method === 'POST') {
    headers['Content-Type'] = 'application/json';
    if (csrf) headers['X-Simtel-CSRF'] = csrf;
  }
  const res = await fetch(path, {
    method,
    headers,
    body: body === undefined ? (method === 'POST' ? '{}' : undefined) : JSON.stringify(body),
    credentials: 'same-origin',
    cache: 'no-store',
    redirect: 'error',
  });
  let data: unknown = null;
  try {
    data = await res.json();
  } catch {
    /* non-JSON error */
  }
  if (!res.ok) {
    const e = (data as { error?: { code?: string; message?: string } } | null)?.error;
    throw new ApiError(res.status, e?.code ?? `http_${res.status}`, e?.message ?? res.statusText);
  }
  return data as T;
}

export const api = {
  async authSession(): Promise<AuthInfo> {
    const a = await call<AuthInfo>('GET', '/api/v1/auth/session');
    csrf = a.csrf ?? null;
    return a;
  },
  async pair(code: string): Promise<{ role: Role; csrf: string; expires_at_unix: number }> {
    const r = await call<{ role: Role; csrf: string; expires_at_unix: number }>('POST', '/api/v1/auth/pair', { code: code.trim() });
    csrf = r.csrf;
    return r;
  },
  async logout(): Promise<void> {
    try {
      await call('POST', '/api/v1/auth/logout');
    } finally {
      csrf = null;
    }
  },
  revokeAll: () => call<{ revoked: number }>('POST', '/api/v1/auth/revoke-all'),
  capabilities: () => call<Capabilities>('GET', '/api/v1/capabilities'),
  sessions: (offset = 0, limit = 50, q = '', nonEmpty = false) => {
    const p = new URLSearchParams({ offset: String(offset), limit: String(limit) });
    if (q) p.set('q', q);
    if (nonEmpty) p.set('non_empty', 'true');
    return call<CatalogPage>('GET', `/api/v1/sessions?${p.toString()}`);
  },
  session: (id: string) => call<SessionDetail>('GET', `/api/v1/sessions/${encodeURIComponent(id)}`),
  state: () => call<StateMsg>('GET', '/api/v1/replay/state'),
  diagnostics: () => call<Record<string, unknown>>('GET', '/api/v1/diagnostics'),
  command(op: CommandOp, fields: { session_id?: string | null; epoch?: number; position_ns?: number; speed?: number }): Promise<CommandResult> {
    cmdSeq = (cmdSeq + 1) % 1_000_000;
    const id = `c-${Date.now().toString(36)}-${cmdSeq}`;
    const body: Record<string, unknown> = { id, op };
    for (const [k, v] of Object.entries(fields)) if (v !== undefined && v !== null) body[k] = v;
    return call<CommandResult>('POST', '/api/v1/replay/commands', body);
  },
};

// ------------------------------------------------------------- API v2

export interface IntervalInfo {
  index: number;
  key: string;
  start: { t_ns: number; source: string; raw_value: number | null; unit: string | null; resolution_ns: number; speed_mps: number | null; note: string | null };
  end: { t_ns: number; source: string; raw_value: number | null; unit: string | null; resolution_ns: number; speed_mps: number | null; note: string | null };
  class: 'verified' | 'consistent' | 'inconsistent' | 'interrupted' | 'partial';
  reasons: string[];
  duration_ns: number;
  distance_m: number | null;
  turns: number | null;
  resets: number;
  stops: number;
  reverse: boolean;
  breaks: number;
  bridged: number;
  timing: string;
  direction: string | null;
  distance_check: string;
}

export interface SessionAnalysis {
  session_id: string;
  analysis: {
    session: string;
    car: string | null;
    simulator: string | null;
    layout: { status: string; layout: string | null; reason: string | null; evidence: { source: string; layout: string; raw: string; active: boolean }[] };
    duplicate_of: string | null;
    family_coverage: string | null;
    stats: { limiter_mps: number | null; limiter_n: number; median_m: number | null; closed_n: number };
    timing_domain: string;
    intervals: IntervalInfo[];
    missing: string[];
    lap_beacon: string;
  };
  family: { members: string[]; representative: string; coverage: string; notes: string[] } | null;
  relations: { a: string; b: string; kind: string; run_samples: number; evidence: string }[];
  relations_evaluated: boolean;
}

export interface ReferenceInfo {
  id: string;
  version: number;
  kind: string;
  label: string;
  car: string;
  layout: string;
  status: string;
  status_reason: string | null;
  session_id: string;
  interval_key: string;
  t0_ns: number;
  t1_ns: number;
  eligible: boolean;
  unavailable_reason: string | null;
  selection_slot: number | null;
}

export interface CompareRequest {
  session_id: string;
  interval_key: string;
  references: string[];
  partial_start_ns?: number;
}

export const api2 = {
  capabilities: () => call<Record<string, unknown>>('GET', '/api/v2/capabilities'),
  /** Track geometry by content id (immutable; ADR-0010). */
  trackGeometry: (id: string) => call<unknown>('GET', `/api/v2/track/geometry/${encodeURIComponent(id)}`),
  analysis: (id: string) => call<SessionAnalysis>('GET', `/api/v2/sessions/${encodeURIComponent(id)}/analysis`),
  references: () => call<{ references: ReferenceInfo[] }>('GET', '/api/v2/references'),
  trace: (id: string, roles: string[]) =>
    call<{ reference_id: string; length_m: number; duration_s: number; anchors_m: number[]; channels: { role: string; unit?: string; available: boolean; decimated?: boolean; d_m?: number[]; v?: number[] }[] }>(
      'GET',
      `/api/v2/references/${encodeURIComponent(id)}/trace?channels=${encodeURIComponent(roles.join(','))}`,
    ),
  createReference: (b: { session_id: string; interval_key: string; label: string; partial?: [number, number] }) => call<{ result: { id: string; version: number }; orphaned: unknown[] }>('POST', '/api/v2/references', b),
  retire: (id: string) => call('POST', `/api/v2/references/${encodeURIComponent(id)}/retire`),
  relabel: (id: string, label: string) => call('POST', `/api/v2/references/${encodeURIComponent(id)}/relabel`, { label }),
  comparison: () => call<{ state: unknown; epoch: number }>('GET', '/api/v2/comparison'),
  setComparison: (references: string[], epoch?: number) => call('POST', '/api/v2/comparison', epoch === undefined ? { references } : { references, epoch }),
  compare: (r: CompareRequest) => call<Record<string, unknown>>('POST', '/api/v2/compare', r),
  export: (r: CompareRequest) => call<{ format: string; report: unknown; traces_csv: string; events_csv: string }>('POST', '/api/v2/export', r),
  assignLayout: (session_id: string, layout: string | null) => call('POST', '/api/v2/layouts', { session_id, layout, confirm: true }),
  undoLayout: (session_id: string) => call('POST', '/api/v2/layouts/undo', { session_id }),
  family: (op: 'split' | 'merge' | 'representative', a: string, b?: string) => call('POST', '/api/v2/families', b ? { op, a, b } : { op, a }),
  familyUndo: (id: number) => call('POST', '/api/v2/families/undo', { id }),
  overrides: () => call<{ overrides: unknown[]; log: { at_unix: number; actor: string; action: string; detail: string }[] }>('GET', '/api/v2/overrides'),
};

export function streamUrl(): string {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${location.host}/api/v1/stream`;
}
