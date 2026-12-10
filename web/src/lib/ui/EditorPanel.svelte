<script lang="ts">
  import { useApp } from '../app.svelte';
  import { BREAKPOINTS, MAX_NAME, MAX_ROWS, MAX_SIDEBAR } from '../layout/schema';
  import { REGISTRY } from '../widgets/registry';
  import WidgetSettings from './WidgetSettings.svelte';

  const app = useApp();
  const ed = $derived(app.editor!);
  let query = $state('');
  let saveError = $state<string | null>(null);
  const palette = $derived(
    [...REGISTRY.values()].filter((d) => !query || `${d.title} ${d.type} ${d.category} ${d.description}`.toLowerCase().includes(query.toLowerCase())),
  );
  const categories = $derived([...new Set(palette.map((d) => d.category))]);
  const sel = $derived(ed.variant.widgets.find((w) => w.id === ed.selected) ?? null);

  function save() {
    saveError = app.saveEditor();
  }
  function cancel() {
    if (ed.dirty && !confirm('Discard unsaved layout changes?')) return;
    app.cancelEditor();
  }
  function onKey(ev: KeyboardEvent) {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'z') {
      ev.preventDefault();
      if (ev.shiftKey) ed.redo();
      else ed.undo();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<aside class="editor-panel" aria-label="Layout editor">
  <div class="ep-head">
    <h2>Edit layout</h2>
    <div class="ep-actions">
      <button class="btn" onclick={() => ed.undo()} disabled={!ed.canUndo} aria-label="Undo">↶</button>
      <button class="btn" onclick={() => ed.redo()} disabled={!ed.canRedo} aria-label="Redo">↷</button>
      <button class="btn" onclick={() => ed.reset(app.profiles.byId(ed.draft.origin ?? '') ?? undefined)} title="Reset to the preset this layout came from">Reset</button>
      <button class="btn" onclick={cancel}>Cancel</button>
      <button class="btn primary" onclick={save}>Save</button>
    </div>
  </div>
  {#if saveError}<p class="error" role="alert">Not saved: {saveError}. Your draft is kept.</p>{/if}
  {#if ed.message}<p class="lmeta" role="status">{ed.message}</p>{/if}

  <div class="field">
    <label for="ed-name">Name</label>
    <input id="ed-name" type="text" maxlength={MAX_NAME} bind:value={ed.draft.name} autocomplete="off" />
  </div>
  <div class="field">
    <span class="flabel" id="bp-label">Layout variant</span>
    <div class="seg-ctl" role="radiogroup" aria-labelledby="bp-label">
      {#each BREAKPOINTS as bp (bp)}
        <button class="btn small" role="radio" aria-checked={ed.bp === bp} onclick={() => (ed.bp = bp)}>{bp}{ed.draft.variants[bp] ? '' : ' (auto)'}{app.bp === bp ? ' •' : ''}</button>
      {/each}
    </div>
    <span class="lmeta">{ed.derived ? 'Auto-reflowed from another variant; editing saves it as its own variant.' : 'Own variant.'} Current screen: {app.bp}.</span>
  </div>
  <div class="field row">
    <label for="ed-mode">Height</label>
    <select id="ed-mode" value={ed.variant.mode} onchange={(e) => ed.setMode((e.currentTarget as HTMLSelectElement).value as 'fit' | 'scroll')}>
      <option value="fit">fit screen (no scroll)</option>
      <option value="scroll">scrollable</option>
    </select>
    <label for="ed-rows">Rows</label>
    <input id="ed-rows" type="number" min="1" max={MAX_ROWS} value={ed.variant.rows} onchange={(e) => ed.setRows(Number((e.currentTarget as HTMLInputElement).value))} />
  </div>

  <div class="field row">
    <label for="ed-sidebar">Sidebar</label>
    <select id="ed-sidebar" value={String(ed.variant.sidebar ?? 0)} onchange={(e) => {
        const el = e.currentTarget as HTMLSelectElement;
        // A refused change (it would cut a widget) snaps back to the current value.
        if (!ed.setSidebar(Number(el.value))) el.value = String(ed.variant.sidebar ?? 0);
      }}>
      <option value="0">none</option>
      {#each Array.from({ length: MAX_SIDEBAR }, (_, i) => i + 1) as n (n)}<option value={String(n)}>left {n} {n === 1 ? 'column' : 'columns'}</option>{/each}
    </select>
    <span class="lmeta">Widgets in the sidebar columns can be collapsed to widen the rest.</span>
  </div>

  <section aria-label="Add widget">
    <h3>Add widget</h3>
    <input type="search" placeholder="Search widgets" bind:value={query} aria-label="Search widgets" />
    {#each categories as cat (cat)}
      <h4>{cat}</h4>
      <ul class="palette">
        {#each palette.filter((d) => d.category === cat) as d (d.type)}
          <li><button class="btn wide" onclick={() => ed.add(d.type)} title={d.description}>+ {d.title} <small>{d.priority}</small></button></li>
        {/each}
      </ul>
    {/each}
  </section>

  {#if sel}
    <section aria-label="Selected widget">
      <h3>{REGISTRY.get(sel.type)?.title ?? sel.type}</h3>
      <div class="move-ctl" role="group" aria-label="Move and resize">
        <span class="lmeta tabular">col {sel.x + 1}, row {sel.y + 1}, {sel.w}×{sel.h}</span>
        <div class="row">
          <button class="btn icon" onclick={() => ed.move(sel.id, -1, 0)} aria-label="Move left">←</button>
          <button class="btn icon" onclick={() => ed.move(sel.id, 0, -1)} aria-label="Move up">↑</button>
          <button class="btn icon" onclick={() => ed.move(sel.id, 0, 1)} aria-label="Move down">↓</button>
          <button class="btn icon" onclick={() => ed.move(sel.id, 1, 0)} aria-label="Move right">→</button>
        </div>
        <div class="row">
          <button class="btn icon" onclick={() => ed.resize(sel.id, -1, 0)} aria-label="Narrower">W−</button>
          <button class="btn icon" onclick={() => ed.resize(sel.id, 1, 0)} aria-label="Wider">W+</button>
          <button class="btn icon" onclick={() => ed.resize(sel.id, 0, -1)} aria-label="Shorter">H−</button>
          <button class="btn icon" onclick={() => ed.resize(sel.id, 0, 1)} aria-label="Taller">H+</button>
          <button class="btn danger" onclick={() => ed.remove(sel.id)}>Remove</button>
        </div>
      </div>
      {#key sel.id}<WidgetSettings inst={sel} />{/key}
    </section>
  {:else}
    <p class="lmeta">Select a widget to move, resize or configure it. Keyboard: Tab to a widget, arrows move, Shift+arrows resize, Delete removes.</p>
  {/if}
</aside>
