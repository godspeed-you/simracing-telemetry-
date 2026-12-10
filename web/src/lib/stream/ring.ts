// Bounded, timestamped ring buffer per channel (SPEC-002 §6: max 4096
// display points per channel). Stores actual received samples only; gap
// markers (validity 3) break lines and are never drawn as values.

import { V_GAP } from '../protocol/frame';

export const RING_CAPACITY = 4096;
/** Longest history window (SPEC-002 §6). */
export const RING_SPAN_NS = 60_000_000_000;

/**
 * Display envelope: valid samples are grouped into time buckets of
 * RING_SPAN_NS / (capacity / 2) (29.3 ms at 4096); per bucket at most two
 * actual samples are retained — the minimum and the maximum, each with its
 * own original timestamp, in time order. Channels slower than ~34 Hz are
 * never thinned. Invalid samples and gap markers are always kept and close
 * the bucket. `merged` counts dropped samples so the UI can say so.
 */

export class Ring {
  readonly t: Float64Array;
  readonly v: Float64Array;
  readonly q: Uint8Array;
  readonly capacity: number;
  private head = 0; // next write position
  private len = 0;
  /** Samples evicted because the buffer was full (history truncated). */
  evicted = 0;
  /** Valid samples dropped by the min/max display envelope. */
  merged = 0;
  readonly bucketNs: number;
  private bucket = NaN; // bucket number of the open bucket
  private inBucket = 0; // retained samples (0..2) of the open bucket, all at the tail

  constructor(capacity = RING_CAPACITY, bucketNs = RING_SPAN_NS / (capacity / 2)) {
    this.capacity = capacity;
    this.bucketNs = bucketNs;
    this.t = new Float64Array(capacity);
    this.v = new Float64Array(capacity);
    this.q = new Uint8Array(capacity);
  }

  get length(): number {
    return this.len;
  }

  clear(): void {
    this.head = 0;
    this.len = 0;
    this.evicted = 0;
    this.merged = 0;
    this.bucket = NaN;
    this.inBucket = 0;
  }

  push(t: number, v: number, q: number): void {
    // Keep time order: a sample older than the newest one is not appended
    // (frames of one epoch are ordered; this guards against misuse).
    if (this.len > 0 && t < this.tAt(this.len - 1)) return;
    if (q !== 0 || !Number.isFinite(v)) {
      this.bucket = NaN;
      this.inBucket = 0;
      this.append(t, v, q);
      return;
    }
    const b = Math.floor(t / this.bucketNs);
    if (b !== this.bucket) {
      this.bucket = b;
      this.inBucket = 1;
      this.append(t, v, q);
      return;
    }
    if (this.inBucket < 2) {
      this.inBucket++;
      this.append(t, v, q);
      return;
    }
    // Bucket full: [a, c] at the tail; keep the min and max of {a, c, new}.
    const ia = this.index(this.len - 2);
    const ic = this.index(this.len - 1);
    const va = this.v[ia]!;
    const vc = this.v[ic]!;
    const lo = Math.min(va, vc);
    const hi = Math.max(va, vc);
    this.merged++;
    if (v >= lo && v <= hi) return; // inside the envelope: dropped
    // The new sample becomes an extreme; drop whichever retained sample is
    // no longer an extreme, keeping time order (new sample is the latest).
    const dropA = v < lo ? va === lo : va === hi;
    if (dropA) {
      this.t[ia] = this.t[ic]!;
      this.v[ia] = vc;
      this.q[ia] = this.q[ic]!;
    }
    this.t[ic] = t;
    this.v[ic] = v;
    this.q[ic] = q;
  }

  private append(t: number, v: number, q: number): void {
    this.t[this.head] = t;
    this.v[this.head] = v;
    this.q[this.head] = q;
    this.head = (this.head + 1) % this.capacity;
    if (this.len < this.capacity) this.len++;
    else this.evicted++;
  }

  /** Gap marker at `t`: lines must not connect across it. */
  gap(t: number): void {
    if (this.len > 0 && this.q[this.index(this.len - 1)] === V_GAP) return;
    this.push(Math.max(t, this.len > 0 ? this.at(this.len - 1).t : t), NaN, V_GAP);
  }

  /** Physical index of logical position i (0 = oldest). */
  index(i: number): number {
    return (this.head - this.len + i + this.capacity * 2) % this.capacity;
  }

  at(i: number): { t: number; v: number; q: number } {
    const k = this.index(i);
    return { t: this.t[k]!, v: this.v[k]!, q: this.q[k]! };
  }

  tAt(i: number): number {
    return this.t[this.index(i)]!;
  }
  vAt(i: number): number {
    return this.v[this.index(i)]!;
  }
  qAt(i: number): number {
    return this.q[this.index(i)]!;
  }

  /** Oldest retained timestamp (NaN when empty). */
  first(): number {
    return this.len ? this.tAt(0) : NaN;
  }
  last(): number {
    return this.len ? this.tAt(this.len - 1) : NaN;
  }

  /** First logical index with t >= x (binary search). */
  lowerBound(x: number): number {
    let lo = 0;
    let hi = this.len;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (this.tAt(mid) < x) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  /** Bounded copy (for local freeze snapshots). */
  clone(): Ring {
    const r = new Ring(this.capacity);
    r.t.set(this.t);
    r.v.set(this.v);
    r.q.set(this.q);
    r.head = this.head;
    r.len = this.len;
    r.evicted = this.evicted;
    r.merged = this.merged;
    return r;
  }
}
