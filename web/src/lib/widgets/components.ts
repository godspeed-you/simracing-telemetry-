// Renderer map for registry widget types (see ./registry.ts).

import type { Component } from 'svelte';
import type { WidgetInstance } from '../layout/schema';
import NumericValue from './NumericValue.svelte';
import Gear from './Gear.svelte';
import Rpm from './Rpm.svelte';
import InputBar from './InputBar.svelte';
import TimeSeries from './TimeSeries.svelte';
import SessionStatus from './SessionStatus.svelte';
import SessionCatalog from './SessionCatalog.svelte';
import SessionTimeline from './SessionTimeline.svelte';
import DataQuality from './DataQuality.svelte';
import DeltaPlaceholder from './DeltaPlaceholder.svelte';
import Tyres from './Tyres.svelte';
import Suspension from './Suspension.svelte';
import GG from './GG.svelte';

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const COMPONENTS: Record<string, Component<any>> = {
  'value.numeric': NumericValue,
  gear: Gear,
  rpm: Rpm,
  'input.bar': InputBar,
  'plot.timeseries': TimeSeries,
  'session.status': SessionStatus,
  'session.catalog': SessionCatalog,
  'session.timeline': SessionTimeline,
  'data.quality': DataQuality,
  'reference.delta': DeltaPlaceholder,
  'wheel.tyre': Tyres,
  'wheel.suspension': Suspension,
  'plot.gg': GG,
};

export type WidgetProps = { inst: WidgetInstance };
