<script lang="ts">
  import { useApp } from '../app.svelte';
  import { api } from '../api';
  import type { LapInfo } from '../protocol/messages';
  import { formatDuration } from '../units';

  const app = useApp();
  const tel = app.tel;
  const st = $derived(tel.srcState);
  let laps = $state<LapInfo[]>([]);
  let lapsFor = '';

  $effect(() => {
    const id = st?.session_id ?? null;
    if (!id || id === lapsFor) return;
    lapsFor = id;
    laps = [];
    api
      .session(id)
      .then((d) => {
        if (lapsFor === id) laps = d.laps_detail.slice(0, 500);
      })
      .catch(() => {});
  });

  const dur = $derived(st?.duration_ns ?? 0);
  const pos = $derived.by(() => (void tel.tick, tel.positionNs));
  let dragging = $state(false);
  let seekValue = $state(0);
  $effect(() => {
    if (!dragging) seekValue = pos;
  });

  function commit() {
    dragging = false;
    if (app.canControl && dur > 0) void app.command('seek', { position_ns: Math.round(Math.max(0, Math.min(dur, seekValue))) });
  }
  function pct(ns: number): number {
    return dur > 0 ? Math.max(0, Math.min(100, (ns / dur) * 100)) : 0;
  }
</script>

<div class="timeline" role="group" aria-label="Session timeline">
  <div class="head">
    <span class="label">Timeline</span>
    <span class="tabular">{formatDuration(pos)} / {formatDuration(dur)}</span>
    {#if laps.length}<span class="lmeta">{laps.length} lap intervals · boundaries from source markers · Uncertain</span>{/if}
  </div>
  <div class="track-wrap">
    <div class="laps" aria-hidden="true">
      {#each laps as l (l.index)}
        <span class="lap" class:uncertain={l.certainty !== 'verified'} style:--l={pct(l.start_ns)} style:--w={pct(l.end_ns) - pct(l.start_ns)} title="Interval {l.index + 1}: {formatDuration(l.start_ns)}–{formatDuration(l.end_ns)} ({l.certainty})"></span>
      {/each}
    </div>
    <input
      class="seek"
      type="range"
      min="0"
      max={Math.max(1, dur)}
      step={Math.max(1, Math.round(dur / 1000))}
      bind:value={seekValue}
      disabled={!app.canControl || dur <= 0}
      aria-label="Seek position"
      aria-valuetext={formatDuration(seekValue)}
      onpointerdown={() => (dragging = true)}
      onkeydown={() => (dragging = true)}
      onchange={commit}
    />
  </div>
  {#if !app.canControl}<p class="lmeta">{app.controlReason}</p>{/if}
</div>
