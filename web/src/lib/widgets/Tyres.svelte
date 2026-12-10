<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { cfgStr, read } from './common';
  import { TEMP_ZONES, WHEELS } from './registry';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const wheels = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    const pu = cfgStr(inst.config, 'pressure_unit');
    return WHEELS.map((w) => ({
      w,
      p: read(app, cfgStr(inst.config, `p_${w}`), pu, 1),
      t: TEMP_ZONES.map((z) => ({ z, r: read(app, cfgStr(inst.config, `t_${w}_${z}`), '', 0) })),
    }));
  });
  const anyAvail = $derived(wheels.some((x) => x.p.ch || x.t.some((t) => t.r.ch)));
</script>

<div class="wheels" role="group" aria-label="Tyres">
  <div class="head">
    <span class="label">Tyres</span>
    <span class="lmeta">position from export suffix (unverified) · temps L/C/R as exported</span>
  </div>
  {#if !anyAvail}
    <p class="note">{app.tel.schema ? 'No tyre channels in this session.' : 'Waiting for session…'}</p>
  {:else}
    <div class="wheel-grid">
      {#each wheels as x (x.w)}
        <div class="wheel">
          <span class="wname">{x.w}</span>
          <span class="wval tabular kind-{x.p.state.kind}" title={x.p.state.label}>{x.p.text}<small>&nbsp;{x.p.unit.label}</small></span>
          {#if x.p.state.kind !== 'valid' && x.p.state.label}<span class="badge">{x.p.state.label}</span>{/if}
          <div class="temps">
            {#each x.t as t (t.z)}
              <span class="temp kind-{t.r.state.kind}" title="{t.z}: {t.r.state.label || 'valid'}"><small>{t.z}</small> <span class="tabular">{t.r.text}</span></span>
            {/each}
            <small class="lunit">{x.t[0]?.r.unit.label ?? ''}</small>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</div>
