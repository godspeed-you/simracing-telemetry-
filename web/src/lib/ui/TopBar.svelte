<script lang="ts">
  import { useApp } from '../app.svelte';
  import { formatDuration } from '../units';

  const app = useApp();
  const tel = app.tel;
  const st = $derived(tel.srcState);
  const sess = $derived(tel.schema?.session);
  const pos = $derived.by(() => (void tel.tick, app.view.frozen ? app.view.frozenAt : tel.positionNs));
  const connLabel = $derived(
    { connecting: 'Connecting…', live: 'Live link', stale: 'Link stale', disconnected: 'Reconnecting…', failed: tel.connError === 'auth' ? 'Not authorized' : tel.connError === 'protocol' ? 'Incompatible — reload' : 'Failed' }[tel.conn],
  );
  const quality = $derived.by(() => {
    void tel.tick;
    if (!tel.schema) return { cls: 'idle', text: 'no data' };
    // Never report "data ok" without a live link: values are not current.
    if (tel.conn === 'stale') return { cls: 'warn', text: 'data stale' };
    if (tel.conn !== 'live') return { cls: 'idle', text: 'no current data' };
    if (tel.stats.seqGaps > 0) return { cls: 'warn', text: `frames dropped (${tel.stats.seqGaps})` };
    if (tel.stats.decimatedBlocks > 0) return { cls: 'info', text: 'coalesced' };
    return { cls: 'ok', text: 'data ok' };
  });
  const lifecycle = $derived(st?.lifecycle ?? 'idle');
  const src = $derived(st?.source ?? null);
  const srcLabel = $derived(src ? src.state.replace('_', ' ') : lifecycle);
  const canFs = typeof document !== 'undefined' && !!document.documentElement.requestFullscreen;
  let isFs = $state(false);
  $effect(() => {
    const f = () => (isFs = !!document.fullscreenElement);
    document.addEventListener('fullscreenchange', f);
    return () => document.removeEventListener('fullscreenchange', f);
  });
  function toggleFs() {
    if (document.fullscreenElement) void document.exitFullscreen();
    else void document.documentElement.requestFullscreen().catch(() => {});
  }
</script>

<header class="topbar" aria-label="Status">
  <div class="tb-left">
    {#if src}
      <span class="badge live" data-testid="source-badge" title="Source: live simulator ({src.kind}), read-only. {src.detail}">LIVE</span>
    {:else}
      <span class="badge replay" data-testid="source-badge" title="Source: stored replay (not a live simulator)">REPLAY</span>
    {/if}
    {#if sess?.synthetic || st?.synthetic}<span class="badge">synthetic</span>{/if}
    <span class="tb-session collapse-sm" title={st?.session_id ?? ''}>{sess ? `${sess.car ?? 'Unknown car'} · ${sess.venue ?? 'Unknown venue'}` : 'No session'}</span>
    {#if src}
      <span class="pill src-{src.state}" data-testid="lifecycle" title={src.detail}>{srcLabel}</span>
      {#if src.recording !== 'off'}<span class="pill rec-{src.recording === 'on' ? 'on' : 'stopped'} collapse-sm" data-testid="recording" title="Raw recording: {src.recording}">{src.recording === 'on' ? 'REC' : 'REC stopped'}</span>{/if}
      <span class="tb-time tabular" aria-label="Time since acquisition started">{formatDuration(pos)}</span>
    {:else}
      <span class="pill life-{lifecycle}" data-testid="lifecycle">{lifecycle}{st && st.speed !== 1 ? ` ${st.speed}×` : ''}</span>
      <span class="tb-time tabular" aria-label="Elapsed source time">{formatDuration(pos)}<span class="collapse-xs">&nbsp;/&nbsp;{formatDuration(st?.duration_ns ?? NaN)}</span></span>
    {/if}
  </div>
  <div class="tb-mid" role="status" aria-live="polite">
    <span class="pill conn-{tel.conn}" data-testid="conn">{connLabel}</span>
    <span class="pill q-{quality.cls} collapse-sm">{quality.text}</span>
    {#if app.view.frozen}<span class="pill frozen" data-testid="frozen">FROZEN (local)</span>{/if}
    {#if tel.stats.buildMismatch}<span class="pill warn">new server build — reload</span>{/if}
  </div>
  <nav class="tb-right" aria-label="Dashboard">
    <label class="sr-only" for="profile-select">Layout profile</label>
    <select id="profile-select" class="profile-select" value={app.profiles.activeId} disabled={!!app.editor} onchange={(e) => app.selectProfile((e.currentTarget as HTMLSelectElement).value)}>
      <optgroup label="Presets">
        {#each app.profiles.builtins as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
      </optgroup>
      {#if app.profiles.user.length}
        <optgroup label="My layouts">
          {#each app.profiles.user as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
        </optgroup>
      {/if}
    </select>
    {#if app.hasSidebar}<button class="btn icon" data-testid="sidebar-toggle" onclick={() => app.toggleSidebar()} aria-expanded={app.sidebarOpen} aria-controls={app.sidebarInline ? 'dash-grid' : undefined} aria-label={app.sidebarOpen ? 'Hide sidebar' : 'Show sidebar'} title={app.sidebarOpen ? 'Hide sidebar' : 'Show sidebar'}>◧<span class="collapse-sm"> Sidebar</span></button>{/if}
    <button class="btn icon" onclick={() => (app.drawer = app.drawer === 'sessions' ? 'none' : 'sessions')} aria-pressed={app.drawer === 'sessions'} aria-label="Sessions" title="Sessions">☰<span class="collapse-sm"> Sessions</span></button>
    <button class="btn icon" onclick={() => (app.editor ? app.cancelEditor() : app.startEditing())} aria-pressed={!!app.editor} aria-label={app.editor ? 'Close editor' : 'Edit layout'} title="Edit layout">✎<span class="collapse-sm"> Edit</span></button>
    {#if canFs}<button class="btn icon" onclick={toggleFs} aria-label={isFs ? 'Exit fullscreen' : 'Fullscreen'} title="Fullscreen">{isFs ? '⤡' : '⤢'}</button>{/if}
    <button class="btn icon" onclick={() => (app.drawer = app.drawer === 'settings' ? 'none' : 'settings')} aria-pressed={app.drawer === 'settings'} aria-label="Settings" title="Settings">⚙</button>
  </nav>
</header>
