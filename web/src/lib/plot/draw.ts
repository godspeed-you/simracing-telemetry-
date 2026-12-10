// Canvas plot primitives (custom renderer, ADR-0004). Draws only actual
// timestamped samples: lines connect adjacent valid samples (labelled as
// visual interpolation), break at gaps/invalid samples, and discrete
// channels are drawn as steps. Nothing is extrapolated.

import { V_GAP, V_STALE, V_VALID } from '../protocol/frame';
import type { Ring } from '../stream/ring';

export const MAX_DPR = 2;

export interface Canvas2D {
  ctx: CanvasRenderingContext2D;
  w: number; // CSS px
  h: number;
  dpr: number;
}

/** Size the backing store to CSS size × DPR (clipped to MAX_DPR). */
export function prepare(canvas: HTMLCanvasElement, cssW: number, cssH: number): Canvas2D | null {
  const ctx = canvas.getContext('2d');
  if (!ctx || cssW < 2 || cssH < 2) return null;
  const dpr = Math.min(MAX_DPR, Math.max(1, globalThis.devicePixelRatio || 1));
  const bw = Math.round(cssW * dpr);
  const bh = Math.round(cssH * dpr);
  if (canvas.width !== bw || canvas.height !== bh) {
    canvas.width = bw;
    canvas.height = bh;
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, cssW, cssH);
  return { ctx, w: cssW, h: cssH, dpr };
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Series {
  ring: Ring;
  conv: (v: number) => number;
  color: string;
  dash: number[];
  step: boolean;
}

export interface Theme {
  grid: string;
  axis: string;
  text: string;
  gap: string;
  invalid: string;
  cursor: string;
  pinned: string;
  font: string;
}

/** Visible y-range of the series over [t0, t1] in display units. */
export function yRange(series: Series[], t0: number, t1: number): [number, number] | null {
  let lo = Infinity;
  let hi = -Infinity;
  for (const s of series) {
    const r = s.ring;
    const n = r.length;
    for (let i = Math.max(0, r.lowerBound(t0) - 1); i < n; i++) {
      const t = r.tAt(i);
      if (t > t1) break;
      if (r.qAt(i) !== V_VALID && r.qAt(i) !== V_STALE) continue;
      const v = s.conv(r.vAt(i));
      if (!Number.isFinite(v)) continue;
      if (v < lo) lo = v;
      if (v > hi) hi = v;
    }
  }
  if (lo === Infinity) return null;
  if (lo === hi) {
    const pad = Math.abs(lo) > 1 ? Math.abs(lo) * 0.05 : 1;
    return [lo - pad, hi + pad];
  }
  const pad = (hi - lo) * 0.06;
  return [lo - pad, hi + pad];
}

export function niceTicks(lo: number, hi: number, count: number): number[] {
  const span = hi - lo;
  if (!(span > 0) || !Number.isFinite(span)) return [];
  const raw = span / Math.max(1, count);
  const mag = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / mag;
  const step = (norm < 1.5 ? 1 : norm < 3 ? 2 : norm < 7 ? 5 : 10) * mag;
  const out: number[] = [];
  for (let v = Math.ceil(lo / step) * step; v <= hi + step * 1e-9 && out.length < 50; v += step) out.push(Math.abs(v) < step * 1e-9 ? 0 : v);
  return out;
}

export function fmtTick(v: number, step: number): string {
  const d = step >= 1 ? 0 : Math.min(3, Math.ceil(-Math.log10(step)));
  return v.toFixed(d);
}

/** Elapsed source time label (m:ss or s). */
export function fmtTime(ns: number): string {
  const s = ns / 1e9;
  if (Math.abs(s) < 60) return `${s.toFixed(s % 1 === 0 ? 0 : 1)}s`;
  const m = Math.floor(s / 60);
  return `${m}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
}

/**
 * Draw series into `r`. x: [t0, t1] (ns), y: [y0, y1] display units.
 * Returns the number of drawn points (for diagnostics/tests).
 */
export function drawSeries(c: Canvas2D, r: Rect, s: Series, t0: number, t1: number, y0: number, y1: number, th: Theme): number {
  const { ctx } = c;
  const ring = s.ring;
  const n = ring.length;
  if (!n) return 0;
  const sx = r.w / (t1 - t0);
  const sy = r.h / (y1 - y0);
  const X = (t: number) => r.x + (t - t0) * sx;
  const Y = (v: number) => r.y + r.h - (v - y0) * sy;
  ctx.save();
  ctx.beginPath();
  ctx.rect(r.x, r.y, r.w, r.h);
  ctx.clip();
  ctx.strokeStyle = s.color;
  ctx.lineWidth = 1.6;
  ctx.setLineDash(s.dash);
  ctx.lineJoin = 'round';
  ctx.beginPath();
  let pen = false;
  let lastY = 0;
  let drawn = 0;
  const marks: { x: number; y: number; kind: number }[] = [];
  for (let i = Math.max(0, ring.lowerBound(t0) - 1); i < n; i++) {
    const t = ring.tAt(i);
    if (t > t1) {
      // One point past the edge keeps the line continuous to the border.
      if (pen && ring.qAt(i) === V_VALID) {
        const v = s.conv(ring.vAt(i));
        if (Number.isFinite(v)) {
          if (s.step) ctx.lineTo(X(t), lastY);
          ctx.lineTo(X(t), s.step ? lastY : Y(v));
        }
      }
      break;
    }
    const q = ring.qAt(i);
    if (q !== V_VALID) {
      // Gap, invalid and source-marked stale samples all break the line;
      // a stale sample keeps its (finite) value as a hollow marker, distinct
      // from the invalid tick, so stale and invalid never look alike.
      pen = false;
      if (t >= t0) {
        const v = q === V_STALE ? s.conv(ring.vAt(i)) : NaN;
        marks.push({ x: X(t), y: Number.isFinite(v) ? Y(v) : NaN, kind: q });
      }
      continue;
    }
    const v = s.conv(ring.vAt(i));
    if (!Number.isFinite(v)) {
      pen = false;
      continue;
    }
    const x = X(t);
    const y = Y(v);
    if (!pen) {
      ctx.moveTo(x, y);
      pen = true;
    } else {
      if (s.step) ctx.lineTo(x, lastY);
      ctx.lineTo(x, y);
    }
    lastY = y;
    drawn++;
  }
  ctx.stroke();
  ctx.setLineDash([]);
  // Gap (dashed full-height), invalid (bottom tick) and stale (hollow square) markers.
  for (const m of marks) {
    if (m.kind === V_GAP) {
      ctx.strokeStyle = th.gap;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(m.x, r.y);
      ctx.lineTo(m.x, r.y + r.h);
      ctx.stroke();
      ctx.setLineDash([]);
    } else if (m.kind === V_STALE) {
      if (!Number.isFinite(m.y)) continue;
      ctx.strokeStyle = s.color;
      ctx.lineWidth = 1;
      ctx.strokeRect(m.x - 2.5, m.y - 2.5, 5, 5);
    } else {
      ctx.fillStyle = th.invalid;
      ctx.fillRect(m.x - 1, r.y + r.h - 6, 2, 6);
    }
  }
  ctx.restore();
  return drawn;
}

export function drawAxes(c: Canvas2D, r: Rect, t0: number, t1: number, y0: number, y1: number, unit: string, th: Theme, showX: boolean): void {
  const { ctx } = c;
  ctx.save();
  ctx.font = th.font;
  ctx.strokeStyle = th.grid;
  ctx.fillStyle = th.text;
  ctx.lineWidth = 1;
  const yt = niceTicks(y0, y1, Math.max(2, Math.floor(r.h / 28)));
  const ystep = yt.length > 1 ? yt[1]! - yt[0]! : 1;
  ctx.textAlign = 'right';
  ctx.textBaseline = 'middle';
  for (const v of yt) {
    const y = Math.round(r.y + r.h - ((v - y0) / (y1 - y0)) * r.h) + 0.5;
    ctx.beginPath();
    ctx.moveTo(r.x, y);
    ctx.lineTo(r.x + r.w, y);
    ctx.stroke();
    ctx.fillText(fmtTick(v, ystep), r.x - 4, y);
  }
  ctx.textAlign = 'left';
  ctx.textBaseline = 'top';
  if (unit) ctx.fillText(unit, r.x + 4, r.y + 2);
  if (showX) {
    const span = t1 - t0;
    const stepS = [1, 2, 5, 10, 15, 30, 60, 120].find((s) => (span / 1e9 / s) * 60 <= r.w / 1.5) ?? 300;
    const step = stepS * 1e9;
    ctx.textAlign = 'center';
    // No ticks before session start (t < 0): nothing exists there.
    for (let t = Math.max(0, Math.ceil(t0 / step) * step); t <= t1; t += step) {
      const x = Math.round(r.x + ((t - t0) / span) * r.w) + 0.5;
      ctx.beginPath();
      ctx.moveTo(x, r.y);
      ctx.lineTo(x, r.y + r.h);
      ctx.stroke();
      ctx.fillText(fmtTime(t), x, r.y + r.h + 3);
    }
  }
  ctx.strokeStyle = th.axis;
  ctx.strokeRect(r.x + 0.5, r.y + 0.5, r.w - 1, r.h - 1);
  ctx.restore();
}

export function drawCursor(c: Canvas2D, r: Rect, x: number, pinned: boolean, th: Theme): void {
  const { ctx } = c;
  ctx.save();
  ctx.strokeStyle = pinned ? th.pinned : th.cursor;
  ctx.lineWidth = pinned ? 2 : 1;
  ctx.setLineDash(pinned ? [] : [4, 3]);
  ctx.beginPath();
  ctx.moveTo(Math.round(x) + 0.5, r.y);
  ctx.lineTo(Math.round(x) + 0.5, r.y + r.h);
  ctx.stroke();
  ctx.restore();
}

/** Nearest valid sample to t within ±tol (ns); null if none. */
export function nearestValid(ring: Ring, t: number, tol: number): { t: number; v: number } | null {
  const n = ring.length;
  if (!n) return null;
  const i = ring.lowerBound(t);
  let best: { t: number; v: number } | null = null;
  let bd = Infinity;
  for (let k = i - 1; k <= i; k++) {
    if (k < 0 || k >= n) continue;
    // Walk past invalid samples at most a few steps.
    if (ring.qAt(k) !== V_VALID) continue;
    const d = Math.abs(ring.tAt(k) - t);
    if (d <= tol && d < bd) {
      bd = d;
      best = { t: ring.tAt(k), v: ring.vAt(k) };
    }
  }
  return best;
}
