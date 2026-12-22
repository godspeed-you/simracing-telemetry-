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
  // Canonical gear (reverse -1, neutral 0, forward 1+) is shown as R/N/1..
  // only for a channel that maps to `gearbox.gear`; an unverified mapping
  // keeps its caveat. Other channels show the raw source value.
  const canonical = $derived(g.ch?.canonical_id === 'gearbox.gear');
  const verified = $derived(canonical && !!g.ch?.mapping_verified);
  const shown = $derived(
    canonical && g.text !== '—' && Number.isFinite(g.display)
      ? g.display === -1 ? 'R' : g.display === 0 ? 'N' : g.text
      : g.text,
  );
</script>

<div class="gear kind-{g.state.kind}" role="group" aria-label="Gear">
  <div class="head">
    <span class="label">Gear</span>
    <StateBadge state={g.state} />
  </div>
  <div class="value"><span class="num tabular">{shown}</span></div>
  <div class="meta">
    {#if canonical && !verified}<span class="caveat-long">gear mapping unverified</span><span class="caveat-short" title="gear mapping unverified" aria-label="gear mapping unverified">unverified</span>
    {:else if !canonical && g.ch}<span class="caveat-long">raw value · R/N mapping unverified</span><span class="caveat-short" title="raw value · R/N mapping unverified" aria-label="raw value, R/N mapping unverified">raw · R/N unverified</span>{/if}
    {#if rpm}<span class="sub tabular">{rpm.text} {rpm.unit.label}</span>{/if}
  </div>
</div>
