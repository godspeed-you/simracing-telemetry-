<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { converter } from '../units';
  import { cfgNum, cfgStr, read } from './common';
  import { WHEELS } from './registry';
  import Sparkline from './Sparkline.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const windowNs = $derived(cfgNum(inst.config, 'window_s', 5) * 1e9);
  const wheels = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    return WHEELS.map((w) => {
      const r = read(app, cfgStr(inst.config, `s_${w}`), '', 1);
      return { w, r, ring: r.ch ? app.view.ring(app.tel, r.ch.index) : undefined, conv: converter(r.ch, '').f };
    });
  });
  const anyAvail = $derived(wheels.some((x) => x.r.ch));
</script>

<div class="wheels" role="group" aria-label="Suspension travel">
  <div class="head">
    <span class="label">Suspension travel</span>
    <span class="lmeta">raw sign convention · position from export suffix (unverified)</span>
  </div>
  {#if !anyAvail}
    <p class="note">{app.tel.schema ? 'No suspension channels in this session.' : 'Waiting for session…'}</p>
  {:else}
    <div class="wheel-grid">
      {#each wheels as x (x.w)}
        <div class="wheel">
          <span class="wname">{x.w}</span>
          <span class="wval tabular kind-{x.r.state.kind}">{x.r.text}<small>&nbsp;{x.r.unit.label}</small></span>
          {#if x.r.state.kind !== 'valid' && x.r.state.label}<span class="badge">{x.r.state.label}</span>{/if}
          <Sparkline ring={x.ring} conv={x.conv} {windowNs} label="{x.w} travel" />
        </div>
      {/each}
    </div>
  {/if}
</div>
