// Client side of the shared comparison (docs/PROTOCOL-003.md, ADR-0007 §3).
//
// Ordering rules: everything carries epoch + generation; anything that does
// not match the latest `comparison_state` is discarded. A snapshot replaces
// a slot's history; frames append; a correction replaces the history inside
// its time range only if its revision is newer than the slot's. A run start
// clears the slots. Histories are bounded.

import { pointFromJson, type CmpFrame, type CmpPoint } from '../protocol/cmpframe';
import type { ComparisonCorrectionMsg, ComparisonRunMsg, ComparisonSnapshotMsg, ComparisonStateMsg } from '../protocol/messages';

export const MAX_POINTS = 40_000;
const MAX_REVISED = 64;

export interface SlotData {
  points: CmpPoint[];
  revision: number;
  /** Recently corrected time ranges (for "revised" marks). */
  revised: { from: number; to: number; revision: number }[];
  /** A gap after this time (lost display frames). */
  gaps: number[];
}

function emptySlot(): SlotData {
  return { points: [], revision: 0, revised: [], gaps: [] };
}

export class Comparison {
  state = $state<ComparisonStateMsg | null>(null);
  lastRun = $state<ComparisonRunMsg | null>(null);
  /** Last finished run's end message (lap result), kept until the next end. */
  lastEnd = $state<ComparisonRunMsg | null>(null);
  slots: SlotData[] = [emptySlot(), emptySlot(), emptySlot(), emptySlot()];
  /** Shared (browser-local) cursor on reference distance, linked across
   *  every reference trace; never sent to the server. */
  cursorU = $state<number | null>(null);
  stats = { frames: 0, obsolete: 0, staleCorrections: 0, corrections: 0, seqGaps: 0 };
  private lastSeq: bigint | null = null;

  get epoch(): number {
    return this.state?.epoch ?? -1;
  }

  get generation(): number {
    return this.state?.generation ?? -1;
  }

  /** Whether a message of (epoch, generation) belongs to the current state. */
  current(epoch: number, generation: number): boolean {
    return this.state !== null && epoch === this.state.epoch && generation === this.state.generation;
  }

  clear(): void {
    this.slots = [emptySlot(), emptySlot(), emptySlot(), emptySlot()];
    this.lastSeq = null;
  }

  /** Connection lost: keep nothing that could look live. */
  disconnect(): void {
    this.clear();
    this.state = null;
    this.lastRun = null;
  }

  applyState(m: ComparisonStateMsg): void {
    const changed = !this.state || this.state.epoch !== m.epoch || this.state.generation !== m.generation;
    this.state = m;
    if (changed) {
      this.clear();
      this.lastRun = null;
    }
  }

  applySnapshot(m: ComparisonSnapshotMsg): boolean {
    if (!this.current(m.epoch, m.generation)) {
      this.stats.obsolete++;
      return false;
    }
    const pts = m.points.map(pointFromJson).filter((p): p is CmpPoint => p !== null);
    pts.sort((a, b) => a.t - b.t);
    this.slots[m.slot] = { points: pts.slice(-MAX_POINTS), revision: m.revision, revised: [], gaps: [] };
    return true;
  }

  applyCorrection(m: ComparisonCorrectionMsg): boolean {
    if (!this.current(m.epoch, m.generation)) {
      this.stats.obsolete++;
      return false;
    }
    const s = this.slots[m.slot]!;
    if (m.revision <= s.revision) {
      this.stats.staleCorrections++;
      return false;
    }
    s.revision = m.revision;
    const pts = m.points.map(pointFromJson).filter((p): p is CmpPoint => p !== null);
    const from = m.t_from_ns;
    const to = m.t_to_ns;
    const before = s.points.filter((p) => p.t < from);
    const after = s.points.filter((p) => p.t > to);
    s.points = [...before, ...pts.filter((p) => p.t >= from && p.t <= to), ...after].slice(-MAX_POINTS);
    s.revised.push({ from, to, revision: m.revision });
    if (s.revised.length > MAX_REVISED) s.revised.shift();
    s.gaps = s.gaps.filter((g) => g < from || g > to);
    this.stats.corrections++;
    return true;
  }

  applyRun(m: ComparisonRunMsg): boolean {
    if (!this.current(m.epoch, m.generation)) return false;
    this.lastRun = m;
    if (m.event === 'start') {
      this.clear();
    } else {
      this.lastEnd = m;
    }
    return true;
  }

  applyFrame(f: CmpFrame): boolean {
    if (!this.current(f.epoch, f.generation)) {
      this.stats.obsolete++;
      return false;
    }
    if (this.lastSeq !== null && f.seq > this.lastSeq + 1n) {
      this.stats.seqGaps += Number(f.seq - this.lastSeq - 1n);
      for (const s of this.slots) {
        const l = s.points[s.points.length - 1];
        if (l) s.gaps.push(l.t);
        if (s.gaps.length > MAX_REVISED) s.gaps.shift();
      }
    }
    this.lastSeq = f.seq;
    this.stats.frames++;
    for (const b of f.blocks) {
      const s = this.slots[b.slot];
      if (!s) continue;
      for (const p of b.points) {
        const l = s.points[s.points.length - 1];
        if (l && l.t === p.t) s.points[s.points.length - 1] = p;
        else if (!l || p.t > l.t) s.points.push(p);
      }
      if (s.points.length > MAX_POINTS) s.points.splice(0, s.points.length - MAX_POINTS);
    }
    return true;
  }

  /** Newest point of a slot. */
  latest(slot: number): CmpPoint | undefined {
    const p = this.slots[slot]?.points;
    return p && p.length ? p[p.length - 1] : undefined;
  }
}
