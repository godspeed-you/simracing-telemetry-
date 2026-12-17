// Typed widget registry (SPEC-002 §6, DASHBOARD-002 "Widget registry").
// Metadata only — renderers are mapped in ./components.ts so this module
// stays testable without a DOM. Every widget declares ID/version, spans,
// typed config fields with defaults, channel requirements and a capability
// predicate. Unknown types/versions become a safe "unsupported" tile.

import type { ChannelInfo } from '../protocol/messages';
import type { Config, ConfigValue, WidgetInstance } from '../layout/schema';
import { MAX_NAME } from '../layout/schema';

export type Field =
  | { key: string; kind: 'channel'; label: string; optional?: boolean; accept?: (c: ChannelInfo) => boolean }
  | { key: string; kind: 'channels'; label: string; min: number; max: number }
  | { key: string; kind: 'unit'; label: string; channelKey: string }
  | { key: string; kind: 'text'; label: string; max: number }
  | { key: string; kind: 'number'; label: string; min: number; max: number; step: number; optional?: boolean }
  | { key: string; kind: 'enum'; label: string; options: { value: string | number; label: string }[] }
  | { key: string; kind: 'bool'; label: string };

export type Category = 'Values' | 'Inputs' | 'Plots' | 'Session' | 'Vehicle' | 'Reference' | 'Track';

export interface WidgetDef {
  type: string;
  version: number;
  title: string;
  category: Category;
  priority: 'P0' | 'P1';
  description: string;
  min: { w: number; h: number };
  max: { w: number; h: number };
  size: { w: number; h: number };
  fields: Field[];
  defaults: Config;
  /** Stable channel IDs this instance subscribes to. */
  channels: (c: Config) => string[];
}

export const WINDOWS_S = [5, 10, 20, 60] as const;

const str = (c: Config, k: string): string => (typeof c[k] === 'string' ? (c[k] as string) : '');
const strs = (c: Config, k: string): string[] => (Array.isArray(c[k]) ? (c[k] as ConfigValue[]).filter((x): x is string => typeof x === 'string') : []);
const nonEmpty = (xs: string[]) => xs.filter((x) => x.length > 0);

export const WHEELS = ['LF', 'RF', 'LR', 'RR'] as const;
export const TEMP_ZONES = ['L', 'C', 'R'] as const;

const tyreFields: Field[] = [
  ...WHEELS.map((w): Field => ({ key: `p_${w}`, kind: 'channel', label: `Pressure ${w}`, optional: true })),
  ...WHEELS.flatMap((w) => TEMP_ZONES.map((z): Field => ({ key: `t_${w}_${z}`, kind: 'channel', label: `Temp ${w} ${z}`, optional: true }))),
  { key: 'pressure_unit', kind: 'unit', label: 'Pressure unit', channelKey: 'p_LF' },
];
const tyreDefaults: Config = {
  ...Object.fromEntries(WHEELS.map((w) => [`p_${w}`, `motec.TYRE_PRESS_${w}`])),
  ...Object.fromEntries(WHEELS.flatMap((w) => TEMP_ZONES.map((z) => [`t_${w}_${z}`, `motec.${z}_SURF_TEMP_${w}`]))),
  pressure_unit: '',
};

const DEFS: WidgetDef[] = [
  {
    type: 'value.numeric',
    version: 1,
    title: 'Numeric value',
    category: 'Values',
    priority: 'P0',
    description: 'One channel as a large number with unit, optional range bar.',
    min: { w: 2, h: 3 },
    max: { w: 12, h: 16 },
    size: { w: 4, h: 6 },
    fields: [
      { key: 'channel', kind: 'channel', label: 'Channel' },
      { key: 'label', kind: 'text', label: 'Label', max: MAX_NAME },
      { key: 'unit', kind: 'unit', label: 'Unit', channelKey: 'channel' },
      { key: 'decimals', kind: 'number', label: 'Decimals', min: 0, max: 3, step: 1 },
      { key: 'min', kind: 'number', label: 'Range min', min: -1e9, max: 1e9, step: 1, optional: true },
      { key: 'max', kind: 'number', label: 'Range max', min: -1e9, max: 1e9, step: 1, optional: true },
    ],
    defaults: { channel: 'motec.SPEED', label: 'Speed', unit: '', decimals: 0, min: null, max: null },
    channels: (c) => nonEmpty([str(c, 'channel')]),
  },
  {
    type: 'gear',
    version: 1,
    title: 'Gear',
    category: 'Values',
    priority: 'P0',
    description: 'Gear indicator. Shows the raw source value until a verified R/N mapping exists.',
    min: { w: 2, h: 3 },
    max: { w: 6, h: 16 },
    size: { w: 4, h: 6 },
    fields: [
      { key: 'channel', kind: 'channel', label: 'Gear channel' },
      { key: 'rpm', kind: 'channel', label: 'RPM channel (secondary)', optional: true },
    ],
    defaults: { channel: 'motec.GEAR', rpm: 'motec.RPMS' },
    channels: (c) => nonEmpty([str(c, 'channel'), str(c, 'rpm')]),
  },
  {
    type: 'rpm',
    version: 1,
    title: 'RPM bar',
    category: 'Values',
    priority: 'P0',
    description: 'Numeric RPM and segmented bar on a configurable display scale (no shift point).',
    min: { w: 3, h: 2 },
    max: { w: 12, h: 8 },
    size: { w: 12, h: 3 },
    fields: [
      { key: 'channel', kind: 'channel', label: 'Channel' },
      { key: 'scale_max', kind: 'number', label: 'Bar scale maximum (display only)', min: 100, max: 30000, step: 100 },
      { key: 'segments', kind: 'number', label: 'Segments', min: 0, max: 40, step: 1 },
    ],
    defaults: { channel: 'motec.RPMS', scale_max: 10000, segments: 20 },
    channels: (c) => nonEmpty([str(c, 'channel')]),
  },
  {
    type: 'input.bar',
    version: 1,
    title: 'Pedal / input bar',
    category: 'Inputs',
    priority: 'P0',
    description: 'A verified 0–100 % ratio channel as a bar with number.',
    min: { w: 2, h: 2 },
    max: { w: 12, h: 16 },
    size: { w: 6, h: 4 },
    fields: [
      { key: 'channel', kind: 'channel', label: 'Channel (ratio)', accept: (c) => c.si_unit === 'ratio' },
      { key: 'label', kind: 'text', label: 'Label', max: MAX_NAME },
      {
        key: 'orientation',
        kind: 'enum',
        label: 'Orientation',
        options: [
          { value: 'horizontal', label: 'Horizontal' },
          { value: 'vertical', label: 'Vertical' },
        ],
      },
      {
        key: 'tone',
        kind: 'enum',
        label: 'Color',
        options: [
          { value: 'throttle', label: 'Throttle (green)' },
          { value: 'brake', label: 'Brake (red)' },
          { value: 'clutch', label: 'Clutch (violet)' },
          { value: 'neutral', label: 'Neutral' },
        ],
      },
    ],
    defaults: { channel: 'motec.THROTTLE', label: 'Throttle', orientation: 'horizontal', tone: 'throttle' },
    channels: (c) => nonEmpty([str(c, 'channel')]),
  },
  {
    type: 'plot.timeseries',
    version: 1,
    title: 'Time-series plot',
    category: 'Plots',
    priority: 'P0',
    description: '1–4 channels over source time; one pane per unit; shared cursor, freeze, zoom.',
    min: { w: 3, h: 3 },
    max: { w: 12, h: 32 },
    size: { w: 12, h: 8 },
    fields: [
      { key: 'title', kind: 'text', label: 'Title', max: MAX_NAME },
      { key: 'channels', kind: 'channels', label: 'Channels', min: 1, max: 4 },
      { key: 'window_s', kind: 'enum', label: 'History', options: WINDOWS_S.map((w) => ({ value: w, label: `${w} s` })) },
      { key: 'legend', kind: 'bool', label: 'Legend' },
      { key: 'y_min', kind: 'number', label: 'Y min (first pane, display units)', min: -1e9, max: 1e9, step: 1, optional: true },
      { key: 'y_max', kind: 'number', label: 'Y max (first pane, display units)', min: -1e9, max: 1e9, step: 1, optional: true },
    ],
    defaults: { title: 'Pedals', channels: ['motec.THROTTLE', 'motec.BRAKE'], window_s: 20, legend: true, y_min: null, y_max: null },
    channels: (c) => nonEmpty(strs(c, 'channels')).slice(0, 4),
  },
  {
    type: 'session.status',
    version: 1,
    title: 'Source status',
    category: 'Session',
    priority: 'P0',
    description: 'Source lifecycle, epoch, connection, age, metadata and uncertainty.',
    min: { w: 3, h: 3 },
    max: { w: 12, h: 16 },
    size: { w: 4, h: 6 },
    fields: [],
    defaults: {},
    channels: () => [],
  },
  {
    type: 'session.catalog',
    version: 1,
    title: 'Session browser',
    category: 'Session',
    priority: 'P0',
    description: 'Paginated stored sessions with filter, refresh and select (authorized).',
    min: { w: 3, h: 6 },
    max: { w: 12, h: 64 },
    size: { w: 3, h: 16 },
    fields: [
      {
        key: 'page_size',
        kind: 'enum',
        label: 'Page size',
        options: [20, 50, 100].map((n) => ({ value: n, label: String(n) })),
      },
      { key: 'hide_empty', kind: 'bool', label: 'Hide empty sessions' },
    ],
    defaults: { page_size: 50, hide_empty: false },
    channels: () => [],
  },
  {
    type: 'session.timeline',
    version: 1,
    title: 'Session timeline',
    category: 'Session',
    priority: 'P0',
    description: 'Session metadata, uncertain lap intervals and seek (authorized).',
    min: { w: 4, h: 3 },
    max: { w: 12, h: 12 },
    size: { w: 9, h: 4 },
    fields: [],
    defaults: {},
    channels: () => [],
  },
  {
    type: 'data.quality',
    version: 1,
    title: 'Data quality',
    category: 'Session',
    priority: 'P0',
    description: 'Native vs observed rate, provenance, validity counters; publish and render rates.',
    min: { w: 3, h: 4 },
    max: { w: 12, h: 64 },
    size: { w: 4, h: 8 },
    fields: [{ key: 'channels', kind: 'channels', label: 'Channels (empty = all subscribed)', min: 0, max: 16 }],
    defaults: { channels: [] },
    channels: (c) => nonEmpty(strs(c, 'channels')),
  },
  {
    type: 'reference.delta',
    version: 2,
    title: 'Delta (estimated)',
    category: 'Reference',
    priority: 'P0',
    description: 'Estimated elapsed-time and speed delta to the shared reference (primary large, overlays small) with its state; unverified timing, never a PB.',
    min: { w: 2, h: 3 },
    max: { w: 12, h: 12 },
    size: { w: 4, h: 6 },
    fields: [
      { key: 'show_speed', kind: 'bool', label: 'Show speed delta' },
      { key: 'show_overlays', kind: 'bool', label: 'Show overlays (this browser)' },
    ],
    defaults: { show_speed: true, show_overlays: true },
    channels: () => [],
  },
  {
    type: 'reference.trace',
    version: 1,
    title: 'Reference trace',
    category: 'Reference',
    priority: 'P0',
    description: 'Estimated delta or speed against reference distance for the primary and overlays; gaps, provisional parts and revisions visible.',
    min: { w: 4, h: 4 },
    max: { w: 12, h: 32 },
    size: { w: 8, h: 8 },
    fields: [
      { key: 'metric', kind: 'enum', label: 'Metric', options: [{ value: 'delta', label: 'Estimated delta' }, { value: 'speed', label: 'Speed vs reference' }] },
      { key: 'window_m', kind: 'number', label: 'Window (m)', min: 200, max: 25000, step: 100 },
      { key: 'lookahead_m', kind: 'number', label: 'Reference lookahead (m, speed only)', min: 0, max: 1000, step: 50 },
      { key: 'show_overlays', kind: 'bool', label: 'Show overlays (this browser)' },
    ],
    defaults: { metric: 'delta', window_m: 1500, lookahead_m: 0, show_overlays: true },
    channels: () => [],
  },
  {
    type: 'reference.events',
    version: 1,
    title: 'Reference events',
    category: 'Reference',
    priority: 'P0',
    description: 'Offline comparison of one interval: segment times between matched anchors and event differences with the significance caveat; export.',
    min: { w: 4, h: 6 },
    max: { w: 12, h: 48 },
    size: { w: 6, h: 12 },
    fields: [{ key: 'show_insignificant', kind: 'bool', label: 'Show differences within uncertainty' }],
    defaults: { show_insignificant: true },
    channels: () => [],
  },
  {
    type: 'reference.select',
    version: 1,
    title: 'Reference selection',
    category: 'Reference',
    priority: 'P0',
    description: 'Shared primary/overlay selection, interval evidence and owner actions (operator only).',
    min: { w: 3, h: 6 },
    max: { w: 12, h: 64 },
    size: { w: 4, h: 14 },
    fields: [],
    defaults: {},
    channels: () => [],
  },
  {
    type: 'wheel.tyre',
    version: 1,
    title: 'Tyres',
    category: 'Vehicle',
    priority: 'P1',
    description: 'Per-wheel pressure and surface temperatures (L/C/R as exported; wheel suffix unverified).',
    min: { w: 3, h: 5 },
    max: { w: 12, h: 24 },
    size: { w: 4, h: 8 },
    fields: tyreFields,
    defaults: tyreDefaults,
    channels: (c) => nonEmpty([...WHEELS.map((w) => str(c, `p_${w}`)), ...WHEELS.flatMap((w) => TEMP_ZONES.map((z) => str(c, `t_${w}_${z}`)))]),
  },
  {
    type: 'wheel.suspension',
    version: 1,
    title: 'Suspension travel',
    category: 'Vehicle',
    priority: 'P1',
    description: 'Per-wheel suspension travel, current value and short trend (raw sign convention).',
    min: { w: 3, h: 4 },
    max: { w: 12, h: 24 },
    size: { w: 4, h: 6 },
    fields: [
      ...WHEELS.map((w): Field => ({ key: `s_${w}`, kind: 'channel', label: `Travel ${w}`, optional: true })),
      { key: 'window_s', kind: 'enum', label: 'Trend', options: [5, 10, 20].map((w) => ({ value: w, label: `${w} s` })) },
    ],
    defaults: { ...Object.fromEntries(WHEELS.map((w) => [`s_${w}`, `motec.SUS_TRAVEL_${w}`])), window_s: 5 },
    channels: (c) => nonEmpty(WHEELS.map((w) => str(c, `s_${w}`))),
  },
  {
    type: 'plot.gg',
    version: 1,
    title: 'G-G scatter',
    category: 'Plots',
    priority: 'P1',
    description: 'Matched lateral/longitudinal acceleration pairs (nearest time within tolerance, no extrapolation).',
    min: { w: 3, h: 5 },
    max: { w: 12, h: 24 },
    size: { w: 4, h: 8 },
    fields: [
      { key: 'lat', kind: 'channel', label: 'Lateral acceleration (x)' },
      { key: 'lon', kind: 'channel', label: 'Longitudinal acceleration (y)' },
      { key: 'window_s', kind: 'enum', label: 'History', options: [5, 10, 20].map((w) => ({ value: w, label: `${w} s` })) },
      { key: 'max_gap_ms', kind: 'number', label: 'Max pair time difference (ms)', min: 1, max: 100, step: 1 },
    ],
    defaults: { lat: 'motec.G_LAT', lon: 'motec.G_LON', window_s: 10, max_gap_ms: 25 },
    channels: (c) => nonEmpty([str(c, 'lat'), str(c, 'lon')]),
  },
  {
    type: 'track.map',
    version: 1,
    title: 'Track map',
    category: 'Track',
    priority: 'P0',
    description: 'Track geometry with the own vehicle and opponents where the source provides positions; full track or following, bounded trails; explicit unavailable state (no positions are derived from speed or alignment).',
    min: { w: 2, h: 3 },
    max: { w: 24, h: 48 },
    size: { w: 4, h: 6 },
    fields: [
      { key: 'view', kind: 'enum', label: 'View', options: [{ value: 'full', label: 'Full track' }, { value: 'player', label: 'Follow own vehicle' }] },
      { key: 'zoom', kind: 'number', label: 'Zoom (follow view)', min: 1, max: 20, step: 0.5 },
      { key: 'orientation', kind: 'enum', label: 'Orientation', options: [{ value: 'fixed', label: 'Fixed (north up)' }, { value: 'heading', label: 'Heading up (when heading is valid)' }] },
      { key: 'opponents', kind: 'bool', label: 'Show opponents' },
      { key: 'labels', kind: 'bool', label: 'Racing-position labels' },
      { key: 'marker_size', kind: 'number', label: 'Marker size (px)', min: 3, max: 16, step: 1 },
      { key: 'trail', kind: 'enum', label: 'Trails', options: [{ value: 'off', label: 'Off' }, { value: 'own', label: 'Own vehicle' }, { value: 'all', label: 'All vehicles' }] },
      { key: 'trail_s', kind: 'number', label: 'Trail length (s)', min: 0, max: 60, step: 5 },
      { key: 'show_pit', kind: 'bool', label: 'Show pit lane and other sections' },
      { key: 'contrast', kind: 'enum', label: 'Contrast', options: [{ value: 'normal', label: 'Normal' }, { value: 'high', label: 'High' }] },
    ],
    defaults: { view: 'full', zoom: 4, orientation: 'fixed', opponents: true, labels: true, marker_size: 7, trail: 'own', trail_s: 20, show_pit: true, contrast: 'normal' },
    channels: () => [],
  },
];

export const REGISTRY: ReadonlyMap<string, WidgetDef> = new Map(DEFS.map((d) => [d.type, d]));
export const WIDGET_TYPES = DEFS.map((d) => d.type);

export function defOf(w: Pick<WidgetInstance, 'type' | 'version'>): WidgetDef | null {
  const d = REGISTRY.get(w.type);
  return d && d.version === w.version ? d : null;
}

export function minHeight(type: string): number {
  return REGISTRY.get(type)?.min.h ?? 2;
}

const CHANNEL_ID_RE = /^[A-Za-z0-9_.:-]{1,128}$/;

export interface ConfigIssue {
  key: string;
  message: string;
}

/**
 * Typed validation of a known widget's config. Returns a normalized config
 * (unknown keys dropped, defaults applied) or issues. Never throws.
 */
export function validateConfig(def: WidgetDef, raw: Config): { config: Config; issues: ConfigIssue[] } {
  const out: Config = {};
  const issues: ConfigIssue[] = [];
  for (const f of def.fields) {
    const v = raw[f.key] === undefined ? def.defaults[f.key] : raw[f.key];
    switch (f.kind) {
      case 'channel':
        if (v === '' || v === null || v === undefined) {
          if (!f.optional) issues.push({ key: f.key, message: 'channel required' });
          out[f.key] = '';
        } else if (typeof v !== 'string' || !CHANNEL_ID_RE.test(v)) issues.push({ key: f.key, message: 'invalid channel id' });
        else out[f.key] = v;
        break;
      case 'channels': {
        if (!Array.isArray(v) || !v.every((x) => typeof x === 'string' && CHANNEL_ID_RE.test(x))) {
          issues.push({ key: f.key, message: 'invalid channel list' });
          break;
        }
        const uniq = [...new Set(v as string[])];
        if (uniq.length < f.min || uniq.length > f.max) issues.push({ key: f.key, message: `select ${f.min}–${f.max} channels` });
        out[f.key] = uniq;
        break;
      }
      case 'unit':
        if (typeof v !== 'string' || v.length > 16) issues.push({ key: f.key, message: 'invalid unit' });
        else out[f.key] = v;
        break;
      case 'text':
        // eslint-disable-next-line no-control-regex -- rejecting control characters is the point
        if (typeof v !== 'string' || v.length > f.max || /[\u0000-\u001f\u007f]/.test(v)) issues.push({ key: f.key, message: `at most ${f.max} characters` });
        else out[f.key] = v;
        break;
      case 'number':
        if (v === null || v === undefined || v === '') {
          if (f.optional) out[f.key] = null;
          else issues.push({ key: f.key, message: 'number required' });
        } else if (typeof v !== 'number' || !Number.isFinite(v) || v < f.min || v > f.max) {
          issues.push({ key: f.key, message: `number ${f.min}–${f.max}` });
        } else out[f.key] = v;
        break;
      case 'enum':
        if (!f.options.some((o) => o.value === v)) issues.push({ key: f.key, message: 'invalid choice' });
        else out[f.key] = v as string | number;
        break;
      case 'bool':
        if (typeof v !== 'boolean') issues.push({ key: f.key, message: 'must be on/off' });
        else out[f.key] = v;
        break;
    }
  }
  // Cross-field checks.
  if (typeof out.min === 'number' && typeof out.max === 'number' && out.min >= out.max) issues.push({ key: 'max', message: 'max must exceed min' });
  if (typeof out.y_min === 'number' && typeof out.y_max === 'number' && out.y_min >= out.y_max) issues.push({ key: 'y_max', message: 'y max must exceed y min' });
  return { config: out, issues };
}

/** Channel IDs of a whole layout (union, stable order). */
export function layoutChannels(widgets: WidgetInstance[]): string[] {
  const seen = new Set<string>();
  for (const w of widgets) {
    const d = defOf(w);
    if (!d) continue;
    for (const c of d.channels(w.config)) seen.add(c);
  }
  return [...seen];
}

/** Capability check: which of an instance's channels are usable in this schema. */
export function capability(def: WidgetDef, config: Config, byId: Map<string, ChannelInfo>): { usable: string[]; missing: string[]; unsupported: string[] } {
  const usable: string[] = [];
  const missing: string[] = [];
  const unsupported: string[] = [];
  for (const id of def.channels(config)) {
    const c = byId.get(id);
    if (!c) missing.push(id);
    else if (c.status !== 'available') unsupported.push(id);
    else usable.push(id);
  }
  return { usable, missing, unsupported };
}
