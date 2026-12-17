// Presentation rules for reference comparisons (ADR-0008 §3,
// docs/design/REFERENCE-DASHBOARD-003.md "Presentation states"). One module
// for every widget and the export view: states always carry text (colour
// is never the only carrier), numbers are rounded to a resolution derived
// from the heuristic scale, and no PB / valid-lap / BTG wording exists.

import { Q, type CmpPoint } from '../protocol/cmpframe';

export const QUALITY_KEY = ['unavailable', 'provisional', 'anchored', 'normalized', 'distance_only', 'position'] as const;

export const QUALITY_LABEL: Record<number, string> = {
  0: 'unavailable',
  1: 'provisional',
  2: 'anchored estimate',
  3: 'normalized estimate',
  4: 'distance-only estimate',
  5: 'position',
};

/** Mirrors `telemetry_analysis::Reason::text`. */
export const REASON_TEXT: Record<number, string> = {
  0: '',
  1: 'waiting for a comparable start boundary',
  2: 'beyond the provisional horizon; waiting for the next anchor',
  3: 'beyond the reference interval',
  4: 'reset detected; unavailable until the next boundary',
  5: 'data gap longer than 1 s; unavailable until the next boundary',
  6: 'reverse motion; unavailable until the next boundary',
  7: 'non-increasing timestamp',
  8: 'reference stationary at this point; time delta withheld',
  9: 'run longer than the supported maximum',
  10: 'inside a bridged data gap (estimate only)',
  11: 'invalid speed sample',
};

/** Same thresholds as `telemetry_analysis::metrics::delta_resolution`. */
export function deltaResolution(sigmaT: number): number | null {
  if (!Number.isFinite(sigmaT) || sigmaT < 0) return null;
  if (sigmaT <= 0.05) return 0.1;
  if (sigmaT <= 0.25) return 0.5;
  if (sigmaT <= 1.0) return 1.0;
  return null;
}

/** Same thresholds as `telemetry_analysis::metrics::speed_resolution` (m/s). */
export function speedResolution(sigmaV: number): number | null {
  if (!Number.isFinite(sigmaV) || sigmaV < 0) return null;
  if (sigmaV <= 0.05) return 0.1;
  if (sigmaV <= 0.25) return 0.5;
  if (sigmaV <= 1.0) return 1.0;
  if (sigmaV <= 2.5) return 5.0;
  return null;
}

export function roundTo(x: number, res: number): number {
  return Math.round(x / res) * res;
}

function decimalsFor(res: number): number {
  return res < 1 ? 1 : 0;
}

/** Signed fixed text at the resolution; `null` when not displayable. */
export function fmtSigned(x: number, res: number | null, unit: string): string | null {
  if (res === null || !Number.isFinite(x)) return null;
  const v = roundTo(x, res);
  const d = decimalsFor(res);
  const s = Math.abs(v) < res / 2 ? (0).toFixed(d) : `${v > 0 ? '+' : '−'}${Math.abs(v).toFixed(d)}`;
  return `${s} ${unit}`;
}

/** Directional claims: anchored and |diff| >= 2 x scale (not a statistical guarantee). */
export function directional(q: number, diff: number, scale: number): boolean {
  return q === Q.anchored && Number.isFinite(diff) && Number.isFinite(scale) && Math.abs(diff) >= 2 * scale;
}

export type DeltaKind = 'unselected' | 'inactive' | 'unavailable' | 'stale' | 'provisional' | 'anchored' | 'lower';

export interface DeltaView {
  kind: DeltaKind;
  /** Large text: number or em dash. */
  main: string;
  /** Short state label shown next to the number (always present). */
  label: string;
  /** Longer explanation (details popover, aria). */
  detail: string;
  resolution: number | null;
  /** Whether a direction ("slower"/"faster") may be stated. */
  direction: 'slower' | 'faster' | null;
}

const ESTIMATED = 'Estimated · unverified timing';

/**
 * Time scale of a point: the engine's sigma_t when present (snapshots,
 * corrections), else h / max(v_ref, 5 m/s) with v_ref = current speed -
 * speed delta (the engine's own formula), else h / 5 m/s.
 */
export function sigmaOf(p: CmpPoint, vCur?: number): number {
  if (Number.isFinite(p.st)) return p.st;
  if (!Number.isFinite(p.h)) return NaN;
  const vRef = vCur !== undefined && Number.isFinite(vCur) && Number.isFinite(p.dv) ? vCur - p.dv : NaN;
  return p.h / Math.max(Number.isFinite(vRef) ? vRef : 5, 5);
}

/** Delta view of one slot (see `sigmaOf` for the time scale). */
export function deltaView(p: CmpPoint | undefined, opts: { selected: boolean; live: boolean; slotReason?: string | null; status?: string; vCur?: number }): DeltaView {
  const v = (kind: DeltaKind, main: string, label: string, detail: string, resolution: number | null = null, direction: 'slower' | 'faster' | null = null): DeltaView => ({ kind, main, label, detail, resolution, direction });
  if (!opts.selected) return v('unselected', 'Select a reference', '', 'No reference is selected for the shared comparison.');
  if (opts.slotReason) return v('unavailable', '—', 'unavailable', opts.slotReason);
  if (opts.status && opts.status !== 'active') return v('inactive', '—', opts.status.replace(/_/g, ' '), 'The comparison is not active.');
  if (!opts.live) return v('stale', '—', 'stale', 'Connection lost; values are not shown as live.');
  if (!p) return v('unavailable', '—', 'waiting', 'No comparison output yet.');
  if (p.q === Q.unavailable) return v('unavailable', '—', 'unavailable', REASON_TEXT[p.r] || 'unavailable');
  const sigmaT = sigmaOf(p, opts.vCur);
  const res = deltaResolution(sigmaT);
  const txt = fmtSigned(p.delta, res, 's');
  if (txt === null) {
    return v(p.q === Q.provisional ? 'provisional' : 'unavailable', '—', p.q === Q.provisional ? 'provisional' : 'too uncertain', Number.isFinite(p.delta) ? 'The heuristic time scale is too large to display a number.' : REASON_TEXT[p.r] || 'no delta at this point');
  }
  const scale = `heuristic scale ±${Number.isFinite(p.h) ? p.h.toFixed(0) : '?'} m (not a confidence interval)`;
  if (p.q === Q.provisional) return v('provisional', txt, 'provisional', `Provisional (unit-slope since the last anchor; no direction). ${scale}`, res);
  if (p.q === Q.normalized || p.q === Q.distance_only) return v('lower', txt, QUALITY_LABEL[p.q]!, `Lower-confidence ${QUALITY_LABEL[p.q]}; no direction. ${scale}`, res);
  const dir = directional(p.q, p.delta, sigmaT) ? (p.delta > 0 ? 'slower' : 'faster') : null;
  return v('anchored', txt, ESTIMATED, `Anchored curvature estimate (matched features, not a verified position). ${scale}${p.r === 10 ? '; inside a bridged gap' : ''}`, res, dir);
}

/** Speed delta text (m/s input, km/h display), or `null`. */
export function speedDeltaText(p: CmpPoint | undefined): string | null {
  if (!p || p.q === Q.unavailable || !Number.isFinite(p.dv)) return null;
  const res = speedResolution(Number.isFinite(p.sv) ? p.sv : NaN);
  if (res === null) return null;
  return fmtSigned(p.dv * 3.6, res * 3.6 >= 1 ? Math.round(res * 3.6) : 1, 'km/h');
}

/** Line pattern per slot (colour-independent): current solid, primary dashed, overlays dotted / dash-dot / long dash. */
export const SLOT_DASH: number[][] = [[6, 4], [2, 3], [8, 3, 2, 3], [12, 4]];
export const SLOT_NAMES = ['Primary', 'Overlay 1', 'Overlay 2', 'Overlay 3'];
