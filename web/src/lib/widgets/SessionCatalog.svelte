<script lang="ts">
  import { useApp } from '../app.svelte';
  import { api, ApiError, type CatalogPage } from '../api';
  import type { WidgetInstance } from '../layout/schema';
  import { formatDuration } from '../units';
  import { cfgNum } from './common';

  let { inst = null }: { inst?: WidgetInstance | null } = $props();
  const app = useApp();
  const pageSize = $derived(inst ? cfgNum(inst.config, 'page_size', 50) : 50);
  let hideEmpty = $derived(inst?.config.hide_empty === true);
  let q = $state('');
  let offset = $state(0);
  let page = $state<CatalogPage | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);

  async function load() {
    loading = true;
    try {
      page = await api.sessions(offset, pageSize, q.trim(), hideEmpty);
      error = null;
    } catch (e) {
      error = e instanceof ApiError ? e.code : 'unreachable';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    void app.catalogNonce;
    void offset;
    void pageSize;
    void hideEmpty;
    if (app.needsPairing) return;
    void load();
  });

  let timer: ReturnType<typeof setTimeout> | undefined;
  function onSearch() {
    clearTimeout(timer);
    timer = setTimeout(() => {
      offset = 0;
      void load();
    }, 250);
  }

  const current = $derived(app.tel.srcState?.session_id ?? null);
</script>

<div class="catalog" role="region" aria-label="Sessions">
  <div class="head">
    <span class="label">Sessions</span>
    {#if page}<span class="lmeta">{page.total} stored</span>{/if}
    <button class="btn small" onclick={() => app.catalogNonce++} disabled={loading} aria-label="Refresh session list">Refresh</button>
  </div>
  <div class="filters">
    <input type="search" placeholder="Filter car / venue / id" bind:value={q} oninput={onSearch} aria-label="Filter sessions" maxlength="64" />
    <label class="check"><input type="checkbox" bind:checked={hideEmpty} onchange={() => (offset = 0)} /> hide empty</label>
  </div>
  {#if error}<p class="error" role="alert">Could not load sessions ({error}).</p>{/if}
  <ul class="sess-list">
    {#each page?.items ?? [] as s (s.id)}
      <li class:active={s.id === current} class:empty={!s.non_empty} data-session-id={s.id}>
        <div class="sess-main">
          <span class="sess-title">{s.car ?? 'Unknown car'}</span>
          <span class="sess-sub">{s.venue ?? 'Unknown venue'}{s.layout ? ` / ${s.layout}` : ''}</span>
          <span class="sess-meta tabular">
            {s.non_empty ? formatDuration(s.duration_ns) : 'empty (header only)'} · {s.available_channels}/{s.channel_count} ch · {s.rates_hz.join('/')} Hz
          </span>
          <span class="sess-tags">
            {#if s.laps}<span class="badge">{s.laps} intervals · {s.uncertain_laps} uncertain</span>{/if}
            {#if !s.non_empty}<span class="badge state-nodata">empty</span>{/if}
            {#if s.synthetic}<span class="badge">synthetic</span>{/if}
            {#if s.overlap.status === 'possible'}<span class="badge" title={s.overlap.rule}>possible overlap</span>{/if}
            {#if s.id === current}<span class="badge replay">loaded</span>{/if}
          </span>
        </div>
        <button
          class="btn"
          disabled={!app.canControl || !s.non_empty || s.id === current}
          title={!s.non_empty ? 'Empty sessions cannot be played' : app.controlReason}
          onclick={() => app.command('select', { session_id: s.id })}
          aria-label="Select session {s.car ?? ''} {s.venue ?? ''}">Select</button
        >
      </li>
    {:else}
      {#if page}<li class="note">No sessions match.</li>{/if}
    {/each}
  </ul>
  {#if page && page.total > page.limit}
    <div class="pager">
      <button class="btn small" disabled={offset === 0} onclick={() => (offset = Math.max(0, offset - pageSize))}>Previous</button>
      <span class="tabular">{offset + 1}–{Math.min(offset + pageSize, page.total)} of {page.total}</span>
      <button class="btn small" disabled={offset + pageSize >= page.total} onclick={() => (offset += pageSize)}>Next</button>
    </div>
  {/if}
  {#if !app.canControl}<p class="lmeta">{app.controlReason}</p>{/if}
</div>
