<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { cfgNum, cfgOptNum, cfgStr, rateLabel, read } from './common';
  import StateBadge from './StateBadge.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const id = $derived(cfgStr(inst.config, 'channel'));
  const r = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    return read(app, id, cfgStr(inst.config, 'unit'), cfgNum(inst.config, 'decimals', 1));
  });
  const label = $derived(cfgStr(inst.config, 'label') || r.ch?.name || id);
  const lo = $derived(cfgOptNum(inst.config, 'min'));
  const hi = $derived(cfgOptNum(inst.config, 'max'));
  const frac = $derived(lo !== null && hi !== null && Number.isFinite(r.display) ? Math.max(0, Math.min(1, (r.display - lo) / (hi - lo))) : null);
</script>

<div class="numeric kind-{r.state.kind}" role="group" aria-label={label}>
  <div class="head">
    <span class="label">{label}</span>
    <StateBadge state={r.state} />
  </div>
  <div class="value" aria-live="off">
    <span class="num tabular">{r.text}</span>
    <span class="unit">{r.unit.label}</span>
  </div>
  {#if frac !== null}
    <div class="range" role="meter" aria-valuemin={lo} aria-valuemax={hi} aria-valuenow={r.display} aria-label="{label} range">
      <div class="range-fill" style:--f={frac}></div>
    </div>
    <div class="range-labels"><span>{lo}</span><span>{hi}</span></div>
  {/if}
  <div class="meta">{rateLabel(r.ch)}{r.raw && r.ch ? ' · raw units' : ''}</div>
</div>
