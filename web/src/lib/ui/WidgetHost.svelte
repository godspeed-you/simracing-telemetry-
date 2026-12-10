<script lang="ts">
  import type { WidgetInstance } from '../layout/schema';
  import { defOf } from '../widgets/registry';
  import { COMPONENTS } from '../widgets/components';
  import Unsupported from '../widgets/Unsupported.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const def = $derived(defOf(inst));
  const Comp = $derived(def ? COMPONENTS[def.type] : undefined);
</script>

<section class="wgt wgt-{inst.type.replace('.', '-')}" data-widget={inst.id} data-type={inst.type} aria-label={def?.title ?? 'Unsupported widget'}>
  {#if Comp}
    <Comp {inst} />
  {:else}
    <Unsupported {inst} />
  {/if}
</section>
