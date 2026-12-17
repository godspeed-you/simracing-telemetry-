// Built-in presets (DASHBOARD-002 "Default presets"). They are immutable
// templates in the same versioned schema as user profiles; editing one
// creates a user copy. Channel bindings use stable source IDs because the
// canonical mapping table is empty (builtin-0): `motec.*` IDs come from the
// owner's MoTeC export inventory (docs/data/MOTEC-INVENTORY.md).

import { LAYOUT_SCHEMA, type Profile, type Variant, type WidgetInstance } from './schema';
import { REGISTRY } from '../widgets/registry';

function w(id: string, type: string, x: number, y: number, wd: number, h: number, config: Record<string, unknown> = {}): WidgetInstance {
  const def = REGISTRY.get(type);
  if (!def) throw new Error(`preset uses unknown widget ${type}`);
  return { id, type, version: def.version, x, y, w: wd, h, config: { ...structuredClone(def.defaults), ...(config as WidgetInstance['config']) } };
}

const pedals = { title: 'Pedals', channels: ['motec.THROTTLE', 'motec.BRAKE'] };

// ---------------------------------------------------------------- Drive
// 24 rows that fill the viewport. Left 8 columns: 8 rows (33 %) speed,
// gear and delta, 3 rows RPM, 4 rows pedals; right 4 columns: the track
// map over the same 15 rows (CR-018); 9 rows (37.5 %) traces at full
// width. Header/footer (connection and data quality) are outside the grid.
function driveLandscape(): Variant {
  return {
    mode: 'fit',
    rows: 24,
    widgets: [
      w('drive-speed', 'value.numeric', 0, 0, 3, 8, { channel: 'motec.SPEED', label: 'Speed', decimals: 0 }),
      w('drive-gear', 'gear', 3, 0, 2, 8),
      w('drive-delta', 'reference.delta', 5, 0, 3, 8),
      w('drive-map', 'track.map', 8, 0, 4, 15),
      w('drive-rpm', 'rpm', 0, 8, 8, 3),
      w('drive-throttle', 'input.bar', 0, 11, 4, 4, { channel: 'motec.THROTTLE', label: 'Throttle', tone: 'throttle' }),
      w('drive-brake', 'input.bar', 4, 11, 4, 4, { channel: 'motec.BRAKE', label: 'Brake', tone: 'brake' }),
      w('drive-trace', 'plot.timeseries', 0, 15, 12, 9, { ...pedals, window_s: 10 }),
    ],
  };
}

function drivePortrait(): Variant {
  return {
    mode: 'scroll',
    rows: 42,
    widgets: [
      w('drive-speed', 'value.numeric', 0, 0, 6, 7, { channel: 'motec.SPEED', label: 'Speed', decimals: 0 }),
      w('drive-gear', 'gear', 6, 0, 6, 7),
      w('drive-rpm', 'rpm', 0, 7, 12, 3),
      w('drive-throttle', 'input.bar', 0, 10, 6, 4, { channel: 'motec.THROTTLE', label: 'Throttle', tone: 'throttle' }),
      w('drive-brake', 'input.bar', 6, 10, 6, 4, { channel: 'motec.BRAKE', label: 'Brake', tone: 'brake' }),
      w('drive-delta', 'reference.delta', 0, 14, 12, 4),
      w('drive-map', 'track.map', 0, 18, 12, 9),
      w('drive-trace', 'plot.timeseries', 0, 27, 12, 10, { ...pedals, window_s: 10 }),
      w('drive-status', 'session.status', 0, 37, 12, 5),
    ],
  };
}

// ------------------------------------------------------------- Engineer
// 8/4 columns: synchronized traces left, values and P1 vehicle views right.
function engineerWide(): Variant {
  return {
    mode: 'fit',
    rows: 32,
    widgets: [
      w('eng-speed-trace', 'plot.timeseries', 0, 0, 8, 8, { title: 'Speed', channels: ['motec.SPEED'] }),
      w('eng-pedal-trace', 'plot.timeseries', 0, 8, 8, 8, pedals),
      w('eng-steer-trace', 'plot.timeseries', 0, 16, 8, 8, { title: 'Steering', channels: ['motec.STEERANGLE'] }),
      w('eng-g-trace', 'plot.timeseries', 0, 24, 8, 8, { title: 'Acceleration', channels: ['motec.G_LON', 'motec.G_LAT'] }),
      w('eng-speed', 'value.numeric', 8, 0, 2, 5, { channel: 'motec.SPEED', label: 'Speed', decimals: 0 }),
      w('eng-gear', 'gear', 10, 0, 2, 5),
      w('eng-rpm', 'rpm', 8, 5, 4, 3),
      w('eng-tyre', 'wheel.tyre', 8, 8, 4, 9),
      w('eng-sus', 'wheel.suspension', 8, 17, 4, 7),
      w('eng-gg', 'plot.gg', 8, 24, 4, 8),
    ],
  };
}

function engineerCompact(): Variant {
  // Same grouping; scrolls at compact heights instead of shrinking text.
  return { ...engineerWide(), mode: 'scroll' };
}

// ------------------------------------------------------------- Analysis
// The session catalog and data quality form a collapsible 3-column sidebar
// (CR-006): collapsing it gives the plots the full width; on compact and
// portrait screens it opens as a drawer from the top bar.
function analysisWide(): Variant {
  return {
    mode: 'fit',
    rows: 32,
    sidebar: 3,
    widgets: [
      w('ana-catalog', 'session.catalog', 0, 0, 3, 20),
      w('ana-quality', 'data.quality', 0, 20, 3, 12),
      w('ana-timeline', 'session.timeline', 3, 0, 9, 4),
      w('ana-speed', 'plot.timeseries', 3, 4, 9, 6, { title: 'Speed', channels: ['motec.SPEED'], window_s: 60 }),
      w('ana-pedals', 'plot.timeseries', 3, 10, 9, 6, { ...pedals, window_s: 60 }),
      w('ana-steer', 'plot.timeseries', 3, 16, 9, 5, { title: 'Steering', channels: ['motec.STEERANGLE'], window_s: 60 }),
      w('ana-g', 'plot.timeseries', 3, 21, 9, 6, { title: 'Acceleration', channels: ['motec.G_LON', 'motec.G_LAT'], window_s: 60 }),
      w('ana-extra', 'plot.timeseries', 3, 27, 9, 5, { title: 'Engine', channels: ['motec.RPMS'], window_s: 60 }),
    ],
  };
}

function analysisCompact(): Variant {
  // Tablet widths: the plots use the full width; the sidebar (catalog and
  // data quality) is a drawer, opened with the top bar's Sidebar button.
  return {
    mode: 'scroll',
    rows: 36,
    sidebar: 3,
    widgets: [
      w('ana-catalog', 'session.catalog', 0, 0, 3, 22),
      w('ana-quality', 'data.quality', 0, 22, 3, 14),
      w('ana-timeline', 'session.timeline', 3, 0, 9, 4),
      w('ana-speed', 'plot.timeseries', 3, 4, 9, 6, { title: 'Speed', channels: ['motec.SPEED'], window_s: 60 }),
      w('ana-pedals', 'plot.timeseries', 3, 10, 9, 6, { ...pedals, window_s: 60 }),
      w('ana-steer', 'plot.timeseries', 3, 16, 9, 6, { title: 'Steering', channels: ['motec.STEERANGLE'], window_s: 60 }),
      w('ana-g', 'plot.timeseries', 3, 22, 9, 6, { title: 'Acceleration', channels: ['motec.G_LON', 'motec.G_LAT'], window_s: 60 }),
      w('ana-extra', 'plot.timeseries', 3, 28, 9, 6, { title: 'Engine', channels: ['motec.RPMS'], window_s: 60 }),
    ],
  };
}

// -------------------------------------------------------------- Compare
// Reference workspace (ADR-0008 §2): selection and interval evidence in the
// collapsible sidebar, delta and traces against reference distance, the
// offline event table. Editable like every preset.
function compareWide(): Variant {
  return {
    mode: 'fit',
    rows: 32,
    sidebar: 4,
    widgets: [
      w('cmp-select', 'reference.select', 0, 0, 4, 32),
      w('cmp-delta', 'reference.delta', 4, 0, 3, 7),
      w('cmp-timeline', 'session.timeline', 7, 0, 5, 4),
      w('cmp-speed', 'value.numeric', 7, 4, 5, 3, { channel: 'motec.SPEED', label: 'Speed', decimals: 0 }),
      w('cmp-trace-delta', 'reference.trace', 4, 7, 8, 8, { metric: 'delta' }),
      w('cmp-trace-speed', 'reference.trace', 4, 15, 8, 7, { metric: 'speed', lookahead_m: 200 }),
      w('cmp-events', 'reference.events', 4, 22, 8, 10),
    ],
  };
}

function compareCompact(): Variant {
  return {
    mode: 'scroll',
    rows: 40,
    sidebar: 4,
    widgets: [
      w('cmp-select', 'reference.select', 0, 0, 4, 40),
      w('cmp-delta', 'reference.delta', 4, 0, 4, 7),
      w('cmp-timeline', 'session.timeline', 8, 0, 4, 7),
      w('cmp-trace-delta', 'reference.trace', 4, 7, 8, 9, { metric: 'delta' }),
      w('cmp-trace-speed', 'reference.trace', 4, 16, 8, 9, { metric: 'speed', lookahead_m: 200 }),
      w('cmp-events', 'reference.events', 4, 25, 8, 15),
    ],
  };
}

function comparePortrait(): Variant {
  return {
    mode: 'scroll',
    rows: 60,
    widgets: [
      w('cmp-delta', 'reference.delta', 0, 0, 12, 6),
      w('cmp-timeline', 'session.timeline', 0, 6, 12, 4),
      w('cmp-trace-delta', 'reference.trace', 0, 10, 12, 9, { metric: 'delta' }),
      w('cmp-trace-speed', 'reference.trace', 0, 19, 12, 9, { metric: 'speed' }),
      w('cmp-events', 'reference.events', 0, 28, 12, 14),
      w('cmp-select', 'reference.select', 0, 42, 12, 18),
    ],
  };
}

function preset(id: string, name: string, variants: Profile['variants']): Profile {
  return { schema: LAYOUT_SCHEMA, id, name, origin: id, builtin: true, variants, updated: 0 };
}

export function presets(): Profile[] {
  return [
    preset('preset-drive', 'Drive', { compact: driveLandscape(), wide: driveLandscape(), portrait: drivePortrait() }),
    preset('preset-engineer', 'Engineer', { compact: engineerCompact(), wide: engineerWide() }),
    preset('preset-analysis', 'Analysis', { compact: analysisCompact(), wide: analysisWide() }),
    preset('preset-compare', 'Compare', { compact: compareCompact(), wide: compareWide(), portrait: comparePortrait() }),
  ];
}

export const DEFAULT_PROFILE = 'preset-drive';
