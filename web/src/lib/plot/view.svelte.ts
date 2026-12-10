// Client-local plot view state shared by all plots of this tab: transient or
// pinned cursor, local freeze (bounded ring snapshots) and zoom/pan within
// the retained window. Nothing here affects the shared replay or other
// viewers (F211).

import type { Ring } from '../stream/ring';
import type { Latest, Telemetry } from '../stream/telemetry.svelte';

export const MIN_SPAN_NS = 500_000_000;
export const MAX_SPAN_NS = 60_000_000_000;

export interface Cursor {
  t: number;
  pinned: boolean;
}

export class ViewState {
  frozen = $state(false);
  /** Source position at freeze time. */
  frozenAt = $state(0);
  /** Visible span override (ns); null = each plot's configured window. */
  spanNs = $state<number | null>(null);
  /** Right edge while frozen (pan); null = frozenAt. */
  panEndNs = $state<number | null>(null);
  cursor = $state<Cursor | null>(null);
  private snapshot: Map<number, Ring> | null = null;
  private frozenLatest: Map<number, Latest> | null = null;

  freeze(tel: Telemetry): void {
    if (this.frozen) return;
    const snap = new Map<number, Ring>();
    for (const [ch, r] of tel.rings) snap.set(ch, r.clone());
    this.snapshot = snap;
    // Numbers must freeze with the plots: a live value labelled "frozen"
    // would present a new measurement as held.
    this.frozenLatest = new Map(tel.latest);
    this.frozenAt = tel.positionNs;
    this.panEndNs = null;
    this.frozen = true;
  }

  unfreeze(): void {
    this.snapshot = null;
    this.frozenLatest = null;
    this.frozen = false;
    this.panEndNs = null;
  }

  /** Reset restores the live view: unfreeze, clear zoom and cursor. */
  reset(): void {
    this.unfreeze();
    this.spanNs = null;
    this.cursor = null;
  }

  /** Latest sample of a channel: the freeze-time value while frozen. */
  latest(tel: Telemetry, ch: number): Latest | undefined {
    return this.frozenLatest ? this.frozenLatest.get(ch) : tel.latest.get(ch);
  }

  ring(tel: Telemetry, ch: number): Ring | undefined {
    return this.snapshot ? this.snapshot.get(ch) : tel.rings.get(ch);
  }

  endNs(tel: Telemetry): number {
    return this.frozen ? (this.panEndNs ?? this.frozenAt) : tel.positionNs;
  }

  span(windowNs: number): number {
    return Math.min(this.spanNs ?? windowNs, windowNs, MAX_SPAN_NS);
  }

  zoom(factor: number, windowNs: number): void {
    const cur = this.span(windowNs);
    const next = Math.max(MIN_SPAN_NS, Math.min(windowNs, cur * factor));
    this.spanNs = next >= windowNs ? null : next;
  }

  /** Pan the frozen view by a fraction of the visible span, within retained data. */
  pan(fraction: number, windowNs: number): void {
    if (!this.frozen) return;
    const span = this.span(windowNs);
    const end = (this.panEndNs ?? this.frozenAt) + fraction * span;
    const oldest = this.frozenAt - windowNs + span;
    this.panEndNs = Math.min(this.frozenAt, Math.max(oldest, end));
  }

  setCursor(t: number | null, pinned = false): void {
    if (t === null || !Number.isFinite(t)) {
      if (!this.cursor?.pinned || pinned) this.cursor = null;
      return;
    }
    if (this.cursor?.pinned && !pinned) return;
    this.cursor = { t, pinned };
  }

  /** Transient cursor clear (pointerleave/cancel/touchend/Escape/visibility). */
  clearTransient(): void {
    if (this.cursor && !this.cursor.pinned) this.cursor = null;
  }

  clearCursor(): void {
    this.cursor = null;
  }
}
