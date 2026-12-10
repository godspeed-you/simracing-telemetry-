<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { cfgNum, cfgStr, read } from './common';
  import StateBadge from './StateBadge.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const r = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    return read(app, cfgStr(inst.config, 'channel'), '', 0);
  });
  const scale = $derived(cfgNum(inst.config, 'scale_max', 10000));
  const segments = $derived(Math.round(cfgNum(inst.config, 'segments', 20)));
  const frac = $derived(Number.isFinite(r.display) && r.state.kind !== 'invalid' ? Math.max(0, Math.min(1, r.display / scale)) : 0);
  const lit = $derived(Math.round(frac * segments));
</script>

<div class="rpm kind-{r.state.kind}" role="group" aria-label="RPM">
  <div class="rpm-num">
    <span class="label">RPM</span>
    <span class="num tabular">{r.text}</span>
    <span class="unit">{r.unit.label}</span>
    <StateBadge state={r.state} />
  </div>
  <div class="rpm-bar" role="meter" aria-label="RPM bar, display scale 0 to {scale}" aria-valuemin={0} aria-valuemax={scale} aria-valuenow={Number.isFinite(r.display) ? r.display : undefined}>
    {#if segments > 0}
      {#each { length: segments }, i (i)}
        <span class="seg" class:on={i < lit}></span>
      {/each}
    {:else}
      <span class="linear" style:--f={frac}></span>
    {/if}
  </div>
  <span class="scale">0–{scale} (display scale)</span>
</div>
