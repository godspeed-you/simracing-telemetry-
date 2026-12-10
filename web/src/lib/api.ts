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

export function streamUrl(): string {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${location.host}/api/v1/stream`;
}
