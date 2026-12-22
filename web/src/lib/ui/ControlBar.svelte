<script lang="ts">
  import { useApp } from '../app.svelte';
  import { formatDuration } from '../units';

  let { open = $bindable(false) }: { open?: boolean } = $props();
  const app = useApp();
  const tel = app.tel;
  const view = app.view;
  const st = $derived(tel.srcState);
  const life = $derived(st?.lifecycle ?? 'idle');
  const dur = $derived(st?.duration_ns ?? 0);
  const pos = $derived.by(() => (void tel.tick, tel.positionNs));
  const speeds = $derived(app.caps?.speeds ?? [0.25, 0.5, 1, 2, 5, 10]);
  let dragging = $state(false);
  let seekValue = $state(0);
  $effect(() => {
    if (!dragging) seekValue = pos;
  });
  const can = $derived(app.canControl && !!st?.session_id);
  // Widest configured plot window in the current layout (for zoom/pan).
  const windowNs = $derived(
    Math.max(5e9, ...app.layout.variant.widgets.filter((w) => w.type === 'plot.timeseries').map((w) => (typeof w.config.window_s === 'number' ? w.config.window_s : 20) * 1e9)),
  );
  const hasPlots = $derived(app.layout.variant.widgets.some((w) => w.type.startsWith('plot.') || w.type === 'wheel.suspension'));

  function playPause() {
    if (life === 'playing') void app.command('pause');
    else if (life === 'paused') void app.command('resume');
    else void app.command('play');
  }
  function commitSeek() {
    dragging = false;
    if (can && dur > 0) void app.command('seek', { position_ns: Math.round(Math.max(0, Math.min(dur, seekValue))) });
  }
</script>

<footer class="controlbar" class:open aria-label="Playback and view controls">
  <div class="cb-row">
    {#if app.isLive}
      <span class="cb-live" data-testid="live-note">Live source{st?.source ? `: ${st.source.state.replace('_', ' ')}` : ''} — no playback controls</span>
    {:else if open}
      <div class="cb-group" role="group" aria-label="Replay (shared by all viewers)">
        <button class="btn" onclick={playPause} disabled={!can || life === 'loading' || life === 'seeking'} aria-label={life === 'playing' ? 'Pause replay' : 'Play replay'}>{life === 'playing' ? '❚❚ Pause' : '▶ Play'}</button>
        <button class="btn" onclick={() => app.command('stop')} disabled={!can || life === 'ready' || life === 'idle'} aria-label="Stop replay">■<span class="collapse-sm"> Stop</span></button>
        <button class="btn" onclick={() => app.command('restart')} disabled={!can || life === 'ready' || life === 'idle' || life === 'loading'} aria-label="Restart replay">⟲<span class="collapse-sm"> Restart</span></button>
        <label class="sr-only" for="speed-select">Replay speed</label>
        <select id="speed-select" value={st?.speed ?? 1} disabled={!can} onchange={(e) => app.command('speed', { speed: Number((e.currentTarget as HTMLSelectElement).value) })}>
          {#each speeds as s (s)}<option value={s}>{s}×</option>{/each}
        </select>
      </div>
      <input
        class="seek"
        type="range"
        min="0"
        max={Math.max(1, dur)}
        step={Math.max(1, Math.round(dur / 1000))}
        bind:value={seekValue}
        disabled={!can || dur <= 0}
        aria-label="Seek (applied on release)"
        aria-valuetext={formatDuration(seekValue)}
        onpointerdown={() => (dragging = true)}
        onkeydown={() => (dragging = true)}
        onchange={commitSeek}
      />
    {/if}
    <span class="tabular cb-time">{#if app.isLive}{formatDuration(pos)}{:else}{formatDuration(dragging ? seekValue : pos)} / {formatDuration(dur)}{/if}</span>
    {#if hasPlots}
      <div class="cb-group" role="group" aria-label="Local view (this screen only)">
        <button class="btn" aria-pressed={view.frozen} onclick={() => (view.frozen ? view.unfreeze() : view.freeze(tel))} title="Freeze plots locally; the shared replay keeps running">{view.frozen ? 'Live' : 'Freeze'}</button>
        {#if open || view.frozen || view.spanNs !== null}
          <button class="btn icon" onclick={() => view.zoom(0.5, windowNs)} aria-label="Zoom in">＋</button>
          <button class="btn icon" onclick={() => view.zoom(2, windowNs)} aria-label="Zoom out">－</button>
          {#if view.frozen}
            <button class="btn icon" onclick={() => view.pan(-0.5, windowNs)} aria-label="Pan earlier">◀</button>
            <button class="btn icon" onclick={() => view.pan(0.5, windowNs)} aria-label="Pan later">▶</button>
          {/if}
          <button class="btn" onclick={() => view.reset()} aria-label="Reset view to live">Reset</button>
        {/if}
        {#if view.cursor?.pinned}<button class="btn" onclick={() => view.clearCursor()}>Clear cursor</button>{/if}
      </div>
    {/if}
    {#if app.auth?.control_enabled && !app.isOperator}<button class="btn small cb-pair" onclick={() => (app.drawer = 'pair')}>Pair…</button>{/if}
    <span class="cb-auth lmeta collapse-sm" title={app.controlReason}>{app.canControl || (app.isOperator && app.auth?.control_enabled) ? 'operator' : app.auth?.control_enabled ? 'view only' : 'control disabled'}</span>
    {#if app.pendingCmd}<span class="pill info" role="status">{app.pendingCmd.op}…</span>{/if}
    {#if app.cmdError}<span class="pill warn" role="alert">{app.cmdError}</span>{/if}
    <button class="btn" onclick={() => (open = !open)} aria-expanded={open} aria-label={open ? 'Hide playback controls' : 'Show playback controls'}>{open ? '▼' : '▲ Controls'}</button>
  </div>
</footer>
