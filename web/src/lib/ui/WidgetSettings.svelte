<script lang="ts">
  import { untrack } from 'svelte';
  import { useApp } from '../app.svelte';
  import type { Config, WidgetInstance } from '../layout/schema';
  import { defOf } from '../widgets/registry';
  import { unitsFor } from '../units';
  import ChannelSelect from './ChannelSelect.svelte';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const def = $derived(defOf(inst));
  // Rendered inside {#key inst.id}: the form is initialized once per
  // selected widget, with every declared field present (no undefined binds).
  function initial(): Record<string, unknown> {
    const d = defOf(untrack(() => inst));
    const c = structuredClone($state.snapshot(untrack(() => inst.config)) as Config) as Record<string, unknown>;
    for (const f of d?.fields ?? []) if (c[f.key] === undefined) c[f.key] = f.kind === 'channels' ? [] : f.kind === 'bool' ? false : '';
    for (const [k, v] of Object.entries(c)) if (v === null) c[k] = '';
    return c;
  }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let form = $state<Record<string, any>>(initial());
  let issues = $state<{ key: string; message: string }[]>([]);

  function apply(ev: SubmitEvent) {
    ev.preventDefault();
    if (!app.editor) return;
    const raw = $state.snapshot(form) as Config;
    // Number inputs: empty string → null (optional), else number.
    for (const f of def?.fields ?? []) {
      if (f.kind === 'number') {
        const v = raw[f.key];
        raw[f.key] = v === '' || v === null || v === undefined ? null : Number(v);
      }
      if (f.kind === 'enum' && typeof f.options[0]?.value === 'number') raw[f.key] = Number(raw[f.key]);
    }
    issues = app.editor.configure(inst.id, raw);
  }
  const issueFor = (k: string) => issues.find((i) => i.key === k)?.message;
  function chanList(k: string): string[] {
    const v = form[k];
    return Array.isArray(v) ? (v as string[]) : [];
  }
  function setChan(k: string, i: number, v: string) {
    const l = [...chanList(k)];
    l[i] = v;
    form[k] = l;
  }
</script>

{#if def}
  <form class="settings-form" novalidate onsubmit={apply} aria-label="{def.title} settings">
    <p class="lmeta">{def.description} ({def.priority})</p>
    {#each def.fields as f (f.key)}
      <div class="field" class:invalid={!!issueFor(f.key)}>
        {#if f.kind === 'channel'}
          <ChannelSelect bind:value={form[f.key]} label={f.label} optional={f.optional} accept={f.accept} />
        {:else if f.kind === 'channels'}
          <fieldset>
            <legend>{f.label}</legend>
            {#each chanList(f.key) as _c, i (i)}
              <div class="row">
                <ChannelSelect bind:value={form[f.key][i]} label="#{i + 1}" />
                <button type="button" class="btn small" onclick={() => (form[f.key] = chanList(f.key).filter((_, k) => k !== i))} aria-label="Remove channel {i + 1}">✕</button>
              </div>
            {/each}
            {#if chanList(f.key).length < f.max}
              <button type="button" class="btn small" onclick={() => setChan(f.key, chanList(f.key).length, app.tel.schema?.channels.find((c) => c.status === 'available')?.id ?? 'motec.SPEED')}>Add channel</button>
            {/if}
          </fieldset>
        {:else if f.kind === 'unit'}
          {@const ch = app.tel.byId.get(String(form[f.channelKey] ?? ''))}
          <label for="f-{f.key}">{f.label}</label>
          <select id="f-{f.key}" bind:value={form[f.key]}>
            <option value="">default</option>
            {#each unitsFor(ch) as u (u.id)}<option value={u.id}>{u.label}</option>{/each}
          </select>
        {:else if f.kind === 'text'}
          <label for="f-{f.key}">{f.label}</label>
          <input id="f-{f.key}" type="text" maxlength={f.max} bind:value={form[f.key]} autocomplete="off" />
        {:else if f.kind === 'number'}
          <label for="f-{f.key}">{f.label}{f.optional ? ' (optional)' : ''}</label>
          <input id="f-{f.key}" type="number" min={f.min} max={f.max} step={f.step} bind:value={form[f.key]} />
        {:else if f.kind === 'enum'}
          <label for="f-{f.key}">{f.label}</label>
          <select id="f-{f.key}" bind:value={form[f.key]}>
            {#each f.options as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
          </select>
        {:else if f.kind === 'bool'}
          <label class="check"><input type="checkbox" bind:checked={form[f.key]} /> {f.label}</label>
        {/if}
        {#if issueFor(f.key)}<span class="issue" role="alert">{issueFor(f.key)}</span>{/if}
      </div>
    {:else}
      <p class="lmeta">This widget has no settings.</p>
    {/each}
    {#if def.fields.length}<button class="btn primary" type="submit">Apply settings</button>{/if}
  </form>
{:else}
  <p class="lmeta">Unsupported widget: settings are preserved but cannot be edited.</p>
{/if}
