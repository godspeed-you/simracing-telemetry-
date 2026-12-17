// Unit conversion at the view boundary (TELEMETRY.md: SI internally,
// conversion only for display). Unknown units are never guessed: the value
// is shown raw with its source unit.

import type { ChannelInfo } from './protocol/messages';

export interface DisplayUnit {
  id: string;
  label: string;
  /** display = si * factor + offset */
  factor: number;
  offset: number;
}

const G0 = 9.80665;

const BY_SI: Record<string, DisplayUnit[]> = {
  'm/s': [
    { id: 'km/h', label: 'km/h', factor: 3.6, offset: 0 },
    { id: 'mph', label: 'mph', factor: 2.2369362920544, offset: 0 },
    { id: 'm/s', label: 'm/s', factor: 1, offset: 0 },
  ],
  // m/s² first: converting to g is offered but never the default, because
  // the AC EVO export labels values in g as m/s2 (ADR-0008 §4).
  'm/s²': [
    { id: 'm/s²', label: 'm/s²', factor: 1, offset: 0 },
    { id: 'g', label: 'g', factor: 1 / G0, offset: 0 },
  ],
  ratio: [
    { id: '%', label: '%', factor: 100, offset: 0 },
    { id: 'ratio', label: 'ratio', factor: 1, offset: 0 },
  ],
  rpm: [{ id: 'rpm', label: 'rpm', factor: 1, offset: 0 }],
  rad: [
    { id: 'deg', label: '°', factor: 180 / Math.PI, offset: 0 },
    { id: 'rad', label: 'rad', factor: 1, offset: 0 },
  ],
  'rad/s': [
    { id: 'deg/s', label: '°/s', factor: 180 / Math.PI, offset: 0 },
    { id: 'rad/s', label: 'rad/s', factor: 1, offset: 0 },
  ],
  Pa: [
    { id: 'bar', label: 'bar', factor: 1e-5, offset: 0 },
    { id: 'psi', label: 'psi', factor: 1 / 6894.757293168, offset: 0 },
    { id: 'kPa', label: 'kPa', factor: 1e-3, offset: 0 },
  ],
  '°C': [
    { id: '°C', label: '°C', factor: 1, offset: 0 },
    { id: '°F', label: '°F', factor: 1.8, offset: 32 },
  ],
  m: [
    { id: 'mm', label: 'mm', factor: 1000, offset: 0 },
    { id: 'm', label: 'm', factor: 1, offset: 0 },
  ],
  L: [{ id: 'L', label: 'L', factor: 1, offset: 0 }],
  N: [{ id: 'N', label: 'N', factor: 1, offset: 0 }],
  'N·m': [{ id: 'N·m', label: 'N·m', factor: 1, offset: 0 }],
  W: [
    { id: 'kW', label: 'kW', factor: 1e-3, offset: 0 },
    { id: 'W', label: 'W', factor: 1, offset: 0 },
  ],
  J: [
    { id: 'kJ', label: 'kJ', factor: 1e-3, offset: 0 },
    { id: 'J', label: 'J', factor: 1, offset: 0 },
  ],
  s: [{ id: 's', label: 's', factor: 1, offset: 0 }],
  integer: [{ id: 'integer', label: '', factor: 1, offset: 0 }],
  bool: [{ id: 'bool', label: '', factor: 1, offset: 0 }],
};

/** Display units available for a channel; first entry is the default. */
export function unitsFor(ch: Pick<ChannelInfo, 'si_unit' | 'to_si' | 'source_unit' | 'unit_interpretation'> | undefined): DisplayUnit[] {
  if (ch?.unit_interpretation) {
    // Values are already in the interpreted unit: shown as-is, labelled.
    const u = ch.unit_interpretation.unit;
    return [{ id: `interp:${u}`, label: `${u} (inferred)`, factor: 1, offset: 0 }];
  }
  if (!ch || !ch.si_unit || !ch.to_si) {
    const label = ch?.source_unit ? `${ch.source_unit} (raw)` : 'raw';
    return [{ id: 'raw', label, factor: 1, offset: 0 }];
  }
  return BY_SI[ch.si_unit] ?? [{ id: ch.si_unit, label: ch.si_unit, factor: 1, offset: 0 }];
}

/** Converter from wire value (source unit) to the chosen display unit. */
export function converter(ch: ChannelInfo | undefined, unitId: string | undefined): { f: (v: number) => number; unit: DisplayUnit; raw: boolean } {
  const opts = unitsFor(ch);
  const unit = opts.find((u) => u.id === unitId) ?? opts[0]!;
  if (unit.id.startsWith('interp:')) return { f: (v) => v, unit, raw: false };
  if (!ch || !ch.to_si || unit.id === 'raw') return { f: (v) => v, unit, raw: true };
  const [scale, offset] = ch.to_si;
  return { f: (v) => (v * scale + offset) * unit.factor + unit.offset, unit, raw: false };
}

/** Group key for plots: channels sharing a pane must share display units. */
export function unitKey(ch: ChannelInfo | undefined, unitId?: string): string {
  return converter(ch, unitId).unit.label;
}

export function formatNumber(v: number, decimals: number): string {
  if (!Number.isFinite(v)) return '—';
  const d = Math.max(0, Math.min(3, Math.trunc(decimals)));
  const s = v.toFixed(d);
  // Avoid "-0".
  return /^-0(\.0+)?$/.test(s) ? s.slice(1) : s;
}

export function formatDuration(ns: number): string {
  if (!Number.isFinite(ns) || ns < 0) return '—';
  // Round to tenths first so 59.97 s renders as 1:00.0, not 0:60.0.
  const total = Math.round(ns / 1e8) / 10;
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = s.toFixed(1).padStart(4, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
}
