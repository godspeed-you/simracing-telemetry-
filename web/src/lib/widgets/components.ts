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
import ReferenceDelta from './ReferenceDelta.svelte';
import ReferenceTrace from './ReferenceTrace.svelte';
import ReferenceEvents from './ReferenceEvents.svelte';
import ReferenceSelect from './ReferenceSelect.svelte';
import Tyres from './Tyres.svelte';
import Suspension from './Suspension.svelte';
import GG from './GG.svelte';
import TrackMap from './TrackMap.svelte';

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
  'reference.delta': ReferenceDelta,
  'reference.trace': ReferenceTrace,
  'reference.events': ReferenceEvents,
  'reference.select': ReferenceSelect,
  'wheel.tyre': Tyres,
  'wheel.suspension': Suspension,
  'plot.gg': GG,
  'track.map': TrackMap,
};

export type WidgetProps = { inst: WidgetInstance };
