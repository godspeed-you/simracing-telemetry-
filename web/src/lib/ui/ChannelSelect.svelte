<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { ChannelInfo } from '../protocol/messages';

  let { value = $bindable(), label, optional = false, accept }: { value: string | undefined; label: string; optional?: boolean; accept?: (c: ChannelInfo) => boolean } = $props();
  const app = useApp();
  const id = `ch-${Math.random().toString(36).slice(2, 9)}`;
  const chans = $derived(app.tel.schema?.channels ?? []);
  const inSchema = $derived(chans.some((c) => c.id === value));
  $effect.pre(() => {
    if (value === undefined) value = '';
  });
  function desc(c: ChannelInfo): string {
    const unit = c.si_unit ? `${c.source_unit}→${c.si_unit}` : `${c.source_unit || '?'} raw`;
    const rate = c.nominal_hz ? `${c.nominal_hz} Hz` : c.cadence;
    return `${c.name} · ${unit} · ${rate}${c.status !== 'available' ? ' · unsupported' : ''}${accept && !accept(c) ? ' · incompatible' : ''}`;
  }
</script>

<label for={id}>{label}</label>
{#if chans.length}
  <select {id} bind:value>
    {#if optional}<option value="">— none —</option>{/if}
    {#if value && !inSchema}<option {value}>{value} (not in this session)</option>{/if}
    {#each chans as c (c.id)}
      <option value={c.id} disabled={c.status !== 'available' || (accept ? !accept(c) : false)}>{desc(c)}</option>
    {/each}
  </select>
{:else}
  <input {id} type="text" bind:value maxlength="128" spellcheck="false" autocomplete="off" placeholder="stable channel id, e.g. motec.SPEED" />
{/if}
