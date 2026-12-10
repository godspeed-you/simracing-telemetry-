<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { cfgStr, read } from './common';
  import StateBadge from './StateBadge.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const id = $derived(cfgStr(inst.config, 'channel'));
  const r = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    return read(app, id, '%', 0);
  });
  // Only a verified ratio (SI "ratio") is drawn as a 0–100 % bar.
  const isRatio = $derived(!r.ch || r.ch.si_unit === 'ratio');
  const frac = $derived(isRatio && Number.isFinite(r.display) && ['valid', 'held', 'stale'].includes(r.state.kind) ? Math.max(0, Math.min(1, r.display / 100)) : 0);
  const label = $derived(cfgStr(inst.config, 'label') || r.ch?.name || id);
  const vertical = $derived(cfgStr(inst.config, 'orientation') === 'vertical');
</script>

<div class="inputbar tone-{cfgStr(inst.config, 'tone', 'neutral')} kind-{r.state.kind}" class:vertical role="group" aria-label={label}>
  <div class="head">
    <span class="label">{label}</span>
    <span class="num tabular">{isRatio ? r.text : '—'}{isRatio && r.text !== '—' ? ' %' : ''}</span>
    <StateBadge state={r.state} />
  </div>
  {#if isRatio}
    <div class="track" role="meter" aria-label="{label} percent" aria-valuemin={0} aria-valuemax={100} aria-valuenow={r.text === '—' ? undefined : Math.round(frac * 100)}>
      <div class="fill" style:--f={frac}></div>
    </div>
  {:else}
    <div class="note">Not a verified 0–100 % ratio channel ({r.ch?.source_unit || 'unknown unit'}).</div>
  {/if}
</div>
