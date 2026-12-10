// Application context shared by the shell and widgets (one per tab).

import { getContext, setContext } from 'svelte';
import { api, ApiError, streamUrl, type AuthInfo, type Capabilities, type CommandOp } from './api';
import { Telemetry } from './stream/telemetry.svelte';
import { Profiles } from './layout/profiles.svelte';
import { Editor } from './layout/editor.svelte';
import { ViewState } from './plot/view.svelte';
import { breakpointFor, variantFor, newId, type Breakpoint, type Profile } from './layout/schema';
import { layoutChannels, minHeight } from './widgets/registry';
import type { StateInputs } from './stream/quality';

const PREFS_KEY = 'simtel.prefs.v1';

export interface Prefs {
  rateHz: 30 | 60;
  safePalette: boolean;
  controlsOpen: boolean;
}

function loadPrefs(): Prefs {
  const d: Prefs = { rateHz: 60, safePalette: false, controlsOpen: false };
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw || raw.length > 4096) return d;
    const o = JSON.parse(raw) as Partial<Prefs>;
    return {
      rateHz: o.rateHz === 30 ? 30 : 60,
      safePalette: o.safePalette === true,
      controlsOpen: o.controlsOpen === true,
    };
  } catch {
    return d;
  }
}

export class AppCtx {
  tel = new Telemetry(streamUrl());
  profiles = new Profiles();
  view = new ViewState();
  auth = $state<AuthInfo | null>(null);
  caps = $state<Capabilities | null>(null);
  authError = $state<string | null>(null);
  bp = $state<Breakpoint>('wide');
  editor = $state<Editor | null>(null);
  prefs = $state<Prefs>(loadPrefs());
  pendingCmd = $state<{ op: CommandOp; id: string } | null>(null);
  cmdError = $state<string | null>(null);
  /** Bumped to make catalog widgets refetch. */
  catalogNonce = $state(0);
  drawer = $state<'none' | 'sessions' | 'settings' | 'pair'>('none');

  /** Profile currently displayed (editor draft while editing). */
  get shown(): Profile {
    return this.editor?.draft ?? this.profiles.active;
  }

  get layout() {
    if (this.editor) return { variant: this.editor.variant, derived: this.editor.derived };
    return variantFor(this.profiles.active, this.bp, minHeight);
  }

  get needsPairing(): boolean {
    return !!this.auth && this.auth.pairing_required && !this.auth.authenticated;
  }

  get isOperator(): boolean {
    return this.auth?.role === 'operator';
  }

  get canControl(): boolean {
    return !!this.auth?.control_enabled && this.isOperator && this.tel.conn === 'live' && this.pendingCmd === null;
  }

  get controlReason(): string {
    if (!this.auth?.control_enabled) return 'Browser control is disabled on this server (start with --browser-control).';
    if (!this.isOperator) return 'View only: pair with the operator code to control playback.';
    if (this.tel.conn !== 'live') return 'Controls are unavailable while disconnected.';
    return '';
  }

  stateInputs(): StateInputs {
    return {
      conn: this.tel.conn,
      lifecycle: this.tel.srcState?.lifecycle ?? null,
      hasSchema: !!this.tel.schema,
      frozen: this.view.frozen,
      positionNs: this.view.frozen ? this.view.frozenAt : this.tel.positionNs,
    };
  }

  async init(): Promise<void> {
    this.onResize();
    await this.refreshAuth();
    if (!this.needsPairing) this.startStream();
  }

  startStream(): void {
    this.tel.stop();
    this.tel.start(this.channels(), this.prefs.rateHz);
  }

  async refreshAuth(): Promise<void> {
    try {
      this.auth = await api.authSession();
      this.authError = null;
      if (!this.needsPairing) this.caps = await api.capabilities().catch(() => null);
    } catch (e) {
      this.authError = e instanceof ApiError ? e.code : 'unreachable';
    }
  }

  channels(): string[] {
    return layoutChannels(this.layout.variant.widgets);
  }

  /** Re-derive the subscription after layout/profile/breakpoint changes. */
  syncSubscription(): void {
    this.tel.subscribe(this.channels(), this.prefs.rateHz);
  }

  onResize(): void {
    this.bp = breakpointFor(window.innerWidth, window.innerHeight);
  }

  savePrefs(): void {
    try {
      localStorage.setItem(PREFS_KEY, JSON.stringify(this.prefs));
    } catch {
      /* non-critical */
    }
  }

  selectProfile(id: string): void {
    if (this.editor) return;
    this.profiles.setActive(id);
    this.view.reset();
  }

  startEditing(): void {
    const p = this.profiles.active;
    const base: Profile = p.builtin
      ? { ...structuredClone($state.snapshot(p) as Profile), id: newId('p'), name: this.profiles.uniqueName(`${p.name} custom`), builtin: false, origin: p.id }
      : (structuredClone($state.snapshot(p)) as Profile);
    this.editor = new Editor(base, this.bp);
  }

  /** Save the editor draft atomically; returns an error message or null. */
  saveEditor(): string | null {
    const ed = this.editor;
    if (!ed) return null;
    try {
      const saved = this.profiles.save(ed.draft);
      this.profiles.setActive(saved.id);
      this.editor = null;
      return null;
    } catch (e) {
      return (e as Error).message;
    }
  }

  cancelEditor(): void {
    this.editor = null;
  }

  async command(op: CommandOp, extra: { position_ns?: number; speed?: number; session_id?: string } = {}): Promise<void> {
    if (this.pendingCmd) return;
    const st = this.tel.srcState;
    const fields = {
      session_id: extra.session_id ?? st?.session_id ?? undefined,
      epoch: ['pause', 'resume', 'seek', 'restart'].includes(op) ? st?.epoch : undefined,
      position_ns: extra.position_ns,
      speed: extra.speed,
    };
    this.pendingCmd = { op, id: op };
    this.cmdError = null;
    try {
      const r = await api.command(op, fields);
      if (r.result === 'rejected') this.cmdError = `${op} rejected: ${r.reason ?? 'unknown'}`;
    } catch (e) {
      this.cmdError = e instanceof ApiError ? `${op} failed: ${e.code}` : `${op} failed`;
      if (e instanceof ApiError && (e.status === 401 || e.code === 'session_expired')) await this.refreshAuth();
    } finally {
      this.pendingCmd = null;
    }
  }
}

const KEY = Symbol('simtel-app');

export function provideApp(a: AppCtx): void {
  setContext(KEY, a);
}

export function useApp(): AppCtx {
  return getContext<AppCtx>(KEY);
}
