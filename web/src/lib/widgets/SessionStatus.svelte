<script lang="ts">
  import { useApp } from '../app.svelte';
  import { formatDuration } from '../units';

  const app = useApp();
  const tel = app.tel;
  const st = $derived(tel.srcState);
  const sess = $derived(tel.schema?.session);
  const pos = $derived.by(() => (void tel.tick, tel.positionNs));
</script>

<div class="status-w" role="group" aria-label="Source status">
  <div class="head"><span class="label">Source</span>{#if st?.source}<span class="badge live">LIVE</span>{:else}<span class="badge replay">REPLAY</span>{/if}{#if sess?.synthetic || st?.synthetic}<span class="badge">synthetic</span>{/if}</div>
  <dl class="kv">
    {#if st?.source}
      <dt>Simulator</dt><dd>{st.source.kind} · {st.source.state.replace('_', ' ')}</dd>
      <dt>Detail</dt><dd>{st.source.detail || '—'}</dd>
      <dt>Interface</dt><dd class="mono">{st.source.abi ?? 'not identified'}{st.source.compat ? ` · ${st.source.compat.replace('_', ' ')}` : ''}</dd>
      <dt>Recording</dt><dd>{st.source.recording}</dd>
    {/if}
    <dt>State</dt><dd>{st?.lifecycle ?? '—'}{st?.error ? ` (${st.error})` : ''}</dd>
    <dt>Connection</dt><dd>{tel.conn}{tel.connError ? ` · ${tel.connError}` : ''}</dd>
    <dt>Session</dt><dd class="mono">{st?.session_id ?? 'none selected'}</dd>
    <dt>Car</dt><dd>{sess?.car ?? 'unknown'}</dd>
    <dt>Venue</dt><dd>{sess?.venue ?? 'unknown'}{sess?.layout ? ` / ${sess.layout}` : ''}</dd>
    {#if st?.source}
      <dt>Running</dt><dd class="tabular">{formatDuration(pos)}</dd>
    {:else}
      <dt>Position</dt><dd class="tabular">{formatDuration(pos)} / {formatDuration(st?.duration_ns ?? NaN)}</dd>
      <dt>Speed</dt><dd>{st ? `${st.speed}×` : '—'}</dd>
    {/if}
    <dt>Epoch</dt><dd class="tabular">{st?.epoch ?? '—'} (gen {st?.generation ?? '—'})</dd>
    <dt>Laps</dt><dd>{sess ? `${sess.laps} intervals, ${sess.uncertain_laps} uncertain` : '—'}</dd>
    {#if sess && sess.overlap.status === 'possible'}<dt>Overlap</dt><dd>possible duplicate export ({sess.overlap.with.length})</dd>{/if}
    <dt>Control</dt><dd>{st?.control.enabled ? `enabled · ${st.control.operators} operator(s)` : 'disabled'}</dd>
  </dl>
</div>
