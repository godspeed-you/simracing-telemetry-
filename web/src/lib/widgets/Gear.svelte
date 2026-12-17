<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { cfgStr, read } from './common';
  import StateBadge from './StateBadge.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const g = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    return read(app, cfgStr(inst.config, 'channel'), '', 0);
  });
  const rpm = $derived.by(() => {
    void app.tel.tick;
    void app.tel.schema;
    const id = cfgStr(inst.config, 'rpm');
    return id ? read(app, id, '', 0) : null;
  });
  // Canonical R/N/forward labels need a verified mapping; none exists yet
  // (mapping table builtin-0), so the raw source value is shown.
  const verified = $derived(!!g.ch?.mapping_verified && g.ch?.canonical_id === 'drivetrain.gear');
</script>

<div class="gear kind-{g.state.kind}" role="group" aria-label="Gear">
  <div class="head">
    <span class="label">Gear</span>
    <StateBadge state={g.state} />
  </div>
  <div class="value"><span class="num tabular">{g.text}</span></div>
  <div class="meta">
    {#if !verified && g.ch}<span class="caveat-long">raw value · R/N mapping unverified</span><span class="caveat-short" title="raw value · R/N mapping unverified" aria-label="raw value, R/N mapping unverified">raw · R/N unverified</span>{/if}
    {#if rpm}<span class="sub tabular">{rpm.text} {rpm.unit.label}</span>{/if}
  </div>
</div>
