// Shared telemetry store and WebSocket client (docs/PROTOCOL-002.md §2).
// One socket per browser tab; widgets never open their own. Reactive state
// is coarse (state/schema/connection + one `tick` per animation frame);
// sample data lives in bounded rings outside Svelte's reactivity.

import { decodeFrame, SUPPORTED_PROTOCOLS, V_GAP, V_INVALID, type Frame } from '../protocol/frame';
import { decodeCmpFrame, isComparisonFrame } from '../protocol/cmpframe';
import { Comparison } from './comparison.svelte';
import { TrackStore } from './track.svelte';
import { decodePosFrame, isPositionFrame } from '../track/posframe';
import {
  parseServerMsg,
  type ChannelInfo,
  type SchemaMsg,
  type StateMsg,
  type WelcomeMsg,
} from '../protocol/messages';
import { Ring } from './ring';

export type ConnState = 'connecting' | 'live' | 'stale' | 'disconnected' | 'failed';

export interface Latest {
  t: number;
  v: number;
  q: number;
}

declare const __SIMTEL_BUILD_ID__: string;

const BACKOFF_MIN_MS = 500;
const BACKOFF_MAX_MS = 15_000;
const STALE_MS = 2_000;
const DEAD_MS = 5_000;
const STAT_WINDOW = 600;

function pct(xs: number[], p: number): number | null {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor(p * (s.length - 1)))]!;
}

export interface StreamStats {
  framesRx: number;
  framesObsolete: number;
  seqGaps: number;
  decimatedBlocks: number;
  bytesRx: number;
  bytesPerSec: number;
  fpsRx: number;
  renderFps: number;
  renderP95Ms: number | null;
  renderMedianMs: number | null;
  longFrames: number;
  /** server ingest → this tab's render, ms (needs clock correlation) */
  e2eP50Ms: number | null;
  e2eP95Ms: number | null;
  /** server flush → receive (ms) */
  rxP95Ms: number | null;
  clockRttMs: number | null;
  reconnects: number;
  buildMismatch: boolean;
}

export class Telemetry {
  conn = $state<ConnState>('connecting');
  connError = $state<string | null>(null);
  welcome = $state<WelcomeMsg | null>(null);
  srcState = $state<StateMsg | null>(null);
  schema = $state<SchemaMsg | null>(null);
  /** Bumped at most once per animation frame when data changed. */
  tick = $state(0);
  stats = $state<StreamStats>({
    framesRx: 0,
    framesObsolete: 0,
    seqGaps: 0,
    decimatedBlocks: 0,
    bytesRx: 0,
    bytesPerSec: 0,
    fpsRx: 0,
    renderFps: 0,
    renderP95Ms: null,
    renderMedianMs: null,
    longFrames: 0,
    e2eP50Ms: null,
    e2eP95Ms: null,
    rxP95Ms: null,
    clockRttMs: null,
    reconnects: 0,
    buildMismatch: false,
  });

  /** Track map positions (protocol 2 extension track-1). */
  track = new TrackStore();
  /** Shared comparison stream (protocol 2). */
  cmp = new Comparison();

  /** Source position (ns), updated per frame/heartbeat (non-reactive). */
  positionNs = 0;
  epoch = -1;
  rings = new Map<number, Ring>();
  latest = new Map<number, Latest>();
  byId = new Map<string, ChannelInfo>();
  /** Samples represented per channel since `rateSince` (observed rate). */
  private repr = new Map<number, number>();
  private rateSinceNs = NaN;
  observedHz = new Map<number, number>();
  /** Per-channel received sample counters by validity (this epoch). */
  counts = new Map<number, { valid: number; invalid: number; stale: number; gap: number }>();

  private ws: WebSocket | null = null;
  private wanted: string[] = [];
  private rate = 60;
  private lastMsg = 0;
  private lastSeq: bigint | null = null;
  private backoff = BACKOFF_MIN_MS;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private watchdog: ReturnType<typeof setInterval> | null = null;
  private statTimer: ReturnType<typeof setInterval> | null = null;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private dirty = false;
  private stopped = false;
  private everConnected = false;
  // clock correlation (best of recent pings, minimum RTT)
  private pings = new Map<number, number>();
  private offsets: { rtt: number; offsetUs: number }[] = [];
  private pendingIngest: number[] = [];
  private e2e: number[] = [];
  private rxLat: number[] = [];
  private renderIv: number[] = [];
  private lastRender = 0;
  private lastTickAt = 0;
  private framesWindow = 0;
  private bytesWindow = 0;
  private renderWindow = 0;

  constructor(private readonly url: string) {}

  start(channels: string[], rate = 60): void {
    this.wanted = [...channels];
    this.rate = rate;
    this.stopped = false;
    this.connect();
    this.watchdog = setInterval(() => this.checkLiveness(), 250);
    this.statTimer = setInterval(() => this.rollStats(), 1000);
    this.pingTimer = setInterval(() => this.ping(), 5000);
  }

  stop(): void {
    this.stopped = true;
    for (const t of [this.watchdog, this.statTimer, this.pingTimer]) if (t) clearInterval(t);
    if (this.reconnectTimer) clearTimeout(this.reconnectTimer);
    this.ws?.close(1000);
    this.ws = null;
  }

  /** Change the subscription (stable channel IDs) and/or rate. */
  subscribe(channels: string[], rate?: number): void {
    const same = channels.length === this.wanted.length && channels.every((c, i) => c === this.wanted[i]);
    if (same && (rate === undefined || rate === this.rate)) return;
    this.wanted = [...channels];
    if (rate !== undefined) this.rate = rate;
    // Before `welcome` the change is sent when the handshake completes.
    if (this.ws?.readyState === WebSocket.OPEN && this.welcome) this.sendSubscription();
  }

  /** What the server currently has for this socket (hello or last subscribe). */
  private sent: { channels: string[]; rate: number } | null = null;

  /** The wanted channels, cut to the server's advertised per-client limit. */
  private capped(): string[] {
    const max = this.welcome?.limits?.max_channels ?? 256;
    return this.wanted.slice(0, max);
  }

  private sendSubscription(): void {
    const channels = this.capped();
    const cur = this.sent;
    if (cur && cur.rate === this.rate && cur.channels.length === channels.length && cur.channels.every((c, i) => c === channels[i])) return;
    this.sent = { channels, rate: this.rate };
    this.ws?.send(JSON.stringify({ type: 'subscribe', channels, rate_hz: this.rate }));
  }

  get rateHz(): number {
    return this.rate;
  }

  channel(id: string): ChannelInfo | undefined {
    return this.byId.get(id);
  }

  ring(id: string): Ring | undefined {
    const c = this.byId.get(id);
    return c ? this.rings.get(c.index) : undefined;
  }

  latestOf(id: string): Latest | undefined {
    const c = this.byId.get(id);
    return c ? this.latest.get(c.index) : undefined;
  }

  /** Reconnect now (user action after a failure). */
  retry(): void {
    this.backoff = BACKOFF_MIN_MS;
    this.connError = null;
    this.conn = 'connecting';
    this.ws?.close();
    this.connect();
  }

  // ----------------------------------------------------------- connection

  private connect(): void {
    if (this.stopped) return;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.conn = this.everConnected ? 'disconnected' : 'connecting';
    let ws: WebSocket;
    try {
      ws = new WebSocket(this.url);
    } catch {
      this.scheduleReconnect();
      return;
    }
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    this.lastSeq = null;
    ws.onopen = () => {
      this.sent = { channels: this.capped(), rate: this.rate };
      ws.send(JSON.stringify({ type: 'hello', protocols: [...SUPPORTED_PROTOCOLS], rate_hz: this.sent.rate, channels: this.sent.channels, comparison: true, positions: true }));
      this.lastMsg = performance.now();
    };
    ws.onmessage = (ev) => {
      if (this.ws !== ws) return;
      this.lastMsg = performance.now();
      if (typeof ev.data === 'string') this.onText(ev.data);
      else if (ev.data instanceof ArrayBuffer) this.onBinary(ev.data);
    };
    ws.onclose = (ev) => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.welcome = null;
      this.sent = null;
      this.clearHistory();
      this.cmp.disconnect();
      this.track.disconnect();
      if (ev.code === 4401 || ev.code === 4403) {
        this.conn = 'failed';
        this.connError = 'auth';
        return;
      }
      if (ev.code === 4406) {
        this.conn = 'failed';
        this.connError = 'protocol';
        return;
      }
      if (ev.code === 4400) {
        // The server rejected one of our messages: retrying would repeat it.
        this.conn = 'failed';
        this.connError = 'rejected';
        return;
      }
      if (ev.code === 4429) this.connError = 'too_many_clients';
      this.conn = 'disconnected';
      this.scheduleReconnect();
    };
    ws.onerror = () => {
      /* onclose follows */
    };
  }

  private scheduleReconnect(): void {
    if (this.stopped || this.reconnectTimer) return;
    // Full jitter, 0.5 s .. 15 s.
    const delay = Math.max(BACKOFF_MIN_MS, Math.random() * this.backoff);
    this.backoff = Math.min(BACKOFF_MAX_MS, this.backoff * 2);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.stats.reconnects++;
      this.connect();
    }, delay);
  }

  private checkLiveness(): void {
    if (!this.ws || !this.welcome) return;
    const silent = performance.now() - this.lastMsg;
    if (silent > DEAD_MS) {
      // No frame or heartbeat for 5 s: treat as disconnected and reconnect.
      const ws = this.ws;
      this.ws = null;
      ws.close();
      this.welcome = null;
      this.clearHistory();
      this.cmp.disconnect();
      this.conn = 'disconnected';
      this.scheduleReconnect();
    } else if (silent > STALE_MS) {
      this.conn = 'stale';
    } else if (this.conn !== 'live') {
      this.conn = 'live';
    }
  }

  // ------------------------------------------------------------- messages

  private onText(text: string): void {
    const m = parseServerMsg(text);
    if (!m) return;
    switch (m.type) {
      case 'welcome':
        this.welcome = m;
        this.everConnected = true;
        this.backoff = BACKOFF_MIN_MS;
        this.connError = null;
        this.conn = 'live';
        this.stats.buildMismatch = typeof __SIMTEL_BUILD_ID__ === 'string' && m.build_id !== __SIMTEL_BUILD_ID__ && m.build_id !== 'no-web';
        // A subscription change made during the handshake (or a list over
        // the server limit) is applied now.
        this.sendSubscription();
        this.ping();
        break;
      case 'state':
        if (m.epoch !== this.epoch) this.newEpoch(m.epoch);
        this.positionNs = m.position_ns;
        this.srcState = m;
        this.dirty = true;
        break;
      case 'schema':
        this.applySchema(m);
        break;
      case 'snapshot':
        if (m.epoch !== this.epoch) return;
        for (const s of m.latest) {
          if (!this.rings.has(s.ch)) continue;
          const q = s.validity === 'valid' ? 0 : s.validity === 'stale' ? 2 : V_INVALID;
          this.latest.set(s.ch, { t: s.t_ns, v: s.v ?? NaN, q });
        }
        this.positionNs = m.position_ns;
        this.dirty = true;
        break;
      case 'heartbeat':
        if (m.epoch === this.epoch) this.positionNs = m.position_ns;
        this.dirty = true;
        break;
      case 'pong': {
        const t0 = this.pings.get(m.nonce);
        if (t0 === undefined) break;
        this.pings.delete(m.nonce);
        const t1 = performance.now();
        const rtt = t1 - t0;
        // offset: server_us - local_us at the midpoint
        this.offsets.push({ rtt, offsetUs: m.server_us - ((t0 + t1) / 2) * 1000 });
        if (this.offsets.length > 8) this.offsets.shift();
        break;
      }
      case 'error':
        this.connError = m.code;
        break;
      case 'track_state':
        this.track.applyState(m);
        this.dirty = true;
        break;
      case 'comparison_state':
        this.cmp.applyState(m);
        this.dirty = true;
        break;
      case 'comparison_snapshot':
        if (this.cmp.applySnapshot(m)) this.dirty = true;
        break;
      case 'comparison_correction':
        if (this.cmp.applyCorrection(m)) this.dirty = true;
        break;
      case 'comparison_run':
        if (this.cmp.applyRun(m)) this.dirty = true;
        break;
      default:
        break;
    }
  }

  private applySchema(m: SchemaMsg): void {
    this.schema = m;
    this.byId = new Map(m.channels.map((c) => [c.id, c]));
    // Requested ids the server resolved by canonical role: the widget's
    // configured id finds the channel, which keeps its own id and unit.
    for (const [id, ix] of Object.entries(m.aliases ?? {})) {
      const c = m.channels[ix];
      if (c && !this.byId.has(id)) this.byId.set(id, c);
    }
    // Fresh schema: rebuild buffers atomically for the subscribed set.
    this.rings = new Map(m.subscribed.map((i) => [i, new Ring()]));
    this.latest = new Map();
    this.repr = new Map();
    this.observedHz = new Map();
    this.counts = new Map();
    this.rateSinceNs = NaN;
    this.lastSeq = null;
    if (m.epoch !== this.epoch) this.epoch = m.epoch;
    this.dirty = true;
  }

  private newEpoch(e: number): void {
    this.epoch = e;
    this.clearHistory();
  }

  private clearHistory(): void {
    for (const r of this.rings.values()) r.clear();
    this.latest = new Map();
    this.repr = new Map();
    this.counts = new Map();
    this.rateSinceNs = NaN;
    this.lastSeq = null;
    this.dirty = true;
  }

  private onBinary(buf: ArrayBuffer): void {
    if (isPositionFrame(buf)) {
      try {
        if (this.track.applyFrame(decodePosFrame(buf))) this.dirty = true;
      } catch {
        this.connError = 'bad_frame';
      }
      this.stats.bytesRx += buf.byteLength;
      return;
    }
    if (isComparisonFrame(buf)) {
      try {
        if (this.cmp.applyFrame(decodeCmpFrame(buf))) this.dirty = true;
      } catch {
        this.connError = 'bad_frame';
      }
      this.stats.bytesRx += buf.byteLength;
      this.bytesWindow += buf.byteLength;
      return;
    }
    const n = this.schema?.channels.length ?? 0;
    // Drop frames of another epoch before the strict decode, which checks
    // channel indices against the *current* schema.
    if (buf.byteLength >= 12 && new DataView(buf).getUint32(8, true) !== this.epoch) {
      this.stats.framesObsolete++;
      return;
    }
    let f: Frame;
    try {
      f = decodeFrame(buf, n, this.welcome?.protocol ?? 1);
    } catch {
      this.connError = 'bad_frame';
      return;
    }
    this.stats.bytesRx += buf.byteLength;
    this.bytesWindow += buf.byteLength;
    if (f.epoch !== this.epoch) {
      this.stats.framesObsolete++;
      return;
    }
    if (this.lastSeq !== null && f.seq > this.lastSeq + 1n) {
      // Frames were replaced in our server slot: display data lost.
      this.stats.seqGaps += Number(f.seq - this.lastSeq - 1n);
      for (const r of this.rings.values()) if (r.length) r.gap(r.last());
    }
    this.lastSeq = f.seq;
    this.stats.framesRx++;
    this.framesWindow++;
    this.positionNs = f.positionNs;
    if (Number.isNaN(this.rateSinceNs)) this.rateSinceNs = f.positionNs;
    for (const b of f.blocks) {
      const ring = this.rings.get(b.channel);
      if (!ring) continue;
      if (b.decimated) this.stats.decimatedBlocks++;
      this.repr.set(b.channel, (this.repr.get(b.channel) ?? 0) + b.represented);
      let c = this.counts.get(b.channel);
      if (!c) this.counts.set(b.channel, (c = { valid: 0, invalid: 0, stale: 0, gap: 0 }));
      for (let i = 0; i < b.t.length; i++) {
        const q = b.validity[i]!;
        if (q === V_GAP) {
          c.gap++;
          ring.gap(b.t[i]!);
          continue;
        }
        if (q === V_INVALID) c.invalid++;
        else if (q === 2) c.stale++;
        else c.valid++;
        ring.push(b.t[i]!, b.v[i]!, q);
        this.latest.set(b.channel, { t: b.t[i]!, v: b.v[i]!, q });
      }
    }
    if (f.oldestIngestUs > 0 && this.offsets.length) {
      this.pendingIngest.push(f.oldestIngestUs);
      if (this.pendingIngest.length > 64) this.pendingIngest.shift();
      const off = this.bestOffset();
      if (off !== null) this.pushStat(this.rxLat, performance.now() - (f.flushUs - off) / 1000);
    }
    this.dirty = true;
  }

  private bestOffset(): number | null {
    if (!this.offsets.length) return null;
    return this.offsets.reduce((a, b) => (b.rtt < a.rtt ? b : a)).offsetUs;
  }

  private pushStat(xs: number[], v: number): void {
    xs.push(v);
    if (xs.length > STAT_WINDOW) xs.shift();
  }

  private ping(): void {
    if (this.ws?.readyState !== WebSocket.OPEN || !this.welcome) return;
    const nonce = Math.floor(Math.random() * 0xffffffff);
    this.pings.set(nonce, performance.now());
    if (this.pings.size > 16) this.pings.delete(this.pings.keys().next().value!);
    this.ws.send(JSON.stringify({ type: 'ping', nonce }));
  }

  // ---------------------------------------------------------- render loop

  /** Called once per animation frame by the app; returns true if dirty. */
  onAnimationFrame(now: number): boolean {
    if (this.lastRender) {
      const dt = now - this.lastRender;
      this.pushStat(this.renderIv, dt);
      if (dt > 50) this.stats.longFrames++;
    }
    this.lastRender = now;
    this.renderWindow++;
    // Re-evaluate at least every 250 ms so value ages/stale labels advance
    // even when no frame arrives.
    if (!this.dirty && now - this.lastTickAt < 250) return false;
    this.dirty = false;
    this.lastTickAt = now;
    this.tick++;
    const off = this.bestOffset();
    if (off !== null && this.pendingIngest.length) {
      for (const ing of this.pendingIngest) this.pushStat(this.e2e, now - (ing - off) / 1000);
      this.pendingIngest = [];
    }
    return true;
  }

  /** Reset render-interval measurement (tab became visible again). */
  resetRenderClock(): void {
    this.lastRender = 0;
  }

  private rollStats(): void {
    const s = this.stats;
    s.fpsRx = this.framesWindow;
    s.bytesPerSec = this.bytesWindow;
    s.renderFps = this.renderWindow;
    this.framesWindow = 0;
    this.bytesWindow = 0;
    this.renderWindow = 0;
    s.renderMedianMs = pct(this.renderIv, 0.5);
    s.renderP95Ms = pct(this.renderIv, 0.95);
    s.e2eP50Ms = pct(this.e2e, 0.5);
    s.e2eP95Ms = pct(this.e2e, 0.95);
    s.rxP95Ms = pct(this.rxLat, 0.95);
    s.clockRttMs = this.offsets.length ? Math.min(...this.offsets.map((o) => o.rtt)) : null;
    // Observed source rate per channel: represented samples per source second.
    const span = (this.positionNs - this.rateSinceNs) / 1e9;
    if (span >= 2) {
      for (const [ch, n] of this.repr) this.observedHz.set(ch, n / span);
      this.repr = new Map();
      this.rateSinceNs = this.positionNs;
    }
  }

  /** Measurement hooks for automated benchmarks (no telemetry values). */
  benchmarkSnapshot(): Record<string, unknown> {
    return {
      ...$state.snapshot(this.stats),
      renderIntervals: [...this.renderIv],
      e2e: [...this.e2e],
      rx: [...this.rxLat],
      rings: this.rings.size,
      ringSamples: [...this.rings.values()].reduce((a, r) => a + r.length, 0),
    };
  }
}
