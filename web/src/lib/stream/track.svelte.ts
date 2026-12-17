// Track map state of the stream (protocol v2 extension track-1, ADR-0010).
// Everything is keyed to the latest track_state: frames of another epoch or
// geometry are discarded; a reset frame, a discontinuity, a stale or a
// missing sample breaks the trail and interpolation. Trails are bounded by
// time and point count per vehicle.

import { api2 } from '../api';
import type { PositionFrame, VehiclePos } from '../track/posframe';

export interface GeometryDesc {
  id: string;
  version: number;
  identity: { simulator: string | null; track: string; layout: string; display_name: string; aliases: string[] };
  coordinate_system: { id: string; unit: string; axes: string; heading: string };
  provenance: { kind: 'verified' | 'imported' | 'learned' | 'partial' | 'synthetic'; source: string; notes: string };
  completeness: 'complete' | 'partial';
  bounds: { min: [number, number]; max: [number, number] };
  sections: { id: string; kind: string; closed: boolean; points: number }[];
  markers: number;
  bytes: number;
}

export interface TrackStateMsg {
  type: 'track_state';
  epoch: number;
  session_id: string | null;
  status: 'available' | 'unavailable' | 'inactive';
  reason: string | null;
  geometry: GeometryDesc | null;
  source: { kind: string; coordinate_system: string; quality: string; heading: boolean; opponents: number; own_vehicle: number } | null;
  rate_hz: number;
  stale_after_ms: number;
}

export interface GeometryJson {
  format: string;
  version: number;
  identity: GeometryDesc['identity'];
  coordinate_system: GeometryDesc['coordinate_system'];
  sections: { id: string; kind: 'racing' | 'pit' | 'other'; closed: boolean; points: [number, number][] }[];
  markers: { kind: string; label: string; a: [number, number]; b: [number, number] }[];
  completeness: GeometryDesc['completeness'];
  provenance: GeometryDesc['provenance'];
}

export interface TrailPoint {
  t: number;
  x: number;
  y: number;
  /** First point of a new trail segment (never joined to the previous). */
  gap: boolean;
}

export interface VehicleTrack {
  id: number;
  own: boolean;
  last: VehiclePos;
  lastT: number;
  lastAt: number;
  /** Previous valid sample usable for interpolation, or null. */
  prev: { x: number; y: number; h: number | null; t: number } | null;
  trail: TrailPoint[];
}

/** Trails: at most this many points and seconds per vehicle. */
export const MAX_TRAIL_POINTS = 1200;
export const MAX_TRAIL_S = 60;

export class TrackStore {
  state = $state<TrackStateMsg | null>(null);
  geometry = $state<GeometryJson | null>(null);
  geometryError = $state<string | null>(null);
  /** Increments on every accepted frame (render trigger). */
  version = $state(0);
  vehicles = new Map<number, VehicleTrack>();
  private cache = new Map<string, GeometryJson>();
  private loadingId: string | null = null;

  get geometryTag(): number {
    const id = this.state?.geometry?.id;
    return id ? parseInt(id.slice(0, 8), 16) >>> 0 : 0;
  }

  applyState(m: TrackStateMsg): void {
    const prev = this.state;
    const changed = !prev || prev.epoch !== m.epoch || prev.session_id !== m.session_id || prev.geometry?.id !== m.geometry?.id || prev.status !== m.status;
    this.state = m;
    if (changed) this.clearVehicles();
    const id = m.geometry?.id ?? null;
    if (!id) {
      this.geometry = null;
      return;
    }
    const hit = this.cache.get(id);
    if (hit) {
      this.geometry = hit;
      return;
    }
    if (this.geometry && this.geometryId() !== id) this.geometry = null;
    void this.load(id);
  }

  private geometryId(): string | null {
    for (const [k, v] of this.cache) if (v === this.geometry) return k;
    return null;
  }

  private async load(id: string): Promise<void> {
    if (this.loadingId === id) return;
    this.loadingId = id;
    this.geometryError = null;
    try {
      const g = (await api2.trackGeometry(id)) as GeometryJson;
      // bounded cache: the current geometry and a few recent ones
      if (this.cache.size >= 4) this.cache.delete(this.cache.keys().next().value!);
      this.cache.set(id, g);
      if (this.state?.geometry?.id === id) this.geometry = g;
    } catch {
      this.geometryError = 'The track geometry could not be loaded.';
    } finally {
      if (this.loadingId === id) this.loadingId = null;
    }
  }

  /** Apply a frame; false when it does not belong to the current state. */
  applyFrame(f: PositionFrame, nowMs = performance.now()): boolean {
    const st = this.state;
    if (!st || st.status !== 'available' || f.epoch !== st.epoch || f.geometryTag !== this.geometryTag) return false;
    if (f.reset) this.clearVehicles();
    const seen = new Set<number>();
    f.vehicles.forEach((v, k) => {
      seen.add(v.id);
      let tr = this.vehicles.get(v.id);
      if (!tr) {
        tr = { id: v.id, own: k === f.own, last: v, lastT: f.tNs, lastAt: nowMs, prev: null, trail: [] };
        this.vehicles.set(v.id, tr);
      }
      const continuous = !f.reset && !v.discontinuity && !v.stale && v.xy !== null && tr.last.xy !== null && !tr.last.stale && f.tNs > tr.lastT;
      tr.prev = continuous && tr.last.xy ? { x: tr.last.xy[0], y: tr.last.xy[1], h: tr.last.heading, t: tr.lastT } : null;
      tr.own = k === f.own;
      tr.last = v;
      tr.lastAt = nowMs;
      if (v.xy && !v.stale) {
        const pt = { t: f.tNs, x: v.xy[0], y: v.xy[1], gap: !continuous };
        const last = tr.trail[tr.trail.length - 1];
        if (!last || last.t !== pt.t) tr.trail.push(pt);
        const t0 = f.tNs - MAX_TRAIL_S * 1e9;
        let drop = 0;
        while (drop < tr.trail.length && (tr.trail.length - drop > MAX_TRAIL_POINTS || tr.trail[drop]!.t < t0)) drop++;
        if (drop) tr.trail.splice(0, drop);
        if (tr.trail[0]) tr.trail[0].gap = true;
      }
      tr.lastT = f.tNs;
    });
    // vehicles missing from the frame are gone
    for (const id of [...this.vehicles.keys()]) if (!seen.has(id)) this.vehicles.delete(id);
    this.version++;
    return true;
  }

  clearVehicles(): void {
    this.vehicles.clear();
    this.version++;
  }

  disconnect(): void {
    this.state = null;
    this.clearVehicles();
  }

  /** Drawable position: interpolated between two continuous valid samples
   * (rendered one frame interval behind), else the last sample; null when
   * unavailable. Stale samples are never interpolated. */
  render(tr: VehicleTrack, nowMs: number, intervalMs: number): { x: number; y: number; h: number | null; stale: boolean } | null {
    const v = tr.last;
    if (!v.xy) return null;
    if (!tr.prev || v.stale) return { x: v.xy[0], y: v.xy[1], h: v.heading, stale: v.stale };
    const a = Math.min(1, Math.max(0, (nowMs - tr.lastAt) / Math.max(1, intervalMs)));
    const x = tr.prev.x + (v.xy[0] - tr.prev.x) * a;
    const y = tr.prev.y + (v.xy[1] - tr.prev.y) * a;
    let h = v.heading;
    if (h !== null && tr.prev.h !== null) {
      let d = h - tr.prev.h;
      while (d > Math.PI) d -= 2 * Math.PI;
      while (d < -Math.PI) d += 2 * Math.PI;
      h = tr.prev.h + d * a;
    }
    return { x, y, h, stale: false };
  }

  /** Own vehicle position at replay time `tNs` from its trail (cursor link);
   * null outside the trail or across a gap. */
  ownAt(tNs: number): { x: number; y: number } | null {
    const own = [...this.vehicles.values()].find((v) => v.own);
    const tr = own?.trail;
    if (!tr || tr.length === 0 || tNs < tr[0]!.t || tNs > tr[tr.length - 1]!.t) return null;
    let lo = 0;
    let hi = tr.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (tr[mid]!.t <= tNs) lo = mid;
      else hi = mid - 1;
    }
    const p = tr[lo]!;
    const q = tr[lo + 1];
    if (!q || q.gap) return { x: p.x, y: p.y };
    const a = (tNs - p.t) / Math.max(1, q.t - p.t);
    return { x: p.x + (q.x - p.x) * a, y: p.y + (q.y - p.y) * a };
  }

  /** Nearest own-trail time to a map point within `maxM` metres. */
  ownTimeNear(x: number, y: number, maxM: number): number | null {
    const own = [...this.vehicles.values()].find((v) => v.own);
    let best: number | null = null;
    let bd = maxM * maxM;
    for (const p of own?.trail ?? []) {
      const d = (p.x - x) ** 2 + (p.y - y) ** 2;
      if (d <= bd) {
        bd = d;
        best = p.t;
      }
    }
    return best;
  }
}
