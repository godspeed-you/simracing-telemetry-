<script lang="ts">
  import type { WidgetInstance } from '../layout/schema';
  import { REGISTRY } from './registry';
  let { inst }: { inst: WidgetInstance } = $props();
  const known = $derived(REGISTRY.get(inst.type));
</script>

<div class="unsupported" role="group" aria-label="Unsupported widget">
  <div class="head"><span class="label">Unsupported widget</span></div>
  <p>
    <code>{inst.type}</code> version {inst.version}
    {#if known}is not supported (this build has version {known.version}).{:else}is unknown to this build.{/if}
  </p>
  <p class="meta">Its settings are kept unchanged. Remove it in the editor or use a newer build.</p>
</div>
