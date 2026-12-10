// Browser-local profile persistence (DASHBOARD-002 "Persistence contract").
// One localStorage key holds all user profiles so a save is atomic: the new
// document is validated and size-checked first, then written in a single
// setItem; on failure the previous saved state is untouched. A corrupted
// document never blanks the app: built-in presets always remain, and the raw
// unreadable text is kept under a recovery key for export/reset.

import { presets, DEFAULT_PROFILE } from './presets';
import { defOf, validateConfig } from '../widgets/registry';
import {
  LAYOUT_SCHEMA,
  LayoutError,
  MAX_NAME,
  MAX_PROFILES,
  MAX_PROFILE_BYTES,
  MAX_TOTAL_BYTES,
  newId,
  serializedSize,
  validateProfile,
  type Profile,
} from './schema';

export const STORE_KEY = 'simtel.profiles.v1';
export const ACTIVE_KEY = 'simtel.active.v1';
export const RECOVERY_KEY = 'simtel.recovery.v1';
export const EXPORT_FORMAT = 'simtel-layout';

export interface KV {
  getItem(k: string): string | null;
  setItem(k: string, v: string): void;
  removeItem(k: string): void;
}

function memoryKV(): KV {
  const m = new Map<string, string>();
  return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => void m.set(k, v), removeItem: (k) => void m.delete(k) };
}

/** Browser localStorage if usable; otherwise an in-memory store (not persistent). */
function defaultKV(): { kv: KV; persistent: boolean } {
  try {
    const ls = globalThis.localStorage;
    const probe = '__simtel_probe__';
    ls.setItem(probe, '1');
    ls.removeItem(probe);
    return { kv: ls, persistent: true };
  } catch {
    return { kv: memoryKV(), persistent: false };
  }
}

/**
 * Full validation of a stored or imported profile: the layout schema plus
 * each known widget's typed config (registry `validateConfig`), so a shared
 * layout cannot carry out-of-range values (e.g. an RPM bar with 1e8
 * segments) into the renderer. Unknown widget types keep their config
 * untouched and render as an unsupported tile. Configs are normalized.
 */
export function validateStoredProfile(v: unknown): Profile {
  const p = validateProfile(v);
  for (const variant of Object.values(p.variants)) {
    if (!variant) continue;
    for (const w of variant.widgets) {
      const def = defOf(w);
      if (!def) continue;
      const { config, issues } = validateConfig(def, w.config);
      if (issues.length) {
        const i = issues[0]!;
        throw new LayoutError('invalid_config', `widget ${w.id} (${w.type}): ${i.key}: ${i.message}`);
      }
      w.config = config;
    }
  }
  return p;
}

export interface LoadIssue {
  code: string;
  message: string;
}

export class Profiles {
  builtins: Profile[] = presets();
  user = $state<Profile[]>([]);
  activeId = $state<string>(DEFAULT_PROFILE);
  issues = $state<LoadIssue[]>([]);
  /** False when browser storage is unavailable: layouts last only for this tab. */
  readonly persistent: boolean;
  private readonly kv: KV;

  constructor(kv?: KV) {
    if (kv) {
      this.kv = kv;
      this.persistent = true;
    } else {
      const d = defaultKV();
      this.kv = d.kv;
      this.persistent = d.persistent;
    }
    this.load();
  }

  get all(): Profile[] {
    return [...this.builtins, ...this.user];
  }

  get active(): Profile {
    return this.all.find((p) => p.id === this.activeId) ?? this.builtins[0]!;
  }

  byId(id: string): Profile | undefined {
    return this.all.find((p) => p.id === id);
  }

  private load(): void {
    const issues: LoadIssue[] = [];
    const raw = this.kv.getItem(STORE_KEY);
    const user: Profile[] = [];
    if (raw !== null) {
      try {
        if (raw.length > MAX_TOTAL_BYTES) throw new LayoutError('too_large', 'saved profiles exceed 2 MiB');
        const doc = JSON.parse(raw) as unknown;
        if (typeof doc !== 'object' || doc === null || !Array.isArray((doc as { profiles?: unknown }).profiles)) {
          throw new LayoutError('invalid_document', 'saved profile document is malformed');
        }
        const d = doc as { schema?: unknown; profiles: unknown[] };
        if (d.schema !== LAYOUT_SCHEMA) throw new LayoutError('unsupported_schema', `saved profile document schema ${String(d.schema)} is not supported`);
        const ids = new Set(this.builtins.map((b) => b.id));
        for (const p of d.profiles.slice(0, MAX_PROFILES)) {
          try {
            const v = validateStoredProfile(p);
            if (ids.has(v.id)) throw new LayoutError('duplicate_id', `duplicate profile id ${v.id}`);
            ids.add(v.id);
            user.push({ ...v, builtin: false });
          } catch (e) {
            issues.push({ code: (e as LayoutError).code ?? 'invalid_profile', message: `A saved profile was skipped: ${(e as Error).message}` });
          }
        }
      } catch (e) {
        issues.push({ code: (e as LayoutError).code ?? 'corrupt', message: `Saved profiles could not be read (${(e as Error).message}). Built-in presets are used; the unreadable data is kept for recovery.` });
        this.keepRecovery(raw);
      }
      // Skipped profiles would be dropped by the next save: keep the raw
      // document for recovery (appended to an older recovery copy, if any).
      if (issues.length) this.keepRecovery(raw);
    }
    this.user = user;
    this.issues = issues;
    const act = this.kv.getItem(ACTIVE_KEY);
    this.activeId = act && this.byId(act) ? act : DEFAULT_PROFILE;
  }

  private keepRecovery(raw: string): void {
    try {
      const old = this.kv.getItem(RECOVERY_KEY);
      let text = raw;
      if (old && old !== raw && !old.includes(raw)) {
        // Keep both, newest last; bounded by dropping the oldest text.
        text = `${old}\n\n----- newer unreadable layout data -----\n${raw}`;
        if (text.length > MAX_TOTAL_BYTES) text = text.slice(text.length - MAX_TOTAL_BYTES);
      } else if (old) {
        return;
      }
      this.kv.setItem(RECOVERY_KEY, text.slice(0, MAX_TOTAL_BYTES));
    } catch {
      /* recovery copy is best-effort */
    }
  }

  recoveryText(): string | null {
    return this.kv.getItem(RECOVERY_KEY);
  }

  discardRecovery(): void {
    this.kv.removeItem(RECOVERY_KEY);
    this.issues = [];
  }

  /** Atomically persist `next` as the user profile list. Throws LayoutError. */
  private commit(next: Profile[]): void {
    if (next.length > MAX_PROFILES) throw new LayoutError('too_many_profiles', `at most ${MAX_PROFILES} profiles`);
    const ids = new Set<string>(this.builtins.map((b) => b.id));
    const clean = next.map((p) => {
      const v = validateStoredProfile({ ...p, builtin: false });
      if (ids.has(v.id)) throw new LayoutError('duplicate_id', 'duplicate profile id');
      ids.add(v.id);
      return v;
    });
    const doc = { schema: LAYOUT_SCHEMA, profiles: clean };
    const text = JSON.stringify(doc);
    if (serializedSize(doc) > MAX_TOTAL_BYTES) throw new LayoutError('quota', 'saved profiles would exceed 2 MiB');
    try {
      this.kv.setItem(STORE_KEY, text);
    } catch {
      throw new LayoutError('quota', 'the browser refused to store the profiles (storage full or disabled); the previous saved layout is unchanged');
    }
    this.user = clean;
  }

  setActive(id: string): void {
    if (!this.byId(id)) return;
    this.activeId = id;
    try {
      this.kv.setItem(ACTIVE_KEY, id);
    } catch {
      /* non-critical */
    }
  }

  uniqueName(base: string): string {
    const names = new Set(this.all.map((p) => p.name));
    const stem = base.slice(0, MAX_NAME - 4);
    if (!names.has(stem)) return stem;
    for (let i = 2; i < 100; i++) {
      const n = `${stem} ${i}`;
      if (!names.has(n)) return n;
    }
    return `${stem.slice(0, MAX_NAME - 10)} ${Date.now() % 100000}`;
  }

  /** Save (insert or replace) a user profile. */
  save(p: Profile): Profile {
    if (p.builtin || this.builtins.some((b) => b.id === p.id)) throw new LayoutError('builtin', 'built-in presets cannot be modified; duplicate first');
    const v: Profile = { ...structuredClone($state.snapshot(p) as Profile), builtin: false, updated: Date.now() };
    const i = this.user.findIndex((u) => u.id === v.id);
    const next = i >= 0 ? this.user.map((u, k) => (k === i ? v : u)) : [...this.user, v];
    this.commit(next);
    return v;
  }

  duplicate(id: string, name?: string): Profile {
    const src = this.byId(id);
    if (!src) throw new LayoutError('not_found', 'profile not found');
    const copy: Profile = {
      ...structuredClone($state.snapshot(src) as Profile),
      id: newId('p'),
      name: this.uniqueName(name ?? `${src.name} copy`),
      origin: src.builtin ? src.id : src.origin,
      builtin: false,
    };
    return this.save(copy);
  }

  rename(id: string, name: string): void {
    const p = this.user.find((u) => u.id === id);
    if (!p) throw new LayoutError('builtin', 'only user profiles can be renamed');
    this.save({ ...p, name: name.trim() });
  }

  remove(id: string): void {
    if (!this.user.some((u) => u.id === id)) throw new LayoutError('builtin', 'only user profiles can be deleted');
    this.commit(this.user.filter((u) => u.id !== id));
    if (this.activeId === id) this.setActive(DEFAULT_PROFILE);
  }

  /** Export one profile as a portable JSON document (no credentials, no telemetry). */
  exportText(id: string): string {
    const p = this.byId(id);
    if (!p) throw new LayoutError('not_found', 'profile not found');
    const { builtin: _b, ...rest } = $state.snapshot(p) as Profile;
    void _b;
    return JSON.stringify({ format: EXPORT_FORMAT, schema: LAYOUT_SCHEMA, profile: rest }, null, 2);
  }

  /**
   * Import a profile document as a NEW user profile. Size is checked before
   * parsing; never overwrites an existing profile.
   */
  importText(text: string): Profile {
    if (text.length > MAX_PROFILE_BYTES + 1024) throw new LayoutError('too_large', 'import exceeds 64 KiB');
    let doc: unknown;
    try {
      doc = JSON.parse(text);
    } catch {
      throw new LayoutError('invalid_json', 'not a JSON document');
    }
    if (typeof doc !== 'object' || doc === null) throw new LayoutError('invalid_document', 'not a layout document');
    const d = doc as { format?: unknown; schema?: unknown; profile?: unknown };
    if (d.format !== EXPORT_FORMAT) throw new LayoutError('invalid_document', 'not a simtel layout export');
    if (d.schema !== LAYOUT_SCHEMA) throw new LayoutError('unsupported_schema', `layout schema ${String(d.schema)} is not supported`);
    const v = validateStoredProfile(d.profile);
    return this.save({ ...v, id: newId('p'), name: this.uniqueName(v.name), builtin: false });
  }
}
