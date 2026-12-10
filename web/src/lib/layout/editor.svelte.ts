// Layout editor draft (DASHBOARD-002 "Editor workflow"). Edits apply to a
// draft copy with bounded undo/redo (20). Nothing here sends replay
// commands; saving goes through Profiles.save (atomic) or is cancelled.

import {
  COLUMNS,
  MAX_ROWS,
  MAX_WIDGETS,
  findFree,
  newId,
  straddles,
  tryPlace,
  withSidebar,
  type Breakpoint,
  type Config,
  type Profile,
  type Variant,
  type WidgetInstance,
} from './schema';
import { REGISTRY, defOf, minHeight, validateConfig } from '../widgets/registry';
import { variantFor } from './schema';

export const UNDO_LIMIT = 20;

function clone<T>(v: T): T {
  return structuredClone($state.snapshot(v) as T);
}

export class Editor {
  draft = $state<Profile>(null as unknown as Profile);
  bp = $state<Breakpoint>('wide');
  selected = $state<string | null>(null);
  message = $state<string | null>(null);
  dirty = $state(false);
  private undoStack = $state<Profile[]>([]);
  private redoStack = $state<Profile[]>([]);
  readonly initial: Profile;

  constructor(p: Profile, bp: Breakpoint) {
    this.initial = clone(p);
    this.draft = clone(p);
    this.bp = bp;
  }

  get canUndo(): boolean {
    return this.undoStack.length > 0;
  }
  get canRedo(): boolean {
    return this.redoStack.length > 0;
  }
  get undoDepth(): number {
    return this.undoStack.length;
  }

  /** Variant being edited; a derived variant is materialized on first edit. */
  get variant(): Variant {
    return variantFor(this.draft, this.bp, minHeight).variant;
  }

  get derived(): boolean {
    return !this.draft.variants[this.bp];
  }

  private apply(next: Variant, msg: string | null = null): boolean {
    this.undoStack.push(clone(this.draft));
    if (this.undoStack.length > UNDO_LIMIT) this.undoStack.shift();
    this.redoStack = [];
    this.draft.variants[this.bp] = next;
    this.dirty = true;
    this.message = msg;
    return true;
  }

  private reject(msg: string): false {
    this.message = msg;
    return false;
  }

  undo(): void {
    const prev = this.undoStack.pop();
    if (!prev) return;
    this.redoStack.push(clone(this.draft));
    this.draft = prev;
    this.dirty = true;
    this.fixSelection();
  }

  redo(): void {
    const next = this.redoStack.pop();
    if (!next) return;
    this.undoStack.push(clone(this.draft));
    this.draft = next;
    this.dirty = true;
    this.fixSelection();
  }

  private fixSelection(): void {
    if (this.selected && !this.variant.widgets.some((w) => w.id === this.selected)) this.selected = null;
  }

  /** Add a widget into the first valid free area (or a new row when scrollable). */
  add(type: string): string | null {
    const def = REGISTRY.get(type);
    if (!def) {
      this.reject('unknown widget type');
      return null;
    }
    const v = clone(this.variant);
    if (v.widgets.length >= MAX_WIDGETS) {
      this.reject(`a layout holds at most ${MAX_WIDGETS} widgets`);
      return null;
    }
    const tries: { w: number; h: number }[] = [def.size, { w: def.min.w, h: Math.max(def.min.h, Math.min(def.size.h, def.min.h + 1)) }, def.min];
    let pos: { x: number; y: number } | null = null;
    let size = def.size;
    for (const s of tries) {
      pos = findFree(v.widgets, Math.min(s.w, COLUMNS), s.h, v.rows, v.sidebar);
      if (pos) {
        size = s;
        break;
      }
    }
    if (!pos && v.mode === 'scroll') {
      const y = v.widgets.reduce((m, w) => Math.max(m, w.y + w.h), 0);
      if (y + def.size.h <= MAX_ROWS) {
        // New rows go to the main region, never across the sidebar edge.
        const x = v.sidebar ?? 0;
        pos = { x, y };
        size = { w: Math.max(def.min.w, Math.min(def.size.w, COLUMNS - x)), h: def.size.h };
        if (x + size.w > COLUMNS) pos = null;
        v.rows = Math.max(v.rows, y + def.size.h);
      }
    }
    if (!pos) {
      this.reject('no free space: remove or shrink a widget first (this layout fits the screen and does not scroll)');
      return null;
    }
    const inst: WidgetInstance = { id: newId('w'), type, version: def.version, x: pos.x, y: pos.y, w: size.w, h: size.h, config: clone(def.defaults) };
    v.widgets.push(inst);
    this.apply(v, `${def.title} added`);
    this.selected = inst.id;
    return inst.id;
  }

  remove(id: string): void {
    const v = clone(this.variant);
    const i = v.widgets.findIndex((w) => w.id === id);
    if (i < 0) return;
    v.widgets.splice(i, 1);
    this.apply(v, 'widget removed (undo available)');
    if (this.selected === id) this.selected = null;
  }

  private minOf(w: WidgetInstance): { w: number; h: number } {
    return defOf(w)?.min ?? { w: 1, h: 1 };
  }

  place(id: string, rect: { x: number; y: number; w: number; h: number }): boolean {
    const cur = this.variant.widgets.find((w) => w.id === id);
    if (!cur) return false;
    if (cur.x === rect.x && cur.y === rect.y && cur.w === rect.w && cur.h === rect.h) return true;
    const def = defOf(cur);
    if (def && (rect.w > def.max.w || rect.h > def.max.h)) return this.reject('widget maximum size reached');
    const next = tryPlace(clone(this.variant), id, rect, this.minOf(cur));
    if (!next) return this.reject('cannot place there: outside the grid, below minimum size, or overlapping another widget');
    return this.apply(next);
  }

  move(id: string, dx: number, dy: number): boolean {
    const w = this.variant.widgets.find((x) => x.id === id);
    if (!w) return false;
    let x = w.x + dx;
    // Keyboard moves jump across the sidebar edge instead of stopping on it.
    const sb = this.variant.sidebar;
    if (sb && straddles({ x, y: w.y, w: w.w, h: w.h }, sb)) x = dx > 0 ? sb : sb - w.w;
    return this.place(id, { x, y: w.y + dy, w: w.w, h: w.h });
  }

  resize(id: string, dw: number, dh: number): boolean {
    const w = this.variant.widgets.find((x) => x.id === id);
    if (!w) return false;
    return this.place(id, { x: w.x, y: w.y, w: w.w + dw, h: w.h + dh });
  }

  /** Validate and apply a widget config (typed). Returns issues, empty on success. */
  configure(id: string, raw: Config): { key: string; message: string }[] {
    const v = clone(this.variant);
    const w = v.widgets.find((x) => x.id === id);
    if (!w) return [{ key: '', message: 'widget not found' }];
    const def = defOf(w);
    if (!def) return [{ key: '', message: 'unsupported widget cannot be configured' }];
    const { config, issues } = validateConfig(def, raw);
    if (issues.length) return issues;
    w.config = config;
    this.apply(v, 'settings applied');
    return [];
  }

  setRows(rows: number): boolean {
    const v = clone(this.variant);
    const need = v.widgets.reduce((m, w) => Math.max(m, w.y + w.h), 1);
    if (!Number.isInteger(rows) || rows < need || rows > MAX_ROWS) return this.reject(`rows must be between ${need} and ${MAX_ROWS}`);
    v.rows = rows;
    return this.apply(v);
  }

  /** Set the sidebar width in columns (0 = no sidebar). */
  setSidebar(cols: number): boolean {
    const next = withSidebar(clone(this.variant), cols);
    if (typeof next === 'string') return this.reject(next);
    return this.apply(next, cols ? `sidebar: ${cols} columns` : 'sidebar removed');
  }

  setMode(mode: 'fit' | 'scroll'): void {
    const v = clone(this.variant);
    v.mode = mode;
    this.apply(v);
  }

  /** Reset the draft to the profile as it was when editing started. */
  reset(to?: Profile): void {
    this.undoStack.push(clone(this.draft));
    if (this.undoStack.length > UNDO_LIMIT) this.undoStack.shift();
    this.redoStack = [];
    this.draft = clone(to ?? this.initial);
    this.dirty = true;
    this.selected = null;
  }
}
