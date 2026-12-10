<script lang="ts">
  import type { ValueState } from '../stream/quality';
  let { state }: { state: ValueState } = $props();
</script>

{#if state.kind !== 'valid'}
  <span class="badge state-{state.kind}" title={state.label}>{state.label}</span>
{/if}
